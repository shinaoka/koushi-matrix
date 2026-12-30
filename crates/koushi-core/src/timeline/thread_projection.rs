use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use koushi_sdk::MatrixClientSession;
use koushi_state::{AppAction, AvatarImage, AvatarThumbnailState, OperationFailureKind};

use matrix_sdk::ruma::events::room::message::RoomMessageEventContent;
use matrix_sdk::ruma::events::sticker::StickerEventContent;
use matrix_sdk_ui::timeline::{
    EventItemOrigin, EventTimelineItem, TimelineItem as SdkTimelineItem,
    resolve_thread_relation_aggregate,
};
use tokio::sync::mpsc;

use crate::account_work::AccountVisibility;
use crate::causal_projection::CausalProjectionId;
use crate::event_projection::message_actions_for_timeline_item;
use crate::executor;
use crate::threads_list::{
    AggregateRefresh, AggregateRefreshCause, ThreadRootProjectionActivity,
    ThreadRootProjectionDecision, ThreadRootProjectionRecord, ThreadRootProjectionRefreshResult,
    ThreadRootProjectionService, activity_is_newer, authoritative_thread_aggregate_from_sdk,
    classify_thread_list_error, classify_thread_request_error,
};
use koushi_protocol::event::{
    ReactionGroup, ReactionSender, ThreadSummaryDto, TimelineDiff, TimelineItem, TimelineItemId,
    TimelineUnableToDecrypt, TimelineUnableToDecryptReason,
};
use koushi_protocol::ids::{TimelineKey, TimelineKind};

// BEGIN GENERATED SIBLING IMPORTS
use super::actor::{ThreadSummaryProjectionWake, TimelineActor};
use super::item_projection::{
    MessageProjection, is_attention_eligible_event, link_ranges_for_message_projection,
    mentioned_user_ids_from_event_json, mentions_room_from_event_json,
    message_projection_from_msgtype, msgtype_carries_editable_caption,
    sticker_projection_from_body, timeline_content_is_renderable, timeline_item_event_id,
};
use super::manager::{TimelineManagerActor, TimelineMessage};
use super::navigation::TimelineActorGenerationGate;
use super::outbound_send::{
    matching_remote_thread_reply_event_id, matching_thread_reply_event_id, thread_attention_action,
};
use super::preview_projection::PreviewProjectionCache;
// END GENERATED SIBLING IMPORTS

/// Manager-owned tasks for bounded root hydration and aggregate refresh.
/// Removing a task before a queued completion is handled makes the completion
/// stale by construction. The optional revision distinguishes an aggregate
/// worker from a root-hydration worker and fences an old aggregate completion
/// from removing a newer worker for the same root.
/// Registered fetch worker: (worker generation, optional fence, join handle).
type ThreadRootFetchTask = (u64, Option<u64>, executor::JoinHandle<()>);

#[derive(Default)]
pub(super) struct ThreadRootProjectionFetchRegistry {
    tasks: HashMap<(String, String), ThreadRootFetchTask>,
}

impl ThreadRootProjectionFetchRegistry {
    fn contains_hydration(
        &self,
        room_id: &str,
        root_event_id: &str,
        actor_generation: u64,
    ) -> bool {
        self.tasks
            .get(&(room_id.to_owned(), root_event_id.to_owned()))
            .is_some_and(|(generation, revision, _)| {
                *generation == actor_generation && revision.is_none()
            })
    }

    fn contains_aggregate(
        &self,
        room_id: &str,
        root_event_id: &str,
        actor_generation: u64,
        summary_revision: u64,
    ) -> bool {
        self.tasks
            .get(&(room_id.to_owned(), root_event_id.to_owned()))
            .is_some_and(|(generation, revision, _)| {
                *generation == actor_generation && *revision == Some(summary_revision)
            })
    }

    fn insert(
        &mut self,
        room_id: String,
        root_event_id: String,
        actor_generation: u64,
        summary_revision: Option<u64>,
        task: executor::JoinHandle<()>,
    ) {
        if let Some((_, _, previous)) = self.tasks.insert(
            (room_id, root_event_id),
            (actor_generation, summary_revision, task),
        ) {
            previous.abort();
        }
    }

    /// Returns false when unsubscribe, replacement, or a newer refresh already
    /// cancelled this worker; callers must ignore its late terminal message.
    fn take_completion(
        &mut self,
        room_id: &str,
        root_event_id: &str,
        actor_generation: u64,
        summary_revision: Option<u64>,
    ) -> bool {
        let key = (room_id.to_owned(), root_event_id.to_owned());
        if self
            .tasks
            .get(&key)
            .is_some_and(|(generation, revision, _)| {
                *generation == actor_generation && *revision == summary_revision
            })
        {
            self.tasks.remove(&key);
            true
        } else {
            false
        }
    }

    async fn abort_room(&mut self, room_id: &str) -> usize {
        let keys = self
            .tasks
            .keys()
            .filter(|(entry_room_id, _)| entry_room_id == room_id)
            .cloned()
            .collect::<Vec<_>>();
        let tasks = keys
            .into_iter()
            .filter_map(|key| self.tasks.remove(&key).map(|(_, _, task)| task))
            .collect::<Vec<_>>();
        let count = tasks.len();
        for task in &tasks {
            task.abort();
        }
        for task in tasks {
            let _ = task.await;
        }
        count
    }

    pub(super) async fn abort_all(&mut self) {
        let tasks = self
            .tasks
            .drain()
            .map(|(_, (_, _, task))| task)
            .collect::<Vec<_>>();
        for task in &tasks {
            task.abort();
        }
        for task in tasks {
            let _ = task.await;
        }
    }
}

/// Lifecycle registry for ready root snapshots copied from an actor's own
/// navigation cache during a bounded replay. This is separate from the
/// fetch-backed projection service: no SDK fetch was started for these roots,
/// but unsubscribe and shutdown still must emit a matching frontend clear.
impl TimelineManagerActor {
    pub(super) async fn handle_thread_root_projection_fetch_finished(
        &mut self,
        key: TimelineKey,
        actor_generation: u64,
        activity: ThreadRootProjectionActivity,
        result: Result<(TimelineItem, Option<String>), OperationFailureKind>,
    ) {
        if !self.thread_root_projection_fetches.take_completion(
            &activity.room_id,
            &activity.root_event_id,
            actor_generation,
            None,
        ) || !self.timelines.contains_key(&key)
        {
            return;
        }
        let Ok(action_permit) = self.action_tx.clone().reserve_owned().await else {
            return;
        };
        let Some(_lease) = self
            .timeline_actor_generations
            .try_acquire(&key, actor_generation)
        else {
            return;
        };
        let mut service = self
            .thread_root_projection_service
            .lock()
            .expect("thread-root projection service lock must not be poisoned");
        let record = match result {
            Ok((item, root_edit_event_id)) => {
                service.mark_ready(&activity, item, root_edit_event_id)
            }
            Err(failure_kind) => service.mark_failed(&activity, failure_kind),
        };
        let Some(record) = record else {
            return;
        };
        let pending_refresh = record.pending_refresh();
        let wake = ThreadSummaryProjectionWake::Updated {
            root_event_id: record.activity.root_event_id.clone(),
            activity_revision: record.activity_revision,
            summary_revision: record.summary_revision,
        };
        action_permit.send(vec![thread_root_projection_action_from_record(&record)]);
        drop(service);
        self.publish_thread_summary_projection_wake(&key, wake);
        if let Some(refresh) = pending_refresh {
            self.start_aggregate_worker(
                &key,
                actor_generation,
                self.session
                    .as_ref()
                    .and_then(|session| session.client().user_id().map(ToOwned::to_owned)),
                refresh,
            );
        }
    }

    pub(super) async fn handle_aggregate_refresh_start(
        &mut self,
        key: TimelineKey,
        actor_generation: u64,
        own_user_id: Option<matrix_sdk::ruma::OwnedUserId>,
        refreshes: Vec<AggregateRefresh>,
    ) {
        let Some(_lease) = self
            .timeline_actor_generations
            .try_acquire(&key, actor_generation)
        else {
            return;
        };
        if !matches!(key.kind, TimelineKind::Room { .. }) || !self.timelines.contains_key(&key) {
            return;
        }
        let Some(session) = self.session.clone() else {
            return;
        };
        for refresh in refreshes {
            if refresh.hydrate_root {
                if self.thread_root_projection_fetches.contains_aggregate(
                    &refresh.activity.room_id,
                    &refresh.activity.root_event_id,
                    actor_generation,
                    refresh.summary_revision,
                ) {
                    continue;
                }
                if self.thread_root_projection_fetches.contains_hydration(
                    &refresh.activity.room_id,
                    &refresh.activity.root_event_id,
                    actor_generation,
                ) {
                    continue;
                }
                let should_start = self
                    .thread_root_projection_service
                    .lock()
                    .expect("thread-root projection service lock must not be poisoned")
                    .has_pending_attempt(&refresh.activity);
                if !should_start {
                    continue;
                }
                let task = spawn_thread_root_projection_fetch(
                    self.account_work.account_visibility(),
                    session.clone(),
                    key.clone(),
                    actor_generation,
                    own_user_id.clone(),
                    self.msg_tx.clone(),
                    refresh.activity.clone(),
                );
                self.thread_root_projection_fetches.insert(
                    refresh.activity.room_id.clone(),
                    refresh.activity.root_event_id.clone(),
                    actor_generation,
                    None,
                    task,
                );
            } else {
                self.start_aggregate_worker(&key, actor_generation, own_user_id.clone(), refresh);
            }
        }
    }

    pub(super) fn handle_thread_summary_activity_observed(
        &mut self,
        source_key: TimelineKey,
        actor_generation: u64,
        observation: ThreadSummaryActivityObservation,
    ) {
        let TimelineKind::Thread {
            room_id,
            root_event_id,
        } = &source_key.kind
        else {
            return;
        };
        if self
            .timeline_actor_generations
            .current_generation(&source_key)
            != Some(actor_generation)
            || !self.timelines.contains_key(&source_key)
        {
            return;
        }
        let room_key = TimelineKey::room(source_key.account_key.clone(), room_id.clone());
        let Some(room_actor_generation) = self
            .timeline_actor_generations
            .current_generation(&room_key)
        else {
            return;
        };
        if !self.timelines.contains_key(&room_key) {
            return;
        }
        let mut refreshes = Vec::new();
        {
            let mut service = self
                .thread_root_projection_service
                .lock()
                .expect("thread-root projection service lock must not be poisoned");
            match observation {
                ThreadSummaryActivityObservation::Activity(activity)
                    if activity.root_event_id == *root_event_id =>
                {
                    let decision = service.observe_live_activity(activity.clone());
                    let should_refresh = matches!(
                        decision,
                        ThreadRootProjectionDecision::StartFetch(_)
                            | ThreadRootProjectionDecision::ActivityUpdated(_)
                    );
                    if should_refresh {
                        let activity_active = service.activity_active(room_id, root_event_id);
                        let canonical_root_active =
                            service.canonical_root_active(room_id, root_event_id);
                        if let Some(refresh) = service
                            .schedule_aggregate_refresh_with_canonical_root(
                                &activity,
                                AggregateRefreshCause::SelectedActivity,
                                activity_active,
                                canonical_root_active,
                                false,
                            )
                        {
                            refreshes.push(refresh);
                        }
                    }
                }
                ThreadSummaryActivityObservation::Invalidated {
                    root_event_id: invalidated_root_event_id,
                    activity_event_id,
                } if invalidated_root_event_id == *root_event_id => {
                    let invalidated = service.invalidate_live_activity(
                        room_id,
                        root_event_id,
                        &activity_event_id,
                    );
                    if invalidated
                        && let Some(activity) = service.activity_for_root(room_id, root_event_id)
                    {
                        let activity_active = service.activity_active(room_id, root_event_id);
                        let canonical_root_active =
                            service.canonical_root_active(room_id, root_event_id);
                        if let Some(refresh) = service
                            .schedule_aggregate_refresh_with_canonical_root(
                                &activity,
                                AggregateRefreshCause::Removal,
                                activity_active,
                                canonical_root_active,
                                false,
                            )
                        {
                            refreshes.push(refresh);
                        }
                    }
                }
                _ => return,
            }
        }
        let own_user_id = self
            .session
            .as_ref()
            .and_then(|session| session.client().user_id().map(ToOwned::to_owned));
        // Application travels through the Room actor's watch sender, never
        // through `TimelineActorHandle::send`.
        for refresh in refreshes {
            self.start_aggregate_worker(
                &room_key,
                room_actor_generation,
                own_user_id.clone(),
                refresh,
            );
        }
    }

    fn start_aggregate_worker(
        &mut self,
        key: &TimelineKey,
        actor_generation: u64,
        own_user_id: Option<matrix_sdk::ruma::OwnedUserId>,
        refresh: AggregateRefresh,
    ) {
        if !self.timelines.contains_key(key)
            || self.thread_root_projection_fetches.contains_hydration(
                &refresh.activity.room_id,
                &refresh.activity.root_event_id,
                actor_generation,
            )
            || self.thread_root_projection_fetches.contains_aggregate(
                &refresh.activity.room_id,
                &refresh.activity.root_event_id,
                actor_generation,
                refresh.summary_revision,
            )
        {
            return;
        }
        let Some(session) = self.session.clone() else {
            return;
        };
        let task = spawn_aggregate_refresh(
            self.account_work.account_visibility(),
            session,
            key.clone(),
            actor_generation,
            own_user_id,
            self.msg_tx.clone(),
            refresh.clone(),
        );
        self.thread_root_projection_fetches.insert(
            refresh.activity.room_id.clone(),
            refresh.activity.root_event_id.clone(),
            actor_generation,
            Some(refresh.summary_revision),
            task,
        );
    }

    pub(super) async fn handle_aggregate_refresh_finished(
        &mut self,
        key: TimelineKey,
        actor_generation: u64,
        refresh: AggregateRefresh,
        result: Result<ThreadRootProjectionRefreshResult, OperationFailureKind>,
    ) {
        if !self.thread_root_projection_fetches.take_completion(
            &refresh.activity.room_id,
            &refresh.activity.root_event_id,
            actor_generation,
            Some(refresh.summary_revision),
        ) || !self.timelines.contains_key(&key)
        {
            return;
        }
        let Some(_lease) = self
            .timeline_actor_generations
            .try_acquire(&key, actor_generation)
        else {
            return;
        };
        let completion = self
            .thread_root_projection_service
            .lock()
            .expect("thread-root projection service lock must not be poisoned")
            .complete_refresh(&refresh, result);
        match completion {
            crate::threads_list::ThreadRootProjectionCompletion::Updated(record) => {
                let wake = ThreadSummaryProjectionWake::Updated {
                    root_event_id: record.activity.root_event_id.clone(),
                    activity_revision: record.activity_revision,
                    summary_revision: record.summary_revision,
                };
                if !refresh.canonical_root_active {
                    let Ok(action_permit) = self.action_tx.clone().reserve_owned().await else {
                        return;
                    };
                    action_permit.send(vec![thread_root_projection_action_from_record(&record)]);
                }
                self.publish_thread_summary_projection_wake(&key, wake);
            }
            crate::threads_list::ThreadRootProjectionCompletion::Cleared(activity) => {
                let Ok(action_permit) = self.action_tx.clone().reserve_owned().await else {
                    return;
                };
                action_permit.send(vec![AppAction::ThreadRootProjectionCleared {
                    room_id: activity.room_id.clone(),
                    root_event_id: activity.root_event_id.clone(),
                }]);
                self.publish_thread_summary_projection_wake(
                    &key,
                    ThreadSummaryProjectionWake::Cleared {
                        root_event_id: activity.root_event_id,
                        activity_revision: refresh.activity_revision,
                        summary_revision: refresh.summary_revision,
                    },
                );
            }
            crate::threads_list::ThreadRootProjectionCompletion::Ignored => {}
        }
    }

    fn publish_thread_summary_projection_wake(
        &self,
        key: &TimelineKey,
        wake: ThreadSummaryProjectionWake,
    ) {
        for (timeline_key, actor) in &self.timelines {
            if timeline_key.account_key == key.account_key
                && timeline_key.room_id() == key.room_id()
                && matches!(timeline_key.kind, TimelineKind::Room { .. })
            {
                actor.thread_summary_projection().publish(wake.clone());
            }
        }
    }

    pub(super) async fn clear_thread_root_projections_for_room(&mut self, key: &TimelineKey) {
        if !matches!(key.kind, TimelineKind::Room { .. }) {
            return;
        }
        self.timeline_actor_generations
            .invalidate_and_quiesce(key)
            .await;
        let room_id = key.room_id();
        self.thread_root_projection_fetches
            .abort_room(room_id)
            .await;
        self.thread_root_projection_service
            .lock()
            .expect("thread-root projection service lock must not be poisoned")
            .clear_room(room_id);
        let _ = self
            .emit_action_reliable(AppAction::ThreadRootProjectionsCleared {
                room_id: room_id.to_owned(),
            })
            .await;
    }
}

/// Starts the only allowed old-root hydration operation. It performs one
/// cache-first `load_or_fetch_event` call and reports a typed terminal outcome
/// back to the owning manager. It intentionally has no access to the SDK
/// `Timeline`, so backward pagination and anchor materialization are not
/// possible from this path.
///
/// Like an aggregate refresh, it waits while the account's tab is hidden
/// (#2795). The registry owns the waiting task, so a newer refresh, an
/// unsubscribe and a replacement drop it as they drop a running one.
fn spawn_thread_root_projection_fetch(
    visibility: AccountVisibility,
    session: Arc<MatrixClientSession>,
    key: TimelineKey,
    actor_generation: u64,
    own_user_id: Option<matrix_sdk::ruma::OwnedUserId>,
    manager_tx: mpsc::Sender<TimelineMessage>,
    activity: ThreadRootProjectionActivity,
) -> executor::JoinHandle<()> {
    executor::spawn(async move {
        visibility.shown().await;
        let result =
            load_thread_root_projection_item(&session, &key, own_user_id.as_deref(), &activity)
                .await
                .map(|hydrated| (hydrated.item, hydrated.root_edit_event_id));
        let _ = manager_tx
            .send(TimelineMessage::ThreadRootProjectionFetchFinished {
                key,
                actor_generation,
                activity,
                result,
            })
            .await;
    })
}

fn spawn_aggregate_refresh(
    visibility: AccountVisibility,
    session: Arc<MatrixClientSession>,
    key: TimelineKey,
    actor_generation: u64,
    own_user_id: Option<matrix_sdk::ruma::OwnedUserId>,
    manager_tx: mpsc::Sender<TimelineMessage>,
    refresh: AggregateRefresh,
) -> executor::JoinHandle<()> {
    executor::spawn(async move {
        visibility.shown().await;
        let result =
            resolve_aggregate_refresh(&session, &key, own_user_id.as_deref(), &refresh).await;
        let _ = manager_tx
            .send(TimelineMessage::AggregateRefreshFinished {
                key,
                actor_generation,
                refresh,
                result,
            })
            .await;
    })
}

async fn resolve_aggregate_refresh(
    session: &MatrixClientSession,
    key: &TimelineKey,
    own_user_id: Option<&matrix_sdk::ruma::UserId>,
    refresh: &AggregateRefresh,
) -> Result<ThreadRootProjectionRefreshResult, OperationFailureKind> {
    let room_id = matrix_sdk::ruma::RoomId::parse(refresh.activity.room_id.as_str())
        .map_err(|_| OperationFailureKind::Invalid)?;
    let root_event_id = matrix_sdk::ruma::EventId::parse(refresh.activity.root_event_id.as_str())
        .map_err(|_| OperationFailureKind::Invalid)?;
    let room = session
        .client()
        .get_room(&room_id)
        .ok_or(OperationFailureKind::NotFound)?;
    // #2239: a stored root copy is built once, from the cache as it was when
    // the root was hydrated. A live `m.replace` of that root reaches this
    // device as a cached relation event and changes no timeline item, so the
    // actor schedules an aggregate refresh, not new rows. Re-read the copy
    // whenever the cached edit it was built from moved; an unchanged root keeps
    // the aggregate-only refresh.
    let client = session.client();
    let root_edit_moved = !refresh.canonical_root_active
        && cached_root_edit_event_id(&client, &room_id, &root_event_id).await
            != refresh.root_edit_event_id;
    let item = if refresh.hydrate_root || root_edit_moved {
        Some(
            load_thread_root_projection_item_from_room(&room, key, own_user_id, &refresh.activity)
                .await?,
        )
    } else {
        None
    };
    let sdk_aggregate = resolve_thread_relation_aggregate(&room, &root_event_id)
        .await
        .map_err(|error| classify_thread_list_error(&error))?;
    let aggregate = authoritative_thread_aggregate_from_sdk(&sdk_aggregate);
    Ok(match item {
        Some(hydrated) => ThreadRootProjectionRefreshResult::Hydrated {
            item: hydrated.item,
            aggregate,
            root_edit_event_id: hydrated.root_edit_event_id,
        },
        None => ThreadRootProjectionRefreshResult::Aggregate(aggregate),
    })
}

/// Incremental dependency index for the Room thread-root activity projection.
///
/// It records only identities (root -> reply event ids, canonical roots, and
/// redacted events), never item payloads. The owning actor updates it from the
/// batch's replaced/added rows (`BatchDelta`), so a targeted update can find the
/// affected roots' replies without walking the retained window.
#[derive(Default)]
pub(super) struct RoomThreadActivityIndex {
    replies_by_root: HashMap<String, HashSet<String>>,
    canonical_roots: HashSet<String>,
    redacted_events: HashSet<String>,
}

impl RoomThreadActivityIndex {
    pub(super) fn from_items(items: &[TimelineItem]) -> Self {
        let mut index = Self::default();
        for item in items {
            index.add(item);
        }
        index
    }

    fn add(&mut self, item: &TimelineItem) {
        let TimelineItemId::Event { event_id } = &item.id else {
            return;
        };
        if item.is_redacted {
            self.redacted_events.insert(event_id.clone());
        }
        if let Some(root_event_id) = item
            .thread_root
            .as_deref()
            .map(str::trim)
            .filter(|root| !root.is_empty())
        {
            self.replies_by_root
                .entry(root_event_id.to_owned())
                .or_default()
                .insert(event_id.clone());
        } else if item.thread_summary.is_some() {
            self.canonical_roots.insert(event_id.clone());
        }
    }

    fn remove(&mut self, item: &TimelineItem) {
        let TimelineItemId::Event { event_id } = &item.id else {
            return;
        };
        self.redacted_events.remove(event_id);
        if let Some(root_event_id) = item
            .thread_root
            .as_deref()
            .map(str::trim)
            .filter(|root| !root.is_empty())
            && let Some(replies) = self.replies_by_root.get_mut(root_event_id)
        {
            replies.remove(event_id);
            if replies.is_empty() {
                self.replies_by_root.remove(root_event_id);
            }
        } else if item.thread_summary.is_some() {
            self.canonical_roots.remove(event_id);
        }
    }

    pub(super) fn apply_batch<'a>(
        &mut self,
        replaced: impl IntoIterator<Item = &'a TimelineItem>,
        added: impl IntoIterator<Item = &'a TimelineItem>,
    ) {
        for item in replaced {
            self.remove(item);
        }
        for item in added {
            self.add(item);
        }
    }

    pub(super) fn replies_for_root(&self, root_event_id: &str) -> Option<&HashSet<String>> {
        self.replies_by_root.get(root_event_id)
    }

    pub(super) fn is_canonical_root(&self, event_id: &str) -> bool {
        self.canonical_roots.contains(event_id)
    }

    pub(super) fn is_redacted(&self, event_id: &str) -> bool {
        self.redacted_events.contains(event_id)
    }
}

struct PreparedThreadRootHydration {
    activities_by_root: HashMap<String, ThreadRootProjectionActivity>,
    missing_activities: Vec<ThreadRootProjectionActivity>,
    canonical_root_event_ids: HashSet<String>,
    redacted_activity_event_ids: HashSet<String>,
    /// `None` refreshes the full bounded initial/reprojection window. A live
    /// batch supplies only roots whose canonical root/reply items changed.
    refresh_root_event_ids: Option<HashSet<String>>,
}

#[allow(clippy::too_many_arguments)]
async fn commit_prepared_thread_root_hydration_for_generation(
    service: &Arc<Mutex<ThreadRootProjectionService>>,
    generations: &Arc<TimelineActorGenerationGate>,
    action_tx: &mpsc::Sender<Vec<AppAction>>,
    manager_tx: &mpsc::Sender<TimelineMessage>,
    key: &TimelineKey,
    actor_generation: u64,
    own_user_id: Option<matrix_sdk::ruma::OwnedUserId>,
    prepared: PreparedThreadRootHydration,
) -> bool {
    let current_missing_activities = prepared
        .missing_activities
        .into_iter()
        .map(|activity| (activity.root_event_id.clone(), activity))
        .collect::<HashMap<_, _>>();
    let current_activities = prepared.activities_by_root;
    let canonical_root_event_ids = prepared.canonical_root_event_ids;
    let redacted_activity_event_ids = prepared.redacted_activity_event_ids;
    let refresh_root_event_ids = prepared.refresh_root_event_ids;
    let previous_tracked_activities = service
        .lock()
        .expect("thread-root projection service lock must not be poisoned")
        .active_activities(key.room_id());
    let manager_capacity_needed = !current_activities.is_empty()
        || !current_missing_activities.is_empty()
        || !previous_tracked_activities.is_empty();
    let refresh_permit = if manager_capacity_needed {
        let Ok(permit) = manager_tx.clone().reserve_owned().await else {
            return false;
        };
        Some(permit)
    } else {
        None
    };
    // Manager capacity is reserved first. The reducer permit is the final
    // await, so hydration/aggregate work can never hold reducer capacity while
    // a manager message that needs that same reducer is ahead of it in the
    // mailbox.
    let Ok(action_permit) = action_tx.clone().reserve_owned().await else {
        return false;
    };
    let Some(_lease) = generations.try_acquire(key, actor_generation) else {
        return false;
    };
    let mut actions = Vec::new();
    let mut refreshes = Vec::new();
    let mut service_guard = service
        .lock()
        .expect("thread-root projection service lock must not be poisoned");
    let full_window = refresh_root_event_ids.is_none();
    if full_window {
        service_guard.set_canonical_root_event_ids(key.room_id(), &canonical_root_event_ids);
    } else if let Some(roots) = &refresh_root_event_ids {
        service_guard.update_canonical_root_event_ids_for_roots(
            key.room_id(),
            roots,
            &canonical_root_event_ids,
        );
    }
    for (root_event_id, previous_activity) in &previous_tracked_activities {
        if redacted_activity_event_ids.contains(&previous_activity.activity_event_id) {
            service_guard.invalidate_live_activity(
                key.room_id(),
                root_event_id,
                &previous_activity.activity_event_id,
            );
        }
    }
    let changed_root_event_ids = service_guard.reconcile_room_activities_incremental(
        key.room_id(),
        &current_activities,
        refresh_root_event_ids.as_ref(),
    );
    for activity in current_activities.values() {
        let was_tracked = previous_tracked_activities.contains_key(&activity.root_event_id);
        let decision = service_guard.observe(activity.clone());
        match decision {
            ThreadRootProjectionDecision::StartFetch(activity) => {
                if !canonical_root_event_ids.contains(&activity.root_event_id) {
                    actions.push(AppAction::ThreadRootProjectionObserved {
                        room_id: activity.room_id.clone(),
                        root_event_id: activity.root_event_id.clone(),
                        activity_event_id: activity.activity_event_id.clone(),
                        activity_timestamp_ms: activity.activity_timestamp_ms,
                    });
                }
            }
            ThreadRootProjectionDecision::ActivityUpdated(record)
            | ThreadRootProjectionDecision::Existing(record) => {
                if !canonical_root_event_ids.contains(&activity.root_event_id) {
                    actions.push(thread_root_projection_action_from_record(&record));
                }
            }
            ThreadRootProjectionDecision::Retired => continue,
        }
        let cause = if !was_tracked {
            AggregateRefreshCause::InitialHydration
        } else if changed_root_event_ids.contains(&activity.root_event_id) {
            AggregateRefreshCause::SelectedActivity
        } else {
            AggregateRefreshCause::CanonicalBatch
        };
        let canonical_root_active = canonical_root_event_ids.contains(&activity.root_event_id);
        let should_refresh = !was_tracked
            || refresh_root_event_ids
                .as_ref()
                .is_none_or(|roots| roots.contains(&activity.root_event_id));
        if should_refresh
            && let Some(refresh) = service_guard.schedule_aggregate_refresh_with_canonical_root(
                activity,
                cause,
                true,
                canonical_root_active,
                false,
            )
        {
            refreshes.push(refresh);
        }
    }
    for (root_event_id, activity) in &previous_tracked_activities {
        if current_activities.contains_key(root_event_id)
            || refresh_root_event_ids
                .as_ref()
                .is_some_and(|roots| !roots.contains(root_event_id))
        {
            continue;
        }
        let canonical_root_active = canonical_root_event_ids.contains(root_event_id);
        let cause = if canonical_root_active {
            AggregateRefreshCause::CanonicalBatch
        } else {
            AggregateRefreshCause::Removal
        };
        if let Some(refresh) = service_guard.schedule_aggregate_refresh_with_canonical_root(
            activity,
            cause,
            false,
            canonical_root_active,
            false,
        ) {
            refreshes.push(refresh);
        }
    }
    action_permit.send(actions);
    drop(service_guard);
    if let Some(permit) = refresh_permit
        && !refreshes.is_empty()
    {
        permit.send(TimelineMessage::StartAggregateRefresh {
            key: key.clone(),
            actor_generation,
            own_user_id,
            refreshes,
        });
    }
    true
}

fn thread_root_projection_action_from_record(record: &ThreadRootProjectionRecord) -> AppAction {
    if let Some(failure_kind) = record.failure_kind() {
        AppAction::ThreadRootProjectionFailed {
            room_id: record.activity.room_id.clone(),
            root_event_id: record.activity.root_event_id.clone(),
            activity_event_id: record.activity.activity_event_id.clone(),
            activity_timestamp_ms: record.activity.activity_timestamp_ms,
            failure_kind,
        }
    } else if record.item().is_some() {
        AppAction::ThreadRootProjectionReady {
            room_id: record.activity.room_id.clone(),
            root_event_id: record.activity.root_event_id.clone(),
            activity_event_id: record.activity.activity_event_id.clone(),
            activity_timestamp_ms: record.activity.activity_timestamp_ms,
        }
    } else {
        AppAction::ThreadRootProjectionObserved {
            room_id: record.activity.room_id.clone(),
            root_event_id: record.activity.root_event_id.clone(),
            activity_event_id: record.activity.activity_event_id.clone(),
            activity_timestamp_ms: record.activity.activity_timestamp_ms,
        }
    }
}

pub(super) fn seed_thread_summary_item(
    service: &Arc<Mutex<ThreadRootProjectionService>>,
    key: &TimelineKey,
    item: &TimelineItem,
) {
    if !matches!(key.kind, TimelineKind::Room { .. }) {
        return;
    }
    if item.thread_root.is_some() || item.thread_summary.is_none() {
        return;
    }
    service
        .lock()
        .expect("thread-root projection service lock must not be poisoned")
        .seed_canonical_root(key.room_id(), item);
}

/// #1259/#1238: the SDK thread cache's own threaded receipts for one root.
pub(crate) async fn sdk_thread_unread_counts(
    session: &koushi_sdk::MatrixClientSession,
    room_id: &str,
    root_event_id: &str,
) -> Option<koushi_state::ThreadRootAttention> {
    let room_id = matrix_sdk::ruma::RoomId::parse(room_id).ok()?;
    let root_event_id = matrix_sdk::ruma::EventId::parse(root_event_id).ok()?;
    let (cache, _drop_handles) = session
        .client()
        .event_cache()?
        .thread(&room_id, &root_event_id)
        .await
        .ok()?;
    // `num_unread` already covers replies that also notify, so no separate
    // notification count is read here. `num_mentions` is the thread's own mention
    // counter; it drives mention styling without joining the main counters.
    let started = std::time::Instant::now();
    let receipts = cache.read_receipts().await.ok()?;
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
    Some(koushi_state::ThreadRootAttention {
        unread: u32::try_from(receipts.num_unread).unwrap_or(u32::MAX),
        highlight: u32::try_from(receipts.num_mentions).unwrap_or(u32::MAX),
    })
}

pub(super) fn seed_thread_summary_diff(
    service: &Arc<Mutex<ThreadRootProjectionService>>,
    key: &TimelineKey,
    diff: &koushi_protocol::event::TimelineDiff,
) {
    match diff {
        koushi_protocol::event::TimelineDiff::PushFront { item }
        | koushi_protocol::event::TimelineDiff::PushBack { item }
        | koushi_protocol::event::TimelineDiff::Insert { item, .. }
        | koushi_protocol::event::TimelineDiff::Set { item, .. } => {
            seed_thread_summary_item(service, key, item);
        }
        koushi_protocol::event::TimelineDiff::Reset { items } => {
            for item in items {
                seed_thread_summary_item(service, key, item);
            }
        }
        koushi_protocol::event::TimelineDiff::Remove { .. }
        | koushi_protocol::event::TimelineDiff::Truncate { .. }
        | koushi_protocol::event::TimelineDiff::Clear => {}
    }
}

pub(super) fn overlay_thread_summary_item(
    service: &Arc<Mutex<ThreadRootProjectionService>>,
    key: &TimelineKey,
    item: &TimelineItem,
) -> TimelineItem {
    let TimelineItemId::Event { event_id } = &item.id else {
        return item.clone();
    };
    if item.thread_root.is_some() {
        return item.clone();
    }
    {
        let service = service
            .lock()
            .expect("thread-root projection service lock must not be poisoned");
        let Some(aggregate) = service.current_aggregate(key.room_id(), event_id) else {
            return item.clone();
        };
        // #1259: the chip dot is the SDK thread cache's own unread value for this root,
        // read by the actor whenever the room-side summary changed.
        let unread = service.thread_unread_for(key.room_id(), event_id).unread;
        let mut overlaid = thread_root_item_with_authoritative_aggregate(item, &aggregate);
        if let Some(summary) = overlaid.thread_summary.as_mut() {
            summary.unread_count = unread;
        }
        overlaid
    }
}

pub(super) fn overlay_thread_summary_diff(
    service: &Arc<Mutex<ThreadRootProjectionService>>,
    key: &TimelineKey,
    diff: &mut koushi_protocol::event::TimelineDiff,
) {
    match diff {
        koushi_protocol::event::TimelineDiff::PushFront { item }
        | koushi_protocol::event::TimelineDiff::PushBack { item }
        | koushi_protocol::event::TimelineDiff::Insert { item, .. }
        | koushi_protocol::event::TimelineDiff::Set { item, .. } => {
            *item = overlay_thread_summary_item(service, key, item);
        }
        koushi_protocol::event::TimelineDiff::Reset { items } => {
            for item in items {
                *item = overlay_thread_summary_item(service, key, item);
            }
        }
        koushi_protocol::event::TimelineDiff::Remove { .. }
        | koushi_protocol::event::TimelineDiff::Truncate { .. }
        | koushi_protocol::event::TimelineDiff::Clear => {}
    }
}

/// #2080: the reaction groups the room timeline projects for a thread root.
///
/// A thread pane draws its root row from the thread's own SDK timeline, whose
/// aggregation map only holds the reaction events that timeline saw: the Event
/// Cache routes an annotation on a thread root to the room cache alone
/// (`vendor/matrix-rust-sdk/crates/matrix-sdk/src/event_cache/caches/aggregator.rs`,
/// the `RelationType::Annotation` arm asks for the *target's* thread root, and a
/// root is not itself in a thread). Reading the room's projection here keeps one
/// event id at one reaction count on both surfaces.
///
/// `None` when this key is not a thread timeline, or when the room timeline has
/// not projected that root (then there is no room row to disagree with, and the
/// thread timeline's own value stays).
pub(super) fn thread_root_reactions(
    service: &Arc<Mutex<ThreadRootProjectionService>>,
    key: &TimelineKey,
) -> Option<Vec<ReactionGroup>> {
    let TimelineKind::Thread {
        room_id,
        root_event_id,
    } = &key.kind
    else {
        return None;
    };
    service
        .lock()
        .expect("thread-root projection service lock must not be poisoned")
        .root_item(room_id, root_event_id)
        .map(|item| item.reactions.clone())
}

/// #2080: overlay the room's reaction groups onto a thread timeline's root row.
pub(super) fn overlay_thread_root_reactions_item(
    service: &Arc<Mutex<ThreadRootProjectionService>>,
    key: &TimelineKey,
    item: &mut TimelineItem,
) {
    let TimelineKind::Thread { root_event_id, .. } = &key.kind else {
        return;
    };
    if timeline_item_event_id(item) != Some(root_event_id.as_str()) {
        return;
    }
    let Some(reactions) = thread_root_reactions(service, key) else {
        return;
    };
    if item.reactions != reactions {
        item.reactions = reactions;
    }
}

pub(super) fn overlay_thread_root_reactions_items(
    service: &Arc<Mutex<ThreadRootProjectionService>>,
    key: &TimelineKey,
    items: &mut [TimelineItem],
) {
    for item in items {
        overlay_thread_root_reactions_item(service, key, item);
    }
}

pub(super) fn overlay_thread_root_reactions_diff(
    service: &Arc<Mutex<ThreadRootProjectionService>>,
    key: &TimelineKey,
    diff: &mut TimelineDiff,
) {
    match diff {
        TimelineDiff::PushFront { item }
        | TimelineDiff::PushBack { item }
        | TimelineDiff::Insert { item, .. }
        | TimelineDiff::Set { item, .. } => overlay_thread_root_reactions_item(service, key, item),
        TimelineDiff::Reset { items } => {
            overlay_thread_root_reactions_items(service, key, items);
        }
        TimelineDiff::Remove { .. } | TimelineDiff::Truncate { .. } | TimelineDiff::Clear => {}
    }
}

/// #2080: the thread roots whose reaction groups this room batch changed. The
/// room actor owns them, so it is the one that tells a matching thread pane to
/// repaint instead of the pane waiting for unrelated activity.
pub(super) fn thread_root_reaction_change_event_ids<'a>(
    previous: impl IntoIterator<Item = &'a TimelineItem>,
    next: impl IntoIterator<Item = &'a TimelineItem>,
) -> Vec<String> {
    let previous = previous.into_iter().collect::<Vec<_>>();
    let mut changed = Vec::new();
    for item in next {
        if item.thread_root.is_some() || item.thread_summary.is_none() {
            continue;
        }
        let Some(event_id) = timeline_item_event_id(item) else {
            continue;
        };
        let Some(before) = previous
            .iter()
            .find(|candidate| timeline_item_event_id(candidate) == Some(event_id))
        else {
            // A root this batch introduced has no earlier count to compare.
            continue;
        };
        if before.reactions != item.reactions {
            changed.push(event_id.to_owned());
        }
    }
    changed
}

/// #2080: replace a thread timeline's root row with the room's reaction groups.
/// Returns the `Set` to publish, or `None` when the row already agrees.
pub(super) fn thread_root_reaction_repaint_diff(
    key: &TimelineKey,
    items: &mut [TimelineItem],
    reactions: Vec<ReactionGroup>,
) -> Option<TimelineDiff> {
    let TimelineKind::Thread { root_event_id, .. } = &key.kind else {
        return None;
    };
    let index = super::item_projection::item_index_for_event_id(items, root_event_id)?;
    if items[index].reactions == reactions {
        return None;
    }
    let mut item = items[index].clone();
    item.reactions = reactions;
    items[index] = item.clone();
    Some(TimelineDiff::Set { index, item })
}

pub(super) fn thread_root_item_with_authoritative_aggregate(
    item: &TimelineItem,
    aggregate: &crate::threads_list::AuthoritativeThreadAggregate,
) -> TimelineItem {
    let mut item = item.clone();
    let summary = item.thread_summary.get_or_insert(ThreadSummaryDto {
        latest_preview_formulas: Vec::new(),
        reply_count: 0,
        unread_count: 0,
        latest_event_id: None,
        latest_sender: None,
        latest_sender_label: None,
        latest_body_preview: None,
        latest_timestamp_ms: None,
    });
    summary.reply_count = aggregate.reply_count;
    summary.latest_event_id = aggregate.latest_event_id.clone();
    summary.latest_sender = aggregate.latest_sender.clone();
    summary.latest_sender_label = aggregate.latest_sender_label.clone();
    summary.latest_body_preview = aggregate.latest_body_preview.clone();
    summary.latest_preview_formulas = aggregate.latest_preview_formulas.clone();
    summary.latest_timestamp_ms = aggregate.latest_timestamp_ms;
    item
}

pub(super) async fn load_exact_timeline_event_projection(
    session: &MatrixClientSession,
    key: &TimelineKey,
    event_id: &str,
) -> Result<TimelineItem, OperationFailureKind> {
    load_exact_timeline_event_projection_with_media(session, key, event_id)
        .await
        .map(|(item, _)| item)
}

/// The media a hydrated root row needs for its reply quote.
type HydratedRootQuoteMedia = (
    super::media::PrivateMediaEntry,
    koushi_state::ReplyQuoteMedia,
);

/// #2239: one stored root copy built from the raw event plus its newest cached
/// `m.replace`, and that edit's identity. The service keeps the identity, so a
/// later aggregate refresh can tell a live edit it has not folded in yet from
/// a root whose content has not moved.
struct HydratedThreadRoot {
    item: TimelineItem,
    reply_quote_media: Option<HydratedRootQuoteMedia>,
    root_edit_event_id: Option<String>,
}

pub(super) async fn load_exact_timeline_event_projection_with_media(
    session: &MatrixClientSession,
    key: &TimelineKey,
    event_id: &str,
) -> Result<(TimelineItem, Option<HydratedRootQuoteMedia>), OperationFailureKind> {
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: key.room_id().to_owned(),
        root_event_id: event_id.to_owned(),
        activity_event_id: event_id.to_owned(),
        activity_timestamp_ms: None,
        activity_sender: None,
        activity_sender_label: None,
        activity_body_preview: None,
    };
    let client = session.client();
    let own_user_id = client.user_id();
    let hydrated = load_thread_root_projection_item(session, key, own_user_id, &activity).await?;
    let mut item = hydrated.item;
    let media = hydrated.reply_quote_media;
    if let TimelineKind::Thread { root_event_id, .. } = &key.kind {
        item.thread_root = Some(root_event_id.clone());
    }
    Ok((item, media))
}

async fn load_thread_root_projection_item(
    session: &MatrixClientSession,
    key: &TimelineKey,
    own_user_id: Option<&matrix_sdk::ruma::UserId>,
    activity: &ThreadRootProjectionActivity,
) -> Result<HydratedThreadRoot, OperationFailureKind> {
    let room_id = matrix_sdk::ruma::RoomId::parse(activity.room_id.as_str())
        .map_err(|_| OperationFailureKind::Invalid)?;
    let room = session
        .client()
        .get_room(&room_id)
        .ok_or(OperationFailureKind::NotFound)?;
    load_thread_root_projection_item_from_room(&room, key, own_user_id, activity).await
}

async fn load_thread_root_projection_item_from_room(
    room: &matrix_sdk::Room,
    key: &TimelineKey,
    own_user_id: Option<&matrix_sdk::ruma::UserId>,
    activity: &ThreadRootProjectionActivity,
) -> Result<HydratedThreadRoot, OperationFailureKind> {
    let root_event_id = matrix_sdk::ruma::EventId::parse(activity.root_event_id.as_str())
        .map_err(|_| OperationFailureKind::Invalid)?;
    let loaded = room
        .load_or_fetch_event(&root_event_id, None)
        .await
        .map_err(|error| classify_thread_request_error(&error))?;
    let raw: serde_json::Value =
        serde_json::from_str(loaded.raw().json().get()).map_err(|_| OperationFailureKind::Sdk)?;
    let sender_id = raw
        .get("sender")
        .and_then(serde_json::Value::as_str)
        .and_then(|sender| matrix_sdk::ruma::UserId::parse(sender).ok());
    let sender_profile = match sender_id {
        Some(sender_id) => room
            .get_member_no_sync(sender_id.as_ref())
            .await
            .ok()
            .flatten(),
        None => None,
    };
    let sender_label = sender_profile
        .as_ref()
        .and_then(|member| member.display_name())
        .map(str::to_owned);
    let sender_avatar = sender_profile
        .as_ref()
        .and_then(|member| member.avatar_url())
        .map(|avatar_url| AvatarImage {
            mxc_uri: avatar_url.to_string(),
            thumbnail: AvatarThumbnailState::NotRequested,
        });
    let relation_events = match room
        .client()
        .event_cache()
        .ok_or(OperationFailureKind::Sdk)?
        .room(room.room_id())
        .await
    {
        Ok((cache, _drop_handles)) => cache
            .find_event_relations(&root_event_id, None)
            .await
            .unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    let relation_json = relation_events
        .iter()
        .filter_map(cached_relation_json)
        .collect::<Vec<_>>();
    let root_edit_event_id =
        newest_cached_replacement_event_id(&relation_json, root_event_id.as_str());
    // #2205: the fetch above returns the original content, and an edit of the
    // root is cached only as a relation event. Fold in the newest valid one, so
    // an out-of-window root row shows the body and Edited marker the thread
    // pane shows. Same selection rule as `get_message`; an edit that never
    // reached this device is not in the cache and cannot be picked up here.
    let root_is_redacted = raw
        .get("unsigned")
        .and_then(|unsigned| unsigned.get("redacted_because"))
        .is_some();
    let edit = if root_is_redacted {
        None
    } else {
        super::direct_message::latest_valid_edit(&loaded, &relation_events)
            .and_then(cached_relation_json)
    };
    let edited = edit
        .as_ref()
        .and_then(|edit| root_raw_with_edit(&raw, edit));
    let is_edited = edited.is_some();
    let raw = edited.unwrap_or(raw);
    let reply_quote_media = super::item_projection::raw_event_reply_quote_media(&raw);
    let context = ThreadRootProjectionRenderContext {
        sender_label,
        sender_avatar,
        reactions: reaction_groups_from_cached_relation_events(
            relation_json,
            root_event_id.as_str(),
            own_user_id,
        ),
        is_edited,
    };
    let item =
        thread_root_projection_item_from_raw_with_context(key, own_user_id, activity, raw, context)
            .ok_or(OperationFailureKind::Sdk)?;
    Ok(HydratedThreadRoot {
        item,
        reply_quote_media,
        root_edit_event_id,
    })
}

/// #2239: the newest cached `m.replace` naming `root_event_id`.
///
/// This is an identity marker for the relations a stored root copy was built
/// from, not the edit the projection applies: the caller only compares it with
/// the marker its copy recorded, so a cached replacement that `root_raw_with_edit`
/// cannot render still makes the copy stale once instead of on every refresh.
fn newest_cached_replacement_event_id(
    relation_events: &[serde_json::Value],
    root_event_id: &str,
) -> Option<String> {
    let mut newest: Option<(u64, String)> = None;
    for event in relation_events {
        let Some(relates_to) = event
            .get("content")
            .and_then(|content| content.get("m.relates_to"))
        else {
            continue;
        };
        if relates_to
            .get("rel_type")
            .and_then(serde_json::Value::as_str)
            != Some("m.replace")
            || relates_to
                .get("event_id")
                .and_then(serde_json::Value::as_str)
                != Some(root_event_id)
        {
            continue;
        }
        let Some(event_id) = event.get("event_id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let candidate = (
            event
                .get("origin_server_ts")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
            event_id.to_owned(),
        );
        if newest.as_ref().is_none_or(|current| candidate > *current) {
            newest = Some(candidate);
        }
    }
    newest.map(|(_, event_id)| event_id)
}

/// #2239: the newest cached replacement for a root, read from the event cache
/// only. A refresh uses it to decide whether the stored root copy is stale.
async fn cached_root_edit_event_id(
    client: &matrix_sdk::Client,
    room_id: &matrix_sdk::ruma::RoomId,
    root_event_id: &matrix_sdk::ruma::EventId,
) -> Option<String> {
    let event_cache = client.event_cache()?;
    let (cache, _drop_handles) = event_cache.room(room_id).await.ok()?;
    let relation_events = cache.find_event_relations(root_event_id, None).await.ok()?;
    newest_cached_replacement_event_id(
        &relation_events
            .iter()
            .filter_map(cached_relation_json)
            .collect::<Vec<_>>(),
        root_event_id.as_str(),
    )
}

/// The cached relation event as the JSON the raw-event projection reads.
fn cached_relation_json(
    event: &matrix_sdk::deserialized_responses::TimelineEvent,
) -> Option<serde_json::Value> {
    serde_json::from_str(event.raw().json().get()).ok()
}

/// The root event with `edit`'s `m.new_content` as its content (#2205).
///
/// An edit replaces the message content only: the SDK's own aggregation keeps
/// the root's relations when it applies an edit (`Message::apply_edit` swaps
/// `msgtype` and mentions), so the root's `m.relates_to` is restored here. A
/// reply root keeps its quote target, and an edit cannot add or change one.
/// `None` when the edit carries no replacement content this projection can
/// render, which leaves the root unedited.
fn root_raw_with_edit(
    root_raw: &serde_json::Value,
    edit: &serde_json::Value,
) -> Option<serde_json::Value> {
    let mut content = edit.get("content")?.get("m.new_content")?.clone();
    let content_object = content.as_object_mut()?;
    match root_raw
        .get("content")
        .and_then(|content| content.get("m.relates_to"))
    {
        Some(relates_to) => {
            content_object.insert("m.relates_to".to_owned(), relates_to.clone());
        }
        None => {
            content_object.remove("m.relates_to");
        }
    }
    let mut edited = root_raw.clone();
    edited["content"] = content;
    Some(edited)
}

/// Build the latest Activity projection for only the affected roots, using the
/// committed rank map and the incremental reply index. Work follows the
/// affected roots' replies, never the retained window length.
pub(super) fn targeted_thread_root_activities(
    room_id: &str,
    navigation_items: &[TimelineItem],
    ranks: &HashMap<String, u64>,
    index: &RoomThreadActivityIndex,
    affected_roots: &HashSet<String>,
    cache: &mut PreviewProjectionCache,
) -> HashMap<String, ThreadRootProjectionActivity> {
    let mut activities_by_root = HashMap::new();
    for root_event_id in affected_roots {
        let Some(replies) = index.replies_for_root(root_event_id) else {
            continue;
        };
        let winner = replies
            .iter()
            .filter_map(|event_id| {
                let rank = usize::try_from(*ranks.get(event_id)?).ok()?;
                let item = navigation_items.get(rank)?;
                is_attention_eligible_event(item).then_some((item.timestamp_ms, event_id, item))
            })
            .max_by_key(|(timestamp, event_id, _)| (*timestamp, *event_id));
        if let Some((_, _, item)) = winner
            && let Some(activity) =
                thread_root_projection_activity_from_item_with_cache(room_id, item, cache)
        {
            activities_by_root.insert(activity.root_event_id.clone(), activity);
        }
    }
    activities_by_root
}

fn thread_root_projection_activity_from_item(
    room_id: &str,
    item: &TimelineItem,
) -> Option<ThreadRootProjectionActivity> {
    let mut cache = PreviewProjectionCache::default();
    thread_root_projection_activity_from_item_with_cache(room_id, item, &mut cache)
}

fn thread_root_projection_activity_from_item_with_cache(
    room_id: &str,
    item: &TimelineItem,
    cache: &mut PreviewProjectionCache,
) -> Option<ThreadRootProjectionActivity> {
    if !matches!(item.id, TimelineItemId::Event { .. }) || item.is_redacted || item.is_hidden {
        return None;
    }
    let TimelineItemId::Event { event_id } = &item.id else {
        return None;
    };
    let root_event_id = item.thread_root.as_deref()?.trim();
    if root_event_id.is_empty() {
        return None;
    }
    let projection = cache.activity_preview(item);
    let preview = projection.preview?;
    Some(ThreadRootProjectionActivity {
        activity_preview_formulas: projection.formulas,
        room_id: room_id.to_owned(),
        root_event_id: root_event_id.to_owned(),
        activity_event_id: event_id.clone(),
        activity_timestamp_ms: item.timestamp_ms,
        activity_sender: item.sender.clone(),
        activity_sender_label: item.sender_label.clone(),
        activity_body_preview: Some(preview),
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ThreadSummaryActivityObservation {
    Activity(ThreadRootProjectionActivity),
    Invalidated {
        root_event_id: String,
        activity_event_id: String,
    },
}

pub(super) fn thread_summary_affected_root_event_ids<'a>(
    key: &TimelineKey,
    before: impl IntoIterator<Item = &'a TimelineItem>,
    after: impl IntoIterator<Item = &'a TimelineItem>,
) -> HashSet<String> {
    if !matches!(key.kind, TimelineKind::Room { .. }) {
        return HashSet::new();
    }
    fn collect<'a>(
        items: impl IntoIterator<Item = &'a TimelineItem>,
    ) -> HashMap<String, (String, &'a TimelineItem)> {
        items
            .into_iter()
            .filter_map(|item| {
                let event_id = timeline_item_event_id(item)?.to_owned();
                let root_event_id = item
                    .thread_root
                    .as_deref()
                    .map(str::trim)
                    .filter(|root| !root.is_empty())
                    .map(str::to_owned)
                    .or_else(|| item.thread_summary.as_ref().map(|_| event_id.clone()))?;
                Some((event_id, (root_event_id, item)))
            })
            .collect()
    }
    let before_by_event = collect(before);
    let after_by_event = collect(after);
    let mut affected = HashSet::new();
    for event_id in before_by_event.keys().chain(after_by_event.keys()) {
        let before = before_by_event.get(event_id);
        let after = after_by_event.get(event_id);
        if before == after {
            continue;
        }
        if let Some((root_event_id, _)) = before {
            affected.insert(root_event_id.clone());
        }
        if let Some((root_event_id, _)) = after {
            affected.insert(root_event_id.clone());
        }
    }
    affected
}

pub(super) fn thread_summary_observations_for_windows<'a>(
    key: &TimelineKey,
    before: impl IntoIterator<Item = &'a TimelineItem>,
    after: impl IntoIterator<Item = &'a TimelineItem>,
) -> Vec<ThreadSummaryActivityObservation> {
    let TimelineKind::Thread { root_event_id, .. } = &key.kind else {
        return Vec::new();
    };
    let before = before.into_iter().collect::<Vec<_>>();
    let after = after.into_iter().collect::<Vec<_>>();
    let collect = |items: &[&TimelineItem]| {
        items
            .iter()
            .filter_map(|item| thread_root_projection_activity_from_item(key.room_id(), item))
            .filter(|activity| activity.root_event_id == *root_event_id)
            .map(|activity| (activity.activity_event_id.clone(), activity))
            .collect::<HashMap<_, _>>()
    };
    let before_by_event = collect(&before);
    let after_by_event = collect(&after);
    let after_items_by_event = after
        .iter()
        .filter_map(|item| Some((timeline_item_event_id(item)?.to_owned(), *item)))
        .collect::<HashMap<_, _>>();
    let mut observations = Vec::new();
    for activity in after_by_event.values() {
        if before_by_event
            .get(&activity.activity_event_id)
            .is_none_or(|previous| previous != activity)
        {
            observations.push(ThreadSummaryActivityObservation::Activity(activity.clone()));
        }
    }
    for activity in before_by_event.values() {
        if !after_by_event.contains_key(&activity.activity_event_id)
            && after_items_by_event
                .get(&activity.activity_event_id)
                .is_some_and(|item| item.is_redacted)
        {
            observations.push(ThreadSummaryActivityObservation::Invalidated {
                root_event_id: activity.root_event_id.clone(),
                activity_event_id: activity.activity_event_id.clone(),
            });
        }
    }
    observations.sort_by(|left, right| {
        let left_key = match left {
            ThreadSummaryActivityObservation::Activity(activity) => (
                1u8,
                activity.root_event_id.as_str(),
                activity.activity_event_id.as_str(),
            ),
            ThreadSummaryActivityObservation::Invalidated {
                root_event_id,
                activity_event_id,
            } => (0u8, root_event_id.as_str(), activity_event_id.as_str()),
        };
        let right_key = match right {
            ThreadSummaryActivityObservation::Activity(activity) => (
                1u8,
                activity.root_event_id.as_str(),
                activity.activity_event_id.as_str(),
            ),
            ThreadSummaryActivityObservation::Invalidated {
                root_event_id,
                activity_event_id,
            } => (0u8, root_event_id.as_str(), activity_event_id.as_str()),
        };
        left_key.cmp(&right_key)
    });
    observations
}

/// The exact Room items currently represented by the bounded display replay.
///
/// `navigation_items` deliberately has a wider lifetime than the UI's replay
/// window. It may therefore contain a latest reply that was not rendered. A
/// replay-known root must be reconciled against this context, never the whole
/// navigation cache, or an unrelated cached reply can clear the visible root.
/// Deserializes the public cache/network event just far enough to use the
/// same content-to-rendering functions as a canonical SDK timeline item. The
/// SDK's `EventTimelineItem` constructor is private, so deliberately do not
/// construct a second timeline merely for this projection.
fn message_projection_from_loaded_root_raw(
    raw: &serde_json::Value,
) -> Option<(MessageProjection, bool)> {
    let content = raw.get("content")?.clone();
    match raw.get("type").and_then(serde_json::Value::as_str) {
        Some("m.room.message") => {
            let message = serde_json::from_value::<RoomMessageEventContent>(content).ok()?;
            Some((
                message_projection_from_msgtype(&message.msgtype, message.body()),
                msgtype_carries_editable_caption(&message.msgtype),
            ))
        }
        Some("m.sticker") => {
            let sticker = serde_json::from_value::<StickerEventContent>(content).ok()?;
            Some((sticker_projection_from_body(&sticker.body), false))
        }
        Some("m.room.encrypted") => Some((
            super::item_projection::localized_notice_projection(
                koushi_protocol::event::TimelineNoticeI18nKey::UnableToDecrypt,
                "Unable to decrypt message",
            ),
            false,
        )),
        _ => None,
    }
}

/// Builds the normal reaction DTO from relation events already resident in the
/// event cache. This intentionally accepts only cached records and performs
/// no relation lookup over the network.
fn reaction_groups_from_cached_relation_events(
    events: Vec<serde_json::Value>,
    target_event_id: &str,
    own_user_id: Option<&matrix_sdk::ruma::UserId>,
) -> Vec<ReactionGroup> {
    let mut groups: BTreeMap<String, BTreeMap<String, Option<String>>> = BTreeMap::new();

    for event in events {
        if event.get("type").and_then(serde_json::Value::as_str) != Some("m.reaction") {
            continue;
        }
        let Some(sender) = event
            .get("sender")
            .and_then(serde_json::Value::as_str)
            .filter(|sender| !sender.is_empty())
        else {
            continue;
        };
        let Some(relates_to) = event.pointer("/content/m.relates_to") else {
            continue;
        };
        if relates_to
            .get("rel_type")
            .and_then(serde_json::Value::as_str)
            != Some("m.annotation")
            || relates_to
                .get("event_id")
                .and_then(serde_json::Value::as_str)
                != Some(target_event_id)
        {
            continue;
        }
        let Some(key) = relates_to
            .get("key")
            .and_then(serde_json::Value::as_str)
            .filter(|key| !key.is_empty())
        else {
            continue;
        };
        let reaction_event_id = event
            .get("event_id")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        groups
            .entry(key.to_owned())
            .or_default()
            .entry(sender.to_owned())
            .or_insert(reaction_event_id);
    }

    groups
        .into_iter()
        .map(|(key, senders)| {
            let own_sender = own_user_id.map(matrix_sdk::ruma::UserId::as_str);
            ReactionGroup {
                key,
                count: senders.len().min(u32::MAX as usize) as u32,
                reacted_by_me: own_sender.is_some_and(|own| senders.contains_key(own)),
                my_reaction_event_id: own_sender
                    .and_then(|own| senders.get(own))
                    .cloned()
                    .flatten(),
                sender_preview: senders
                    .keys()
                    .take(super::item_projection::REACTION_SENDER_PREVIEW_LIMIT)
                    .cloned()
                    .map(|user_id| ReactionSender {
                        user_id,
                        display_label: None,
                    })
                    .collect(),
            }
        })
        .collect()
}

#[derive(Default)]
struct ThreadRootProjectionRenderContext {
    sender_label: Option<String>,
    sender_avatar: Option<AvatarImage>,
    reactions: Vec<ReactionGroup>,
    /// The root's newest valid edit was folded into the raw content.
    is_edited: bool,
}

/// #1237: the reply target a raw thread projection should show.
///
/// Mirrors the SDK's thread-focus rule (`extract_reply_and_thread_root`): in a
/// thread timeline an `m.thread` relation with `is_falling_back: true` is the
/// compatibility fallback (normally the root or the previous event), not a real
/// reply, so it must not produce a reply quote. Outside a thread timeline — and
/// for a genuine in-thread reply (`is_falling_back` absent/false) — the
/// `m.in_reply_to` target is kept.
fn thread_in_reply_to_event_id(key: &TimelineKey, content: &serde_json::Value) -> Option<String> {
    let relation = content.get("m.relates_to");
    if matches!(key.kind, TimelineKind::Thread { .. }) {
        let is_thread_relation = relation
            .and_then(|relation| relation.get("rel_type"))
            .and_then(serde_json::Value::as_str)
            == Some("m.thread");
        let is_falling_back = relation
            .and_then(|relation| relation.get("is_falling_back"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        if is_thread_relation && is_falling_back {
            return None;
        }
    }
    relation
        .and_then(|relation| relation.get("m.in_reply_to"))
        .and_then(|reply| reply.get("event_id"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
}

/// Convert the cache/network event payload into a self-contained root DTO
/// without inserting it into the SDK timeline. `load_or_fetch_event` exposes a
/// public decrypted raw event, not the SDK-private `EventTimelineItem`; this
/// path therefore reuses the same message/media/formatted-body helpers as the
/// canonical conversion and augments it with cache-only profile/reaction data.
#[cfg(test)]
fn thread_root_projection_item_from_raw(
    key: &TimelineKey,
    own_user_id: Option<&matrix_sdk::ruma::UserId>,
    activity: &ThreadRootProjectionActivity,
    raw: serde_json::Value,
) -> Option<TimelineItem> {
    thread_root_projection_item_from_raw_with_context(
        key,
        own_user_id,
        activity,
        raw,
        ThreadRootProjectionRenderContext::default(),
    )
}

fn thread_root_projection_item_from_raw_with_context(
    key: &TimelineKey,
    own_user_id: Option<&matrix_sdk::ruma::UserId>,
    activity: &ThreadRootProjectionActivity,
    raw: serde_json::Value,
    context: ThreadRootProjectionRenderContext,
) -> Option<TimelineItem> {
    let event_id = raw.get("event_id")?.as_str()?.to_owned();
    if event_id != activity.root_event_id {
        return None;
    }
    let sender = raw
        .get("sender")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let timestamp_ms = raw
        .get("origin_server_ts")
        .and_then(serde_json::Value::as_u64);
    let content = raw.get("content").unwrap_or(&serde_json::Value::Null);
    let is_redacted = raw
        .get("unsigned")
        .and_then(|unsigned| unsigned.get("redacted_because"))
        .is_some();
    let loaded_root_message = message_projection_from_loaded_root_raw(&raw);
    let has_editable_media_caption = loaded_root_message
        .as_ref()
        .is_some_and(|(_, editable_caption)| *editable_caption);
    let message_projection = loaded_root_message.map(|(projection, _)| projection);
    let body = message_projection
        .as_ref()
        .and_then(|projection| projection.body.clone())
        .or_else(|| {
            (raw.get("type").and_then(serde_json::Value::as_str) == Some("m.room.encrypted"))
                .then(|| "Unable to decrypt message".to_owned())
        });
    let notice_i18n = message_projection
        .as_ref()
        .and_then(|projection| projection.notice_i18n.clone());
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
    let actionable_body = (!is_redacted)
        .then(|| {
            message_projection
                .as_ref()
                .filter(|projection| projection.body_is_user_content)
                .and_then(|projection| projection.body.as_deref())
        })
        .flatten();
    let id = TimelineItemId::Event {
        event_id: event_id.clone(),
    };
    let thread_summary = thread_summary_from_loaded_root_raw(&raw);
    let in_reply_to_event_id = thread_in_reply_to_event_id(key, content);
    // A raw event carries no SDK reply details, so its quote starts like a
    // canonical row's unresolved one and the owning actor settles it (#1120).
    let reply_quote = in_reply_to_event_id.as_deref().map(|event_id| {
        super::reply_quote_hydration::placeholder_quote(
            event_id,
            koushi_state::ReplyQuoteState::Loading,
        )
    });

    Some(TimelineItem {
        id,
        sender: sender.clone(),
        sender_label: context.sender_label,
        sender_avatar: context.sender_avatar,
        body: body.clone(),
        notice_i18n,
        // A thread root is a message, so the "show room and member changes"
        // preference never governs it.
        notice_category: None,
        message_kind,
        spoiler_spans,
        timestamp_ms,
        in_reply_to_event_id,
        formatted: formatted.clone(),
        reply_quote,
        thread_root: None,
        thread_summary,
        media: media.clone(),
        poll: None,
        link_previews: None,
        remote_gifs: Vec::new(),
        link_ranges: link_ranges_for_message_projection(body.as_deref(), formatted.as_ref()),
        mentioned_user_ids: mentioned_user_ids_from_event_json(&raw),
        mentions_room: mentions_room_from_event_json(&raw),
        reactions: context.reactions,
        can_react: !is_redacted
            && timeline_content_is_renderable(body.as_deref(), media.as_ref(), formatted.as_ref()),
        is_redacted,
        // A loaded old root is deliberately visible even if it is a
        // non-message event; the terminal state must be observable rather
        // than triggering another history fetch.
        is_hidden: false,
        can_redact: !is_redacted
            && timeline_content_is_renderable(body.as_deref(), media.as_ref(), formatted.as_ref())
            && own_user_id
                .zip(sender.as_deref())
                .is_some_and(|(own, event_sender)| own.as_str() == event_sender),
        is_edited: context.is_edited,
        can_edit: !is_redacted
            && (actionable_body.is_some() || has_editable_media_caption)
            && own_user_id
                .zip(sender.as_deref())
                .is_some_and(|(own, event_sender)| own.as_str() == event_sender),
        unable_to_decrypt: (raw.get("type").and_then(serde_json::Value::as_str)
            == Some("m.room.encrypted"))
        .then_some(TimelineUnableToDecrypt {
            session_id: None,
            reason: TimelineUnableToDecryptReason::Unknown,
            can_request_keys: false,
            recovery_stage: None,
            recovery_guidance: None,
        }),
        request_state: None,
        actions: message_actions_for_timeline_item(
            key.room_id(),
            &TimelineItemId::Event { event_id },
            actionable_body,
            media.is_some(),
            is_redacted,
            is_pinnable_raw_event(&raw),
        ),
        send_state: None,
        display_metadata: None,
    })
}

/// #1704: the raw-event counterpart of `item_projection::is_pinnable_content`
/// for roots projected from loaded JSON.
pub(super) fn is_pinnable_raw_event(raw: &serde_json::Value) -> bool {
    if raw.get("state_key").is_some() {
        return false;
    }
    match raw.get("type").and_then(serde_json::Value::as_str) {
        Some("m.room.message") => raw
            .get("content")
            .and_then(|content| content.get("msgtype"))
            .is_some_and(serde_json::Value::is_string),
        Some(
            "m.sticker" | "m.room.encrypted" | "m.poll.start" | "org.matrix.msc3381.poll.start",
        ) => true,
        _ => false,
    }
}

fn thread_summary_from_loaded_root_raw(raw: &serde_json::Value) -> Option<ThreadSummaryDto> {
    let summary = raw.get("unsigned")?.get("m.relations")?.get("m.thread")?;
    let latest = summary.get("latest_event");
    Some(ThreadSummaryDto {
        latest_preview_formulas: latest
            .and_then(|event| event.get("content"))
            .map(|content| {
                super::preview_formulas(
                    &crate::timeline::raw_content_spoiler_preview(content).unwrap_or_default(),
                    crate::timeline::raw_content_formatted_body(content),
                )
            })
            .unwrap_or_default(),
        reply_count: summary
            .get("count")
            .and_then(serde_json::Value::as_u64)
            .and_then(|count| u32::try_from(count).ok())
            .unwrap_or(0),
        unread_count: 0,
        latest_event_id: latest
            .and_then(|event| event.get("event_id"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        latest_sender: latest
            .and_then(|event| event.get("sender"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        latest_sender_label: None,
        latest_body_preview: latest
            .and_then(|event| event.get("content"))
            .and_then(crate::timeline::raw_content_spoiler_preview),
        latest_timestamp_ms: latest
            .and_then(|event| event.get("origin_server_ts"))
            .and_then(serde_json::Value::as_u64),
    })
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct ThreadAttentionCounters {
    pub(super) notification_count: u64,
    pub(super) highlight_count: u64,
    pub(super) live_event_marker_count: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ThreadAttentionObservation {
    Live,
    Backfill,
    Replay,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct ThreadAttentionBatchProvenance {
    event_observations: HashMap<String, ThreadAttentionObservation>,
}

pub(super) fn gap_repair_projections_from_sdk_diffs(
    diffs: &[eyeball_im::VectorDiff<Arc<SdkTimelineItem>>],
) -> BTreeSet<CausalProjectionId> {
    let mut projections = BTreeSet::new();
    let mut observe = |item: &Arc<SdkTimelineItem>| {
        if let Some(projection) = item
            .as_event()
            .and_then(EventTimelineItem::gap_repair_projection)
        {
            projections.insert(CausalProjectionId::decode_transport(projection));
        }
    };
    for diff in diffs {
        match diff {
            eyeball_im::VectorDiff::PushFront { value }
            | eyeball_im::VectorDiff::PushBack { value }
            | eyeball_im::VectorDiff::Insert { value, .. }
            | eyeball_im::VectorDiff::Set { value, .. } => observe(value),
            eyeball_im::VectorDiff::Reset { values }
            | eyeball_im::VectorDiff::Append { values } => {
                for value in values {
                    observe(value);
                }
            }
            eyeball_im::VectorDiff::Remove { .. }
            | eyeball_im::VectorDiff::Truncate { .. }
            | eyeball_im::VectorDiff::Clear
            | eyeball_im::VectorDiff::PopFront
            | eyeball_im::VectorDiff::PopBack => {}
        }
    }
    projections
}

fn thread_attention_observation_from_event_origin(
    origin: Option<EventItemOrigin>,
) -> ThreadAttentionObservation {
    match origin {
        Some(EventItemOrigin::Sync) => ThreadAttentionObservation::Live,
        Some(EventItemOrigin::Pagination) => ThreadAttentionObservation::Backfill,
        Some(EventItemOrigin::Cache) | Some(EventItemOrigin::Local) | None => {
            ThreadAttentionObservation::Replay
        }
    }
}

impl ThreadAttentionBatchProvenance {
    pub(super) fn from_sdk_diffs(diffs: &[eyeball_im::VectorDiff<Arc<SdkTimelineItem>>]) -> Self {
        let mut provenance = Self::default();
        for diff in diffs {
            match diff {
                eyeball_im::VectorDiff::PushFront { value }
                | eyeball_im::VectorDiff::PushBack { value }
                | eyeball_im::VectorDiff::Insert { value, .. }
                | eyeball_im::VectorDiff::Set { value, .. } => {
                    provenance.observe_sdk_item(value, None);
                }
                // Reset and Append are replay/full-window shapes. Even if an
                // individual SDK item retains Sync origin, this delivery is
                // not evidence that it first arrived live in this actor.
                eyeball_im::VectorDiff::Reset { values }
                | eyeball_im::VectorDiff::Append { values } => {
                    for value in values {
                        provenance
                            .observe_sdk_item(value, Some(ThreadAttentionObservation::Replay));
                    }
                }
                eyeball_im::VectorDiff::Remove { .. }
                | eyeball_im::VectorDiff::Truncate { .. }
                | eyeball_im::VectorDiff::Clear
                | eyeball_im::VectorDiff::PopFront
                | eyeball_im::VectorDiff::PopBack => {}
            }
        }
        provenance
    }

    fn from_timeline_items(
        items: &[TimelineItem],
        observation: ThreadAttentionObservation,
    ) -> Self {
        let event_observations = items
            .iter()
            .filter_map(|item| match &item.id {
                TimelineItemId::Event { event_id } => Some((event_id.clone(), observation)),
                TimelineItemId::Transaction { .. } | TimelineItemId::Synthetic { .. } => None,
            })
            .collect();
        Self { event_observations }
    }

    fn observe_sdk_item(
        &mut self,
        item: &Arc<SdkTimelineItem>,
        forced: Option<ThreadAttentionObservation>,
    ) {
        let Some(event) = item.as_event() else {
            return;
        };
        let Some(event_id) = event.event_id() else {
            return;
        };
        let observation = forced
            .unwrap_or_else(|| thread_attention_observation_from_event_origin(event.origin()));
        self.event_observations
            .entry(event_id.to_string())
            .and_modify(|existing| {
                if *existing != observation {
                    *existing = ThreadAttentionObservation::Replay;
                }
            })
            .or_insert(observation);
    }

    pub(super) fn observation_for(&self, event_id: &str) -> Option<ThreadAttentionObservation> {
        self.event_observations.get(event_id).copied()
    }
}

#[derive(Debug, Default)]
pub(super) struct ThreadAttentionTracker {
    pub(super) receipt_event_id: Option<String>,
    pub(super) observed_reply_event_ids: HashSet<String>,
    pub(super) attention_event_ids: HashSet<String>,
    pub(super) counts: ThreadAttentionCounters,
}

impl ThreadAttentionTracker {
    pub(super) fn hydrate(
        key: &TimelineKey,
        items: &[TimelineItem],
        own_user_id: Option<&str>,
        receipt_event_id: Option<String>,
    ) -> Self {
        let mut tracker = Self {
            receipt_event_id,
            ..Self::default()
        };
        tracker.observe_without_increment(key, items);
        if let (TimelineKind::Thread { root_event_id, .. }, Some(receipt_event_id)) =
            (&key.kind, tracker.receipt_event_id.as_deref())
            && let Some(receipt_position) = items.iter().position(|item| {
                matches!(
                    &item.id,
                    TimelineItemId::Event { event_id } if event_id == receipt_event_id
                )
            })
        {
            tracker.attention_event_ids.extend(
                items
                    .iter()
                    .skip(receipt_position.saturating_add(1))
                    .filter_map(|item| {
                        matching_remote_thread_reply_event_id(item, root_event_id, own_user_id)
                            .map(str::to_owned)
                    }),
            );
            tracker.refresh_counts();
        }
        tracker
    }

    pub(super) fn reconcile(
        &mut self,
        key: &TimelineKey,
        items: &[TimelineItem],
        own_user_id: Option<&str>,
        observation: ThreadAttentionObservation,
    ) -> Option<AppAction> {
        let provenance = ThreadAttentionBatchProvenance::from_timeline_items(items, observation);
        self.reconcile_batch(key, items, own_user_id, &provenance)
    }

    pub(super) fn reconcile_batch(
        &mut self,
        key: &TimelineKey,
        items: &[TimelineItem],
        own_user_id: Option<&str>,
        provenance: &ThreadAttentionBatchProvenance,
    ) -> Option<AppAction> {
        let TimelineKind::Thread { root_event_id, .. } = &key.kind else {
            return None;
        };
        let previous = self.counts;
        let eligible_reply_event_ids = items
            .iter()
            .filter(|item| is_attention_eligible_event(item))
            .filter_map(|item| matching_thread_reply_event_id(item, root_event_id))
            .collect::<HashSet<_>>();
        self.attention_event_ids
            .retain(|event_id| eligible_reply_event_ids.contains(event_id.as_str()));
        let event_positions = items
            .iter()
            .enumerate()
            .filter_map(|(position, item)| match &item.id {
                TimelineItemId::Event { event_id } => Some((event_id.as_str(), position)),
                TimelineItemId::Transaction { .. } | TimelineItemId::Synthetic { .. } => None,
            })
            .collect::<HashMap<_, _>>();
        let receipt_position = self
            .receipt_event_id
            .as_deref()
            .and_then(|receipt_event_id| event_positions.get(receipt_event_id).copied());
        if let Some(receipt_position) = receipt_position {
            self.attention_event_ids.retain(|event_id| {
                event_positions
                    .get(event_id.as_str())
                    .is_none_or(|position| *position > receipt_position)
            });
        }

        for (position, item) in items.iter().enumerate() {
            if !is_attention_eligible_event(item) {
                continue;
            }
            let Some(stable_event_id) = matching_thread_reply_event_id(item, root_event_id) else {
                continue;
            };
            let Some(observation) = provenance.observation_for(stable_event_id) else {
                continue;
            };
            let is_authoritatively_unread =
                receipt_position.is_some_and(|receipt_position| position > receipt_position);
            let may_add_attention = observation == ThreadAttentionObservation::Live
                || (observation == ThreadAttentionObservation::Replay && is_authoritatively_unread);
            if !may_add_attention {
                self.observed_reply_event_ids
                    .insert(stable_event_id.to_owned());
                continue;
            }
            if self.observed_reply_event_ids.contains(stable_event_id) {
                continue;
            }
            if own_user_id.is_some_and(|own_user_id| item.sender.as_deref() == Some(own_user_id)) {
                self.observed_reply_event_ids
                    .insert(stable_event_id.to_owned());
                continue;
            }
            if receipt_position.is_some_and(|receipt_position| position <= receipt_position) {
                self.observed_reply_event_ids
                    .insert(stable_event_id.to_owned());
                continue;
            }
            self.observed_reply_event_ids
                .insert(stable_event_id.to_owned());
            self.attention_event_ids.insert(stable_event_id.to_owned());
        }

        self.refresh_counts();
        (self.counts != previous)
            .then(|| thread_attention_action(self.counts, key))
            .flatten()
    }

    pub(super) fn acknowledge(
        &mut self,
        key: &TimelineKey,
        items: &[TimelineItem],
        event_id: String,
    ) -> Option<AppAction> {
        let TimelineKind::Thread { root_event_id, .. } = &key.kind else {
            return None;
        };
        let eligible_reply_event_ids = items
            .iter()
            .filter(|item| is_attention_eligible_event(item))
            .filter_map(|item| matching_thread_reply_event_id(item, root_event_id))
            .collect::<HashSet<_>>();
        self.attention_event_ids.retain(|attention_event_id| {
            eligible_reply_event_ids.contains(attention_event_id.as_str())
        });
        self.receipt_event_id = Some(event_id.clone());
        let positions = items
            .iter()
            .enumerate()
            .filter_map(|(position, item)| match &item.id {
                TimelineItemId::Event { event_id } => Some((event_id.as_str(), position)),
                TimelineItemId::Transaction { .. } | TimelineItemId::Synthetic { .. } => None,
            })
            .collect::<HashMap<_, _>>();
        let receipt_position = positions.get(event_id.as_str()).copied();
        self.attention_event_ids.retain(|attention_event_id| {
            match (
                receipt_position,
                positions.get(attention_event_id.as_str()).copied(),
            ) {
                (Some(receipt_position), Some(attention_position)) => {
                    attention_position > receipt_position
                }
                // A receipt outside the retained window is authoritative as a
                // future baseline, but its ordering relative to retained
                // attention is unknown. Preserve the count until the SDK gives
                // us a correlatable canonical position.
                (None, _) => true,
                (Some(_), None) => false,
            }
        });
        self.refresh_counts();
        thread_attention_action(self.counts, key)
    }

    fn observe_without_increment(&mut self, key: &TimelineKey, items: &[TimelineItem]) {
        let TimelineKind::Thread { root_event_id, .. } = &key.kind else {
            return;
        };
        self.observed_reply_event_ids.extend(
            items
                .iter()
                .filter(|item| is_attention_eligible_event(item))
                .filter_map(|item| {
                    matching_thread_reply_event_id(item, root_event_id).map(str::to_owned)
                }),
        );
    }

    fn refresh_counts(&mut self) {
        let count = self.attention_event_ids.len() as u64;
        self.counts.notification_count = count;
        self.counts.live_event_marker_count = count;
    }
}

impl TimelineActor {
    /// Detect Room thread replies whose root is not present in the canonical
    /// SDK item window. The projection service is deliberately out-of-band:
    /// this method never creates a VectorDiff, calls Room pagination, or
    /// asks the viewport/anchor path to materialize an event.
    pub(super) async fn maybe_hydrate_missing_thread_roots(
        &mut self,
        refresh_root_event_ids: Option<HashSet<String>>,
    ) {
        if !matches!(self.key.kind, TimelineKind::Room { .. }) {
            return;
        }

        let (
            activities_by_root,
            missing_activities,
            canonical_root_event_ids,
            redacted_activity_event_ids,
        ) = if let Some(affected_roots) = refresh_root_event_ids.as_ref() {
            // Targeted update: visit only replies belonging to the changed
            // roots. The index and rank map are both maintained from the
            // committed batch, so unrelated history is never scanned.
            let activities_by_root = {
                let position = self.position_tx.borrow();
                targeted_thread_root_activities(
                    self.key.room_id(),
                    &self.navigation_items,
                    &position.ranks,
                    &self.thread_activity_index,
                    affected_roots,
                    &mut self.preview_cache,
                )
            };
            let canonical_root_event_ids = affected_roots
                .iter()
                .filter(|root| self.thread_activity_index.is_canonical_root(root))
                .cloned()
                .collect();
            let missing_activities = activities_by_root
                .values()
                .filter(|activity| !self.timeline_contains_event_id(&activity.root_event_id))
                .cloned()
                .collect();
            let tracked = self
                .thread_root_projection_service
                .lock()
                .expect("thread-root projection service lock must not be poisoned")
                .active_activities(self.key.room_id());
            let redacted_activity_event_ids = tracked
                .values()
                .map(|activity| activity.activity_event_id.as_str())
                .filter(|event_id| self.thread_activity_index.is_redacted(event_id))
                .map(ToOwned::to_owned)
                .collect();
            (
                activities_by_root,
                missing_activities,
                canonical_root_event_ids,
                redacted_activity_event_ids,
            )
        } else {
            let activities_by_root = self
                .navigation_items
                .iter()
                .filter_map(|item| {
                    thread_root_projection_activity_from_item_with_cache(
                        self.key.room_id(),
                        item,
                        &mut self.preview_cache,
                    )
                })
                .fold(HashMap::new(), |mut selected, activity| {
                    let should_replace = selected.get(&activity.root_event_id).is_none_or(
                        |existing: &ThreadRootProjectionActivity| {
                            activity_is_newer(&activity, existing)
                        },
                    );
                    if should_replace {
                        selected.insert(activity.root_event_id.clone(), activity);
                    }
                    selected
                });
            let missing_activities = activities_by_root
                .values()
                .filter(|activity| !self.timeline_contains_event_id(&activity.root_event_id))
                .cloned()
                .collect();
            let canonical_root_event_ids = self
                .navigation_items
                .iter()
                .filter(|item| item.thread_root.is_none() && item.thread_summary.is_some())
                .filter_map(timeline_item_event_id)
                .map(ToOwned::to_owned)
                .collect();
            let redacted_activity_event_ids = self
                .navigation_items
                .iter()
                .filter(|item| item.is_redacted)
                .filter_map(timeline_item_event_id)
                .map(ToOwned::to_owned)
                .collect();
            (
                activities_by_root,
                missing_activities,
                canonical_root_event_ids,
                redacted_activity_event_ids,
            )
        };
        let committed = commit_prepared_thread_root_hydration_for_generation(
            &self.thread_root_projection_service,
            &self.timeline_actor_generations,
            &self.action_tx,
            &self.manager_tx,
            &self.key,
            self.actor_generation,
            self.own_user_id.clone(),
            PreparedThreadRootHydration {
                activities_by_root,
                missing_activities,
                canonical_root_event_ids,
                redacted_activity_event_ids,
                refresh_root_event_ids,
            },
        )
        .await;
        if committed {
            let display_diffs = self.reproject_display_items();
            if !display_diffs.is_empty() {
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
                    self.next_batch_id = koushi_protocol::ids::TimelineBatchId(batch_id.0 + 1);
                    self.emit_navigation_if_changed();
                }
            }
            // #1634: a root hydrated off-window is tracked only after this commit.
            self.refresh_thread_unread_counts(false).await;
        }
    }
}

#[cfg(test)]
mod tests;
