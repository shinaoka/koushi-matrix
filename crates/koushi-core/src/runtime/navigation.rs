//! Runtime navigation persistence and projection helpers.

use super::{AppActor, composer_draft_session_key};
use crate::executor;
use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel, record};
use koushi_protocol::command::{
    AppCommand, CoreCommand, EventNavigationMissingTargetPolicy, RoomCommand,
};
use koushi_protocol::event::{CoreEvent, IntentNoOpReason, IntentOutcome};
use koushi_protocol::failure::{CoreFailure, TimelineFailureKind};
use koushi_protocol::ids::{RequestId, TimelineGeneration, TimelineKey, TimelineKind};
use koushi_state::{
    AppAction, AppEffect, AppState, EventNavigationSource, FocusedContextState, HomeSelection,
    MAX_SPACE_LOCAL_PRESENTATIONS, NavigationPreferenceUpdate, NavigationState, SessionState,
    SpaceLocalPresentation, SpaceLocalPresentations, reduce,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum NavigationPersistenceStatus {
    Unloaded,
    Loaded(koushi_protocol::SessionKeyId),
    LoadFailed(koushi_protocol::SessionKeyId),
}

pub(super) use crate::timeline::EVENT_NAVIGATION_TIMEOUT;

/// #971: a scroll gesture updates the room scroll anchor about ten times a
/// second, and every distinct anchor changes `NavigationState`. Persisting each
/// one cost a full encrypt + `sync_all()` + rename. Anchor-driven writes are
/// coalesced behind this window; explicit preference mutations bypass it.
pub(super) const NAVIGATION_PERSIST_DEBOUNCE: std::time::Duration =
    std::time::Duration::from_millis(500);

pub(super) struct PendingNavigationPersist {
    pub(super) key_id: koushi_protocol::SessionKeyId,
    pub(super) navigation: NavigationState,
    pub(super) deadline: std::time::Instant,
}

pub(super) fn spawn_event_navigation_deadline(
    tx: tokio::sync::mpsc::UnboundedSender<EventNavigationPrepared>,
    prepared: EventNavigationPrepared,
    duration: std::time::Duration,
) -> super::AbortOnDrop<()> {
    super::AbortOnDrop::new(executor::spawn(async move {
        executor::sleep(duration).await;
        let _ = tx.send(prepared);
    }))
}

async fn stop_event_navigation_task(task: &mut Option<super::AbortOnDrop<()>>) {
    let Some(mut task) = task.take() else {
        return;
    };
    task.abort();
    let _ = task.take().await;
}

/// #1848/#1850: the Space, room, room-list filter, and per-Space selection
/// memory a pending event navigation displaced. A cancel restores them; a
/// superseding navigation keeps the earliest snapshot.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct PriorSelection {
    pub(super) space_id: Option<String>,
    pub(super) room_id: Option<String>,
    pub(super) active_filter: koushi_state::RoomListFilter,
    pub(super) last_selection_by_space_id:
        std::collections::BTreeMap<String, koushi_state::SpaceNavigationSelection>,
    pub(super) last_room_by_space_id: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct PendingEventNavigation {
    pub(super) request_id: RequestId,
    pub(super) select_request_id: RequestId,
    pub(super) room_id: String,
    pub(super) event_id: String,
    pub(super) source: EventNavigationSource,
    pub(super) generation: u64,
    pub(super) prior_selection: PriorSelection,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct EventNavigationPrepared {
    pub(super) request_id: RequestId,
    pub(super) room_id: String,
    pub(super) event_id: String,
    pub(super) generation: u64,
    pub(super) result: crate::account::RoomEventLookupResult,
    /// #1981: the live room timeline's display window already shows the
    /// target as a row, so `result` is `Located` without a thread root and no
    /// network lookup ran.
    pub(super) shown_in_live_room: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct PendingFocusedNavigation {
    pub(super) projection_request_id: RequestId,
    pub(super) key: TimelineKey,
    pub(super) room_id: String,
    pub(super) event_id: String,
    pub(super) allow_live_fallback: bool,
    pub(super) generation: Option<TimelineGeneration>,
}

pub(super) fn event_navigation_owner_cleanup_required(
    previous: &koushi_state::EventNavigationState,
    current: &koushi_state::EventNavigationState,
) -> bool {
    !matches!(previous, koushi_state::EventNavigationState::Idle)
        && matches!(current, koushi_state::EventNavigationState::Idle)
}

#[cfg(test)]
pub(super) fn action_supersedes_event_navigation(action: &AppAction) -> bool {
    matches!(
        action,
        AppAction::SelectRoom { .. }
            | AppAction::OpenThread { .. }
            | AppAction::EnterAnchoredTimeline { .. }
            | AppAction::ReturnMainTimelineToLive { .. }
            | AppAction::CloseFocusedContext
    )
}

pub(super) fn is_internal_event_navigation_select(
    pending: Option<&PendingEventNavigation>,
    pending_select: &std::collections::HashMap<String, std::collections::VecDeque<RequestId>>,
    action: &AppAction,
) -> bool {
    let AppAction::SelectRoom { room_id } = action else {
        return false;
    };
    let Some(pending) = pending else {
        return false;
    };
    pending.room_id == *room_id
        && pending_select
            .get(room_id)
            .and_then(|queue| queue.front())
            .is_some_and(|request_id| *request_id == pending.select_request_id)
}

fn take_committed_focused_navigation(
    pending: &mut Option<PendingFocusedNavigation>,
    commit: &crate::timeline::FocusedProjectionCommitted,
) -> Option<PendingFocusedNavigation> {
    let matches = pending.as_ref().is_some_and(|candidate| {
        candidate.projection_request_id == commit.projection_request_id
            && candidate.key == commit.key
    });
    matches.then(|| {
        pending
            .take()
            .expect("matching pending navigation must exist")
    })
}

pub(super) fn admit_focused_projection_generation(
    latest: &mut std::collections::HashMap<TimelineKey, (u64, koushi_protocol::TimelineGeneration)>,
    commit: &crate::timeline::FocusedProjectionCommitted,
) -> bool {
    let generation = (commit.actor_generation, commit.timeline_generation);
    if latest
        .get(&commit.key)
        .is_some_and(|current| generation < *current)
    {
        return false;
    }
    latest.insert(commit.key.clone(), generation);
    true
}

pub(super) fn focused_navigation_action_after_projection_commit(
    pending: &mut Option<PendingFocusedNavigation>,
    commit: &crate::timeline::FocusedProjectionCommitted,
) -> Option<AppAction> {
    let accepted = take_committed_focused_navigation(pending, commit)?;
    if commit.target_present {
        Some(AppAction::EnterAnchoredTimeline {
            room_id: accepted.room_id,
            event_id: accepted.event_id,
        })
    } else {
        Some(AppAction::CloseFocusedContext)
    }
}

pub(super) fn focused_navigation_outcome_after_reduce(
    state: &AppState,
    navigation: &PendingFocusedNavigation,
    target_found: bool,
) -> IntentOutcome {
    let room_is_active =
        state.navigation.active_room_id.as_deref() == Some(navigation.room_id.as_str());
    let focused_is_closed = state.focused_context == FocusedContextState::Closed;
    let exact_anchor = state
        .navigation
        .main_timeline_anchor
        .as_ref()
        .is_some_and(|anchor| anchor.event_id == navigation.event_id);
    let settled = if target_found {
        room_is_active && exact_anchor
    } else {
        room_is_active && focused_is_closed && state.navigation.main_timeline_anchor.is_none()
    };

    if settled {
        if target_found {
            IntentOutcome::Committed
        } else if navigation.allow_live_fallback {
            IntentOutcome::BenignNoOp(IntentNoOpReason::TimelineTargetMissing)
        } else {
            IntentOutcome::FailedNoOp(IntentNoOpReason::TimelineTargetMissing)
        }
    } else if !matches!(state.session, SessionState::Ready(_)) {
        IntentOutcome::FailedNoOp(IntentNoOpReason::SessionNotReady)
    } else {
        IntentOutcome::FailedNoOp(IntentNoOpReason::RoomNotInState)
    }
}

impl AppActor {
    /// #1981: the main pane renders `room_id`'s live Room timeline, not an
    /// anchored history window.
    fn main_pane_shows_live_room(&self, room_id: &str) -> bool {
        self.state.navigation.active_room_id.as_deref() == Some(room_id)
            && self.state.navigation.main_timeline_anchor.is_none()
    }

    /// #1981: settle on the row the live room timeline already shows. The main
    /// pane stays live; the published `InPlace` target is what the renderer
    /// scrolls to and emphasizes.
    async fn settle_event_navigation_in_place(
        &mut self,
        request_id: RequestId,
        generation: u64,
        event_id: String,
    ) {
        let Some(pending) = self
            .pending_event_navigation
            .as_ref()
            .filter(|pending| pending.request_id == request_id && pending.generation == generation)
            .cloned()
        else {
            return;
        };
        self.pending_event_navigation.take();
        stop_event_navigation_task(&mut self.event_navigation_deadline_task).await;
        let effects = reduce(
            &mut self.state,
            AppAction::EventNavigationInPlace {
                generation,
                event_id,
            },
        );
        self.handle_ui_event_effects(&effects).await;
        let published_generation = self
            .publish_state_delta_from_published()
            .unwrap_or(self.state_generation);
        record(DiagnosticEvent::new(
            DiagnosticLevel::Debug,
            "core.event_navigation",
            "in_place",
        ));
        self.emit(CoreEvent::IntentLifecycle {
            request_id: pending.request_id,
            outcome: IntentOutcome::Committed,
            published_generation,
        });
    }

    async fn settle_event_navigation_live_fallback(
        &mut self,
        request_id: RequestId,
        generation: u64,
    ) {
        let Some(pending) = self
            .pending_event_navigation
            .as_ref()
            .filter(|pending| pending.request_id == request_id && pending.generation == generation)
            .cloned()
        else {
            return;
        };
        // #2039: a focused build that `/context` answered with an absent
        // target settles here after the focused owner was admitted.
        let focused = self
            .pending_focused_navigation
            .as_ref()
            .filter(|focused| {
                focused.projection_request_id == request_id
                    && focused.generation == Some(TimelineGeneration(generation))
            })
            .is_some()
            .then(|| {
                self.pending_focused_navigation
                    .take()
                    .expect("matching focused navigation must exist")
            });
        self.pending_event_navigation.take();
        stop_event_navigation_task(&mut self.event_navigation_task).await;
        stop_event_navigation_task(&mut self.event_navigation_deadline_task).await;
        let mut effects = Vec::new();
        if focused.as_ref().is_some_and(|focused| {
            self.current_focused_context_timeline_key().as_ref() == Some(&focused.key)
        }) {
            effects.extend(reduce(&mut self.state, AppAction::CloseFocusedContext));
        }
        effects.extend(reduce(
            &mut self.state,
            AppAction::EventNavigationLiveFallback { generation },
        ));
        self.handle_ui_event_effects(&effects).await;
        let published_generation = self
            .publish_state_delta_from_published()
            .unwrap_or(self.state_generation);
        self.emit(CoreEvent::IntentLifecycle {
            request_id: pending.request_id,
            outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::TimelineTargetMissing),
            published_generation,
        });
        if let Some(focused) = focused {
            self.release_focused_foreground(&focused.key);
        }
    }

    async fn settle_event_navigation_failure(
        &mut self,
        request_id: RequestId,
        generation: u64,
        kind: koushi_state::EventNavigationFailureKind,
    ) {
        let Some(pending) = self
            .pending_event_navigation
            .as_ref()
            .filter(|pending| pending.request_id == request_id && pending.generation == generation)
            .cloned()
        else {
            return;
        };
        let focused = self
            .pending_focused_navigation
            .as_ref()
            .filter(|focused| {
                focused.projection_request_id == request_id
                    && focused.generation == Some(TimelineGeneration(generation))
            })
            .is_some()
            .then(|| {
                self.pending_focused_navigation
                    .take()
                    .expect("matching focused navigation must exist")
            });
        self.pending_event_navigation.take();
        stop_event_navigation_task(&mut self.event_navigation_task).await;
        stop_event_navigation_task(&mut self.event_navigation_deadline_task).await;
        let outcome = match kind {
            koushi_state::EventNavigationFailureKind::TargetMissing => {
                IntentOutcome::FailedNoOp(IntentNoOpReason::TimelineTargetMissing)
            }
            koushi_state::EventNavigationFailureKind::SessionUnavailable => {
                IntentOutcome::FailedNoOp(IntentNoOpReason::SessionNotReady)
            }
            koushi_state::EventNavigationFailureKind::RoomUnavailable
            | koushi_state::EventNavigationFailureKind::Timeline => {
                IntentOutcome::FailedNoOp(IntentNoOpReason::RoomNotInState)
            }
        };
        let mut effects = Vec::new();
        if focused.as_ref().is_some_and(|focused| {
            self.current_focused_context_timeline_key().as_ref() == Some(&focused.key)
        }) {
            effects.extend(reduce(&mut self.state, AppAction::CloseFocusedContext));
        }
        effects.extend(reduce(
            &mut self.state,
            AppAction::EventNavigationFailed { generation, kind },
        ));
        self.handle_ui_event_effects(&effects).await;
        let published_generation = self
            .publish_state_delta_from_published()
            .unwrap_or(self.state_generation);
        self.emit(CoreEvent::IntentLifecycle {
            request_id: pending.request_id,
            outcome,
            published_generation,
        });
        if let Some(focused) = focused {
            self.release_focused_foreground(&focused.key);
        }
    }

    /// #1146: the event navigation that owns a failed focused subscription,
    /// matched by exact target and pending generation/request.
    pub(super) fn focused_subscription_failure_owner(
        &self,
        room_id: &str,
        event_id: &str,
    ) -> Option<(RequestId, u64)> {
        let focused = self.pending_focused_navigation.as_ref()?;
        let generation = focused.generation?.0;
        if focused.room_id != room_id || focused.event_id != event_id {
            return None;
        }
        self.pending_event_navigation
            .as_ref()
            .filter(|pending| {
                pending.generation == generation
                    && pending.request_id == focused.projection_request_id
            })
            .map(|pending| (pending.request_id, generation))
    }

    /// #1146: a bounded focused-build failure or timeout settles the owning
    /// navigation now instead of leaving it pending until the deadline.
    pub(super) async fn settle_focused_subscription_failure(
        &mut self,
        request_id: RequestId,
        generation: u64,
        failure_kind: koushi_state::OperationFailureKind,
    ) {
        record(
            DiagnosticEvent::new(
                DiagnosticLevel::Debug,
                "core.event_navigation",
                "focused_subscription_failed",
            )
            .field(DiagnosticField::count("generation", generation)),
        );
        // #2039: `/context` is the first remote lookup of a cold jump, so its
        // authoritative absence (`NotFound`) is the missing-target answer the
        // `/event` pre-step used to give. Transport, timeout and SDK failures
        // stay a timeline failure.
        if failure_kind == koushi_state::OperationFailureKind::NotFound {
            if matches!(
                self.state.navigation.event_navigation,
                koushi_state::EventNavigationState::Opening {
                    generation: current,
                    source: koushi_state::EventNavigationSource::Activity
                        | koushi_state::EventNavigationSource::Search,
                } if current == generation
            ) {
                self.settle_event_navigation_live_fallback(request_id, generation)
                    .await;
            } else {
                self.settle_event_navigation_failure(
                    request_id,
                    generation,
                    koushi_state::EventNavigationFailureKind::TargetMissing,
                )
                .await;
            }
            return;
        }
        self.settle_event_navigation_failure(
            request_id,
            generation,
            koushi_state::EventNavigationFailureKind::Timeline,
        )
        .await;
    }

    /// Clears the owner and returns the selection it displaced (#1848), which
    /// only an explicit close restores.
    pub(super) async fn cancel_event_navigation_owner(&mut self) -> Option<PriorSelection> {
        let pending = self.pending_event_navigation.take();
        let prior_selection = pending
            .as_ref()
            .map(|pending| pending.prior_selection.clone());
        stop_event_navigation_task(&mut self.event_navigation_task).await;
        stop_event_navigation_task(&mut self.event_navigation_deadline_task).await;

        let focused_matches = pending.as_ref().is_some_and(|pending| {
            self.pending_focused_navigation
                .as_ref()
                .is_some_and(|focused| {
                    focused.generation == Some(TimelineGeneration(pending.generation))
                })
        });
        let focused_key = focused_matches.then(|| {
            self.pending_focused_navigation
                .take()
                .expect("matching focused navigation must exist")
                .key
        });

        if let Some(pending) = pending.as_ref() {
            remove_pending_select_request(
                &mut self.pending_select,
                &pending.room_id,
                pending.select_request_id,
            );
        }

        let should_clear = !matches!(
            self.state.navigation.event_navigation,
            koushi_state::EventNavigationState::Idle
        );
        let published_generation = if should_clear {
            let effects = reduce(&mut self.state, AppAction::EventNavigationCleared);
            self.handle_ui_event_effects(&effects).await;
            self.publish_state_delta_from_published()
                .unwrap_or(self.state_generation)
        } else {
            self.state_generation
        };

        if let Some(pending) = pending {
            self.emit(CoreEvent::IntentLifecycle {
                request_id: pending.request_id,
                outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::Superseded),
                published_generation,
            });
            if let Some(key) = focused_key {
                // #1060: this runs before a superseding room selection is
                // reduced, so it must not wait for AccountActor admission.
                self.release_focused_foreground(&key);
            }
        }
        prior_selection
    }

    /// #1848/#1850: put back the Space, room, room-list filter, and per-Space
    /// selection memory a cancelled navigation displaced, through one atomic
    /// local-navigation batch. A room is queued in `pending_select` first, or
    /// the reducer drops it.
    pub(super) async fn restore_prior_selection(&mut self, prior: PriorSelection) {
        let restore_snapshot = AppAction::RestorePriorNavigationSnapshot {
            active_filter: prior.active_filter,
            last_selection_by_space_id: prior.last_selection_by_space_id,
            last_room_by_space_id: prior.last_room_by_space_id,
        };
        // #1850: a prior Space with no open room comes back in one batch with
        // the prior filter and Space memory, so neither the displaced
        // navigation's room nor a switched filter is ever published.
        if let Some(space_id) = prior.space_id.clone()
            && prior.room_id.is_none()
        {
            self.commit_local_navigation_batch(vec![
                AppAction::SelectSpaceWithoutRoom { space_id },
                restore_snapshot,
            ])
            .await;
            return;
        }
        let mut actions = Vec::new();
        let current_space = self.state.navigation.active_space_id.clone();
        // SelectSpace(None) is the only action that clears an open room in Home,
        // so a prior Home with no room needs it; a prior room is selected directly.
        let needs_space_select = prior.space_id != current_space
            || (prior.space_id.is_none()
                && prior.room_id.is_none()
                && self.state.navigation.active_room_id.is_some());
        if needs_space_select {
            actions.push(AppAction::SelectSpace {
                space_id: prior.space_id.clone(),
            });
        }
        if let Some(room_id) = prior.room_id
            && (needs_space_select
                || self.state.navigation.active_room_id.as_deref() != Some(room_id.as_str()))
        {
            let select_request_id = self.next_internal_request_id();
            self.pending_select
                .entry(room_id.clone())
                .or_default()
                .push_back(select_request_id);
            actions.push(AppAction::SelectRoom { room_id });
        }
        actions.push(restore_snapshot);
        self.commit_local_navigation_batch(actions).await;
    }

    async fn settle_event_navigation_superseded(
        &mut self,
        select_request_id: RequestId,
        generation: u64,
    ) {
        let Some(pending) = self
            .pending_event_navigation
            .as_ref()
            .filter(|pending| {
                pending.select_request_id == select_request_id && pending.generation == generation
            })
            .cloned()
        else {
            return;
        };
        self.pending_event_navigation.take();
        stop_event_navigation_task(&mut self.event_navigation_task).await;
        stop_event_navigation_task(&mut self.event_navigation_deadline_task).await;
        let focused = self
            .pending_focused_navigation
            .as_ref()
            .filter(|focused| focused.generation == Some(TimelineGeneration(generation)))
            .cloned();
        if focused.is_some() {
            self.pending_focused_navigation.take();
        }
        let effects = reduce(&mut self.state, AppAction::EventNavigationCleared);
        self.handle_ui_event_effects(&effects).await;
        let published_generation = self
            .publish_state_delta_from_published()
            .unwrap_or(self.state_generation);
        self.emit(CoreEvent::IntentLifecycle {
            request_id: pending.request_id,
            outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::Superseded),
            published_generation,
        });
        if let Some(focused) = focused {
            self.release_focused_foreground(&focused.key);
        }
    }

    pub(super) async fn handle_event_navigation_command(
        &mut self,
        request_id: RequestId,
        room_id: String,
        event_id: String,
        source: EventNavigationSource,
        missing_policy: EventNavigationMissingTargetPolicy,
    ) -> bool {
        let expected_policy = match source {
            EventNavigationSource::Activity | EventNavigationSource::Search => {
                EventNavigationMissingTargetPolicy::LiveFallback
            }
            EventNavigationSource::Pinned
            | EventNavigationSource::Notification
            | EventNavigationSource::ReplyQuote => EventNavigationMissingTargetPolicy::Fail,
        };
        if missing_policy != expected_policy {
            self.emit(CoreEvent::OperationFailed {
                request_id,
                failure: CoreFailure::TimelineOperationFailed {
                    kind: TimelineFailureKind::InvalidDirection,
                },
            });
            return false;
        }
        if !matches!(self.state.session, SessionState::Ready(_)) {
            self.emit(CoreEvent::OperationFailed {
                request_id,
                failure: CoreFailure::SessionRequired,
            });
            return false;
        }
        let focused_key = self
            .pending_focused_navigation
            .take()
            .and_then(|pending| pending.generation.is_some().then_some(pending.key));
        let superseded = if let Some(previous) = self.pending_event_navigation.take() {
            remove_pending_select_request(
                &mut self.pending_select,
                &previous.room_id,
                previous.select_request_id,
            );
            stop_event_navigation_task(&mut self.event_navigation_task).await;
            stop_event_navigation_task(&mut self.event_navigation_deadline_task).await;
            Some(previous)
        } else {
            None
        };

        // #1848: a superseding navigation inherits the selection the first
        // one displaced; the room the first one opened is not the user's.
        let prior_selection = match superseded.as_ref() {
            Some(previous) => previous.prior_selection.clone(),
            None => PriorSelection {
                space_id: self.state.navigation.active_space_id.clone(),
                room_id: self.state.navigation.active_room_id.clone(),
                active_filter: self.state.room_list.active_filter,
                last_selection_by_space_id: self
                    .state
                    .navigation
                    .last_selection_by_space_id
                    .clone(),
                last_room_by_space_id: self.state.navigation.last_room_by_space_id.clone(),
            },
        };
        let effects = reduce(
            &mut self.state,
            AppAction::EventNavigationStarted { source },
        );
        self.handle_ui_event_effects(&effects).await;
        let generation = self.state.navigation.event_navigation.generation();
        let published_generation = self
            .publish_state_delta_from_published()
            .unwrap_or(self.state_generation);
        if let Some(previous) = superseded {
            self.emit(CoreEvent::IntentLifecycle {
                request_id: previous.request_id,
                outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::Superseded),
                published_generation,
            });
            record(DiagnosticEvent::new(
                DiagnosticLevel::Debug,
                "core.event_navigation",
                "superseded",
            ));
        }

        let select_request_id = self.next_internal_request_id();
        self.pending_event_navigation = Some(PendingEventNavigation {
            request_id,
            select_request_id,
            room_id: room_id.clone(),
            event_id: event_id.clone(),
            source,
            generation,
            prior_selection,
        });
        // #1634: publish the hold now, not only with the selection: a jump
        // inside the already-open room selects nothing new, and its running
        // live-room repair must stop before the lookup and focused build.
        self.sync_gap_repair_hold();
        self.event_navigation_deadline_task = Some(spawn_event_navigation_deadline(
            self.event_navigation_prepared_tx.clone(),
            EventNavigationPrepared {
                request_id,
                room_id: room_id.clone(),
                event_id,
                generation,
                result: crate::account::RoomEventLookupResult::Failed,
                shown_in_live_room: false,
            },
            EVENT_NAVIGATION_TIMEOUT,
        ));
        if let Some(key) = focused_key {
            // #1060: retire the replaced focused owner without waiting for
            // AccountActor admission ahead of the internal room selection.
            self.release_focused_foreground(&key);
        }

        self.pending_select
            .entry(room_id.clone())
            .or_default()
            .push_back(select_request_id);
        // #1060: the internal selection commits locally, like a user one.
        self.commit_local_navigation(AppAction::SelectRoom { room_id })
            .await;
        true
    }

    /// #1060: reduce AppActor-admitted room/Space navigation through the one
    /// action-batch commit pipeline, then hand the reducer-accepted result to
    /// RoomActor-owned enrichment. Nothing here waits for an AccountActor or
    /// RoomActor mailbox; pinned-event and Space-member network work runs
    /// after the commit and can never gate its publication or terminal.
    pub(super) async fn commit_local_navigation(&mut self, action: AppAction) {
        self.commit_local_navigation_batch(vec![action]).await;
    }

    pub(super) async fn commit_local_navigation_batch(&mut self, actions: Vec<AppAction>) {
        // Earlier commands in this coalesced turn may have changed state
        // without publishing it yet; keep their deltas ahead of this commit.
        self.publish_state_change();
        Box::pin(self.commit_action_batch(actions, super::ActionBatchOrigin::LocalNavigation))
            .await;
    }

    /// Publish reducer-accepted navigation as RoomActor's retained enrichment
    /// demand. Only an accepted selection (including an already-active room)
    /// schedules enrichment; an unknown room leaves the current demand.
    pub(super) fn admit_navigation_enrichment(&self, requested_room_id: Option<&str>) {
        let accepted = requested_room_id
            .is_none_or(|room_id| self.state.navigation.active_room_id.as_deref() == Some(room_id));
        if accepted && let Some(session_key) = navigation_session_key(&self.state) {
            self.account_actor.admit_navigation_enrichment(
                session_key,
                self.state.navigation.active_room_id.clone(),
                self.state.navigation.active_space_id.clone(),
                requested_room_id.is_none(),
            );
        }
    }

    pub(super) async fn handle_event_navigation_select_outcome(
        &mut self,
        select_request_id: RequestId,
        outcome: IntentOutcome,
    ) {
        let Some(pending) = self
            .pending_event_navigation
            .as_ref()
            .filter(|pending| pending.select_request_id == select_request_id)
            .cloned()
        else {
            return;
        };

        if matches!(
            outcome,
            IntentOutcome::BenignNoOp(IntentNoOpReason::Superseded)
        ) {
            self.settle_event_navigation_superseded(select_request_id, pending.generation)
                .await;
            return;
        }

        let failure_kind = match outcome {
            IntentOutcome::FailedNoOp(IntentNoOpReason::SessionNotReady) => {
                Some(koushi_state::EventNavigationFailureKind::SessionUnavailable)
            }
            IntentOutcome::FailedNoOp(_) => {
                Some(koushi_state::EventNavigationFailureKind::RoomUnavailable)
            }
            IntentOutcome::Committed
            | IntentOutcome::BenignNoOp(IntentNoOpReason::AlreadyActive) => None,
            IntentOutcome::BenignNoOp(_) => {
                Some(koushi_state::EventNavigationFailureKind::RoomUnavailable)
            }
        };
        if let Some(kind) = failure_kind {
            self.settle_event_navigation_failure(pending.request_id, pending.generation, kind)
                .await;
            return;
        }

        let account_actor = self.account_actor.clone();
        let prepared_tx = self.event_navigation_prepared_tx.clone();
        let request_id = pending.request_id;
        let room_id = pending.room_id.clone();
        let event_id = pending.event_id.clone();
        let generation = pending.generation;
        // Only a room that was already on screen: a navigation that just
        // changed rooms mounts a new live view whose own entry restore must
        // not race an in-place scroll.
        let ask_live_room = pending.source == EventNavigationSource::ReplyQuote
            && outcome == IntentOutcome::BenignNoOp(IntentNoOpReason::AlreadyActive)
            && self.main_pane_shows_live_room(&room_id);
        self.event_navigation_task = Some(super::AbortOnDrop::new(crate::executor::spawn(
            async move {
                // #1981: a quoted original the live room timeline already shows
                // settles in place. Its answer is a projection fact, so it needs
                // neither the network lookup nor a focused build.
                if ask_live_room {
                    let (shown_tx, shown_rx) = tokio::sync::oneshot::channel();
                    let shown = account_actor
                        .send(crate::account::AccountMessage::RoomTimelineShowsEvent {
                            room_id: room_id.clone(),
                            event_id: event_id.clone(),
                            response_tx: shown_tx,
                        })
                        .await
                        && shown_rx.await.unwrap_or(false);
                    if shown {
                        let _ = prepared_tx.send(EventNavigationPrepared {
                            request_id,
                            room_id,
                            event_id,
                            generation,
                            result: crate::account::RoomEventLookupResult::Located {
                                thread_root_event_id: None,
                            },
                            shown_in_live_room: true,
                        });
                        return;
                    }
                }
                let (response_tx, response_rx) = tokio::sync::oneshot::channel();
                let result = if account_actor
                    .send(crate::account::AccountMessage::FindCachedRoomEvent {
                        request_id,
                        room_id: room_id.clone(),
                        event_id: event_id.clone(),
                        response_tx,
                    })
                    .await
                {
                    response_rx
                        .await
                        .unwrap_or(crate::account::RoomEventLookupResult::Failed)
                } else {
                    crate::account::RoomEventLookupResult::Failed
                };
                let _ = prepared_tx.send(EventNavigationPrepared {
                    request_id,
                    room_id,
                    event_id,
                    generation,
                    result,
                    shown_in_live_room: false,
                });
            },
        )));
    }

    pub(super) async fn handle_event_navigation_prepared(
        &mut self,
        prepared: EventNavigationPrepared,
    ) {
        let Some(pending) = self
            .pending_event_navigation
            .as_ref()
            .filter(|pending| {
                pending.request_id == prepared.request_id
                    && pending.generation == prepared.generation
                    && pending.room_id == prepared.room_id
                    && pending.event_id == prepared.event_id
            })
            .cloned()
        else {
            return;
        };
        stop_event_navigation_task(&mut self.event_navigation_task).await;

        let thread_root_event_id = match prepared.result {
            crate::account::RoomEventLookupResult::Located {
                thread_root_event_id,
            } => thread_root_event_id,
            // #2039: nothing local and nothing fetched yet. The focused build's
            // `/context` is the first remote lookup; its result decides the
            // thread root, absence and failure.
            crate::account::RoomEventLookupResult::NotCached => None,
            crate::account::RoomEventLookupResult::Missing
                if matches!(
                    self.state.navigation.event_navigation,
                    koushi_state::EventNavigationState::Opening {
                        source: koushi_state::EventNavigationSource::Activity
                            | koushi_state::EventNavigationSource::Search,
                        ..
                    }
                ) =>
            {
                self.settle_event_navigation_live_fallback(
                    prepared.request_id,
                    prepared.generation,
                )
                .await;
                return;
            }
            crate::account::RoomEventLookupResult::Missing => {
                self.settle_event_navigation_failure(
                    prepared.request_id,
                    prepared.generation,
                    koushi_state::EventNavigationFailureKind::TargetMissing,
                )
                .await;
                return;
            }
            crate::account::RoomEventLookupResult::Failed => {
                self.settle_event_navigation_failure(
                    prepared.request_id,
                    prepared.generation,
                    koushi_state::EventNavigationFailureKind::Timeline,
                )
                .await;
                return;
            }
        };

        // #1854: a target that is a reply inside a thread belongs to the thread
        // pane. A main-pane focused projection of it is thread-filtered instead
        // of room-shaped: the SDK switches the event-focused cache into thread
        // mode, the room messages around the hit never arrive, and the view's
        // live tail is the thread's last reply.
        if let Some(root_event_id) = thread_root_event_id {
            // #1554: the thread route reduces a whole thread-pane open, so its
            // future is kept off the navigation handler's stack.
            Box::pin(self.handle_event_navigation_thread_target(
                prepared.request_id,
                prepared.generation,
                prepared.room_id,
                prepared.event_id,
                root_event_id,
            ))
            .await;
            return;
        }

        // #1981: the main pane may have left the live room while the query was
        // in flight; the focused path below still opens the target then.
        if prepared.shown_in_live_room && self.main_pane_shows_live_room(&prepared.room_id) {
            self.settle_event_navigation_in_place(
                prepared.request_id,
                prepared.generation,
                prepared.event_id,
            )
            .await;
            return;
        }

        let Some(account_key) = self.current_account_key() else {
            self.settle_event_navigation_failure(
                prepared.request_id,
                prepared.generation,
                koushi_state::EventNavigationFailureKind::SessionUnavailable,
            )
            .await;
            return;
        };
        let key = TimelineKey {
            account_key,
            kind: TimelineKind::Focused {
                room_id: prepared.room_id.clone(),
                event_id: prepared.event_id.clone(),
            },
        };
        let old_key = self
            .unsubscribe_replaced_focused_context_timeline(&prepared.room_id, &prepared.event_id);
        self.pending_focused_navigation = Some(PendingFocusedNavigation {
            projection_request_id: prepared.request_id,
            key,
            room_id: prepared.room_id.clone(),
            event_id: prepared.event_id.clone(),
            allow_live_fallback: matches!(
                pending.source,
                EventNavigationSource::Activity | EventNavigationSource::Search
            ),
            generation: Some(TimelineGeneration(prepared.generation)),
        });
        let (effects, deferred) = self.reduce_app_action_state(AppAction::OpenFocusedContext {
            room_id: prepared.room_id,
            event_id: prepared.event_id,
        });
        if !effects_open_focused_timeline(&effects) {
            self.pending_focused_navigation.take();
            self.settle_event_navigation_failure(
                prepared.request_id,
                prepared.generation,
                koushi_state::EventNavigationFailureKind::RoomUnavailable,
            )
            .await;
            return;
        }
        self.publish_state_delta_from_published();
        self.apply_deferred_reducer_side_effects(deferred).await;
        if let Some(old_key) = old_key {
            self.send_timeline_command_or_fail(
                prepared.request_id,
                koushi_protocol::command::TimelineCommand::Unsubscribe {
                    request_id: prepared.request_id,
                    key: old_key,
                },
            )
            .await;
        }
        self.handle_app_effects(prepared.request_id, effects).await;
    }

    /// #1854: a located thread reply target opens the thread pane on that
    /// reply. The lookup that already read the event reports its thread root, so
    /// this costs no extra round trip; without a root the navigation keeps the
    /// main-pane focused contract. A rejected thread open is a failure, never a
    /// silent landing at the live edge.
    async fn handle_event_navigation_thread_target(
        &mut self,
        request_id: RequestId,
        generation: u64,
        room_id: String,
        event_id: String,
        root_event_id: String,
    ) {
        let replaced_thread_key =
            self.unsubscribe_replaced_thread_timeline(&room_id, &root_event_id);
        let (mut effects, deferred) = self.reduce_app_action_state(AppAction::OpenThread {
            room_id,
            root_event_id,
            intent: koushi_state::ThreadOpenIntent::PinnedReply { event_id },
        });
        if !super::effects_open_thread_timeline(&effects) {
            self.settle_event_navigation_failure(
                request_id,
                generation,
                koushi_state::EventNavigationFailureKind::RoomUnavailable,
            )
            .await;
            return;
        }
        self.pending_event_navigation.take();
        stop_event_navigation_task(&mut self.event_navigation_deadline_task).await;
        // The thread pane carries the target now, so the main pane keeps the
        // room timeline and the navigation has nothing left to anchor.
        effects.extend(reduce(&mut self.state, AppAction::EventNavigationCleared));
        let published_generation = self
            .publish_state_delta_from_published()
            .unwrap_or(self.state_generation);
        self.emit(CoreEvent::IntentLifecycle {
            request_id,
            outcome: IntentOutcome::Committed,
            published_generation,
        });
        self.apply_deferred_reducer_side_effects(deferred).await;
        if let Some(key) = replaced_thread_key {
            self.send_timeline_command_or_fail(
                request_id,
                koushi_protocol::command::TimelineCommand::Unsubscribe { request_id, key },
            )
            .await;
        }
        self.handle_app_effects(request_id, effects).await;
    }

    pub(super) async fn handle_focused_projection_commit(
        &mut self,
        commit: crate::timeline::FocusedProjectionCommitted,
    ) {
        let Some(navigation) = self
            .pending_focused_navigation
            .as_ref()
            .filter(|pending| {
                pending.projection_request_id == commit.projection_request_id
                    && pending.key == commit.key
            })
            .cloned()
        else {
            return;
        };
        let event_navigation_generation = navigation.generation.map(|generation| generation.0);
        if let Some(generation) = event_navigation_generation
            && !self
                .pending_event_navigation
                .as_ref()
                .is_some_and(|pending| {
                    pending.generation == generation
                        && pending.request_id == commit.projection_request_id
                })
        {
            return;
        }
        if !admit_focused_projection_generation(
            &mut self.latest_focused_projection_generation,
            &commit,
        ) {
            return;
        }

        // #2039: a cold target's thread root is only known once `/context`
        // answered. A thread reply belongs to the thread pane, not to a
        // thread-filtered main-pane window, so hand it over and retire the
        // focused timeline the build just installed.
        if let (Some(generation), Some(root_event_id)) = (
            event_navigation_generation,
            commit.thread_root_event_id.clone(),
        ) {
            self.pending_focused_navigation.take();
            if self.current_focused_context_timeline_key().as_ref() == Some(&navigation.key) {
                let effects = reduce(&mut self.state, AppAction::CloseFocusedContext);
                self.handle_ui_event_effects(&effects).await;
                self.publish_state_delta_from_published();
            }
            self.release_focused_foreground(&navigation.key);
            self.send_timeline_command_or_fail(
                commit.projection_request_id,
                koushi_protocol::command::TimelineCommand::Unsubscribe {
                    request_id: commit.projection_request_id,
                    key: navigation.key.clone(),
                },
            )
            .await;
            Box::pin(self.handle_event_navigation_thread_target(
                commit.projection_request_id,
                generation,
                navigation.room_id.clone(),
                navigation.event_id.clone(),
                root_event_id,
            ))
            .await;
            return;
        }

        let pending_event_navigation = if event_navigation_generation.is_some() {
            stop_event_navigation_task(&mut self.event_navigation_deadline_task).await;
            Some(
                self.pending_event_navigation
                    .take()
                    .expect("matching pending event navigation must exist"),
            )
        } else {
            None
        };
        let Some(action) = focused_navigation_action_after_projection_commit(
            &mut self.pending_focused_navigation,
            &commit,
        ) else {
            return;
        };
        let target_found = commit.target_present;
        record(
            DiagnosticEvent::new(
                DiagnosticLevel::Debug,
                "core.activity_navigation",
                if target_found {
                    "anchor_committed"
                } else {
                    "live_fallback"
                },
            )
            .field(DiagnosticField::count("item_count", commit.item_count))
            .field(DiagnosticField::count(
                "actor_generation",
                commit.actor_generation,
            ))
            .field(DiagnosticField::count(
                "timeline_generation",
                commit.timeline_generation.0,
            )),
        );

        let event_navigation_action = pending_event_navigation.map(|pending| {
            let generation = pending.generation;
            if target_found {
                AppAction::EventNavigationAnchored { generation }
            } else if navigation.allow_live_fallback
                && matches!(
                    self.state.navigation.event_navigation,
                    koushi_state::EventNavigationState::Opening {
                        generation: current,
                        source: koushi_state::EventNavigationSource::Activity
                            | koushi_state::EventNavigationSource::Search,
                    } if current == generation
                )
            {
                AppAction::EventNavigationLiveFallback { generation }
            } else {
                AppAction::EventNavigationFailed {
                    generation,
                    kind: koushi_state::EventNavigationFailureKind::TargetMissing,
                }
            }
        });
        let focused_key = (!target_found)
            .then(|| self.current_focused_context_timeline_key())
            .flatten();
        let (mut effects, deferred_reducer_side_effects) = self.reduce_app_action_state(action);
        if let Some(event_navigation_action) = event_navigation_action {
            effects.extend(reduce(&mut self.state, event_navigation_action));
        }
        let published_generation = self
            .publish_state_delta_from_published()
            .unwrap_or(self.state_generation);
        let lifecycle_outcome =
            focused_navigation_outcome_after_reduce(&self.state, &navigation, target_found);
        self.emit(CoreEvent::IntentLifecycle {
            request_id: commit.projection_request_id,
            outcome: lifecycle_outcome,
            published_generation,
        });
        self.apply_deferred_reducer_side_effects(deferred_reducer_side_effects)
            .await;
        if let Some(key) = focused_key {
            self.send_timeline_command_or_fail(
                commit.projection_request_id,
                koushi_protocol::command::TimelineCommand::Unsubscribe {
                    request_id: commit.projection_request_id,
                    key,
                },
            )
            .await;
        }
        self.handle_app_effects(commit.projection_request_id, effects)
            .await;
    }

    pub(super) async fn load_navigation_for_current_session(&mut self) -> bool {
        let Some(key_id) = navigation_session_key(&self.state) else {
            self.navigation_loaded_for = None;
            self.navigation_persistence_status = NavigationPersistenceStatus::Unloaded;
            return false;
        };
        if self.navigation_loaded_for.as_ref() == Some(&key_id) {
            return false;
        }

        let store = self.composer_draft_store_actor.clone();
        let load_key_id = key_id.clone();
        let load_result =
            executor::spawn_blocking(move || store.load_navigation(&load_key_id)).await;
        let navigation = match load_result {
            Ok(Ok(navigation)) => {
                self.navigation_persistence_status =
                    NavigationPersistenceStatus::Loaded(key_id.clone());
                record(
                    DiagnosticEvent::new(DiagnosticLevel::Info, "core.navigation_store", "loaded")
                        .field(DiagnosticField::token("result", "success")),
                );
                navigation
            }
            Ok(Err(_)) | Err(_) => {
                self.navigation_persistence_status =
                    NavigationPersistenceStatus::LoadFailed(key_id.clone());
                record(
                    DiagnosticEvent::new(
                        DiagnosticLevel::Error,
                        "core.navigation_store",
                        "load_failed",
                    )
                    .field(DiagnosticField::token("result", "failure")),
                );
                NavigationState::default()
            }
        };
        let previous_room_id = self.state.navigation.active_room_id.clone();
        let previous_space_id = self.state.navigation.active_space_id.clone();
        let effects = reduce(&mut self.state, AppAction::NavigationLoaded { navigation });
        self.navigation_loaded_for = Some(key_id);
        // #1738: a restored session commits no selection, so the launch path
        // admits the enrichment demand here; nothing else schedules the
        // restored room's pinned refresh.
        if self.state.navigation.active_room_id != previous_room_id
            || self.state.navigation.active_space_id != previous_space_id
        {
            self.admit_navigation_enrichment(None);
        }
        self.handle_ui_event_effects(&effects).await;
        true
    }

    /// Queue a navigation write behind the debounce window. Any pending write for
    /// the same account is superseded, because `navigation` always carries the
    /// whole current `NavigationState`.
    pub(super) async fn schedule_navigation_persist(
        &mut self,
        key_id: koushi_protocol::SessionKeyId,
        navigation: NavigationState,
    ) {
        if self
            .pending_navigation_persist
            .as_ref()
            .is_some_and(|pending| pending.key_id != key_id)
        {
            self.flush_pending_navigation().await;
        }
        self.pending_navigation_persist = Some(PendingNavigationPersist {
            key_id,
            navigation,
            deadline: std::time::Instant::now() + NAVIGATION_PERSIST_DEBOUNCE,
        });
    }

    pub(super) fn navigation_persist_delay(&self) -> Option<std::time::Duration> {
        self.pending_navigation_persist.as_ref().map(|pending| {
            pending
                .deadline
                .saturating_duration_since(std::time::Instant::now())
        })
    }

    /// Write any queued navigation state now. Called from the debounce timer,
    /// before an account switch reloads navigation, and at shutdown.
    pub(super) async fn flush_pending_navigation(&mut self) -> bool {
        let Some(pending) = self.pending_navigation_persist.take() else {
            return true;
        };
        self.persist_navigation_now(pending.key_id, pending.navigation, "debounced")
            .await
    }

    pub(super) async fn persist_navigation(
        &mut self,
        key_id: koushi_protocol::SessionKeyId,
        navigation: NavigationState,
    ) -> bool {
        // An immediate write carries the whole current state, so it supersedes
        // anything still queued behind the debounce.
        self.pending_navigation_persist = None;
        self.persist_navigation_now(key_id, navigation, "immediate")
            .await
    }

    async fn persist_navigation_now(
        &mut self,
        key_id: koushi_protocol::SessionKeyId,
        navigation: NavigationState,
        trigger: &'static str,
    ) -> bool {
        let status_key_id = key_id.clone();
        let store = self.composer_draft_store_actor.clone();
        let result =
            executor::spawn_blocking(move || store.save_navigation(&key_id, &navigation)).await;
        match result {
            Ok(Ok(())) => {
                self.navigation_persistence_status =
                    NavigationPersistenceStatus::Loaded(status_key_id);
                record(
                    DiagnosticEvent::new(
                        DiagnosticLevel::Info,
                        "core.navigation_store",
                        "persisted",
                    )
                    .field(DiagnosticField::token("trigger", trigger))
                    .field(DiagnosticField::token("result", "success")),
                );
                true
            }
            Ok(Err(_)) | Err(_) => {
                self.navigation_persistence_status =
                    NavigationPersistenceStatus::LoadFailed(status_key_id);
                record(
                    DiagnosticEvent::new(
                        DiagnosticLevel::Error,
                        "core.navigation_store",
                        "persist_failed",
                    )
                    .field(DiagnosticField::token("trigger", trigger))
                    .field(DiagnosticField::token("result", "failure")),
                );
                false
            }
        }
    }

    pub(super) async fn handle_navigation_preference_command(
        &mut self,
        request_id: RequestId,
        update: NavigationPreferenceUpdate,
    ) {
        self.load_navigation_for_current_session().await;
        let Some(key_id) = navigation_session_key(&self.state) else {
            self.emit(CoreEvent::OperationFailed {
                request_id,
                failure: CoreFailure::SessionRequired,
            });
            return;
        };
        if navigation_preference_exceeds_capacity(&self.state.navigation, &update) {
            self.emit(CoreEvent::OperationFailed {
                request_id,
                failure: CoreFailure::PreferenceRejected,
            });
            return;
        }
        let Ok(update) = normalize_navigation_preference_update(update) else {
            self.emit(CoreEvent::OperationFailed {
                request_id,
                failure: CoreFailure::PreferenceRejected,
            });
            return;
        };

        if matches!(update, NavigationPreferenceUpdate::ImportLegacy { .. }) {
            if self.navigation_persistence_status
                != NavigationPersistenceStatus::Loaded(key_id.clone())
            {
                self.emit(CoreEvent::OperationFailed {
                    request_id,
                    failure: CoreFailure::StoreUnavailable,
                });
                return;
            }
            if self.state.navigation.legacy_frontend_preferences_imported {
                return;
            }
            let mut navigation = self.state.navigation.clone();
            navigation.apply_preference_update(update);
            if !self.persist_navigation(key_id, navigation.clone()).await {
                self.emit(CoreEvent::OperationFailed {
                    request_id,
                    failure: CoreFailure::StoreUnavailable,
                });
                return;
            }
            let effects = self
                .reduce_app_action(AppAction::NavigationLoaded { navigation })
                .await;
            self.handle_app_effects(request_id, effects).await;
            return;
        }

        let effects = self
            .reduce_app_action(AppAction::NavigationPreferenceUpdated { update })
            .await;
        self.handle_app_effects(request_id, effects).await;
    }

    pub(super) fn current_focused_context_timeline_key(&self) -> Option<TimelineKey> {
        let account_key = self.current_account_key()?;
        match &self.state.focused_context {
            koushi_state::FocusedContextState::Opening { room_id, event_id }
            | koushi_state::FocusedContextState::Open {
                room_id, event_id, ..
            } => Some(TimelineKey {
                account_key,
                kind: TimelineKind::Focused {
                    room_id: room_id.clone(),
                    event_id: event_id.clone(),
                },
            }),
            koushi_state::FocusedContextState::Closed => None,
        }
    }

    /// #1037/#1046: release a `TimelineKind::Focused` actor (and its room
    /// lease) whose focused context the reducer closed or replaced. A pending
    /// main-pane navigation for the same key can no longer commit, so it is
    /// dropped too; one without an event-navigation owner (date jump,
    /// `OpenAnchoredTimeline`) settles `Superseded` here, while an owned one
    /// is settled by its event-navigation owner. Unsubscribe is idempotent in
    /// the timeline manager.
    ///
    /// #1060: the release is admitted through the retained desired-foreground
    /// ingress, so a room/Space/Home switch never waits for AccountActor
    /// admission after its commit.
    pub(super) fn release_focused_timeline(&mut self, key: TimelineKey) {
        self.drop_pending_focused_navigation_for(&key);
        self.release_focused_foreground(&key);
    }

    fn drop_pending_focused_navigation_for(&mut self, key: &TimelineKey) {
        if let Some(pending) = self
            .pending_focused_navigation
            .take_if(|pending| pending.key == *key)
            && pending.generation.is_none()
        {
            self.emit(CoreEvent::IntentLifecycle {
                request_id: pending.projection_request_id,
                outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::Superseded),
                published_generation: self.state_generation,
            });
        }
    }

    /// #1634: the hold names the room of the event navigation Core still
    /// owns (from `NavigateToEvent` until it settles or is superseded). It
    /// is re-published at the top of every AppActor turn and just before a
    /// room projection is admitted, so the manager sees the hold no later
    /// than the selection it governs.
    pub(super) fn sync_gap_repair_hold(&self) {
        self.account_actor.set_gap_repair_hold(
            self.pending_event_navigation
                .as_ref()
                .map(|pending| pending.room_id.clone()),
        );
    }

    /// #1060: the one main-pane focused timeline AppActor still wants: an
    /// in-flight focused navigation, else the reducer's open focused context.
    pub(super) fn desired_focused_foreground(&self) -> Option<TimelineKey> {
        self.pending_focused_navigation
            .as_ref()
            .map(|pending| pending.key.clone())
            .or_else(|| self.current_focused_context_timeline_key())
    }

    /// #1465: the navigation request that owns the projection of `focused`:
    /// the in-flight focused navigation for that key, if any. A renderer
    /// recovery/replay subscribe for the same key is never the owner.
    fn focused_foreground_owner(&self, focused: Option<&TimelineKey>) -> Option<RequestId> {
        self.pending_focused_navigation
            .as_ref()
            .filter(|pending| Some(&pending.key) == focused)
            .map(|pending| pending.projection_request_id)
    }

    /// Publish the current desired focused foreground and its navigation
    /// owner. Called before a new focused `Subscribe` enters the mailbox, so
    /// the retained value can never retire that newer owner, and the manager
    /// recognises that `Subscribe` as the projection owner (#1465).
    pub(super) fn admit_focused_foreground(&self) {
        let desired = self.desired_focused_foreground();
        let owner = self.focused_foreground_owner(desired.as_ref());
        self.account_actor.admit_focused_foreground(desired, owner);
    }

    /// Retire `released` (and any other undesired focused timeline) through
    /// the retained ingress. It mirrors the former key-scoped `Unsubscribe`:
    /// the released key is excluded even while the reducer still shows it.
    pub(super) fn release_focused_foreground(&self, released: &TimelineKey) {
        let desired = self
            .desired_focused_foreground()
            .filter(|desired| desired != released);
        let owner = self.focused_foreground_owner(desired.as_ref());
        self.account_actor.admit_focused_foreground(desired, owner);
    }

    /// #1037: an accepted main-composer send for `room_id` returns the main
    /// pane to live. Cancel every main-pane navigation Core still owns for it
    /// that the reducer cannot observe, so a late completion cannot re-anchor
    /// the pane over the pending echo:
    /// - a focused navigation awaiting its projection ACK (date jump with a
    ///   cached target, `OpenAnchoredTimeline`, or a located event
    ///   navigation): close its focused context and release the timeline;
    /// - an event navigation owner for this room (still selecting/locating);
    /// - a date jump still awaiting the server: fence its late
    ///   `OpenFocusedContext` + `EnterAnchoredTimeline` reply.
    pub(super) async fn cancel_pending_main_timeline_navigation(&mut self, room_id: &str) {
        if let Some(pending) = self
            .pending_focused_navigation
            .take_if(|pending| pending.room_id == room_id)
        {
            if self.current_focused_context_timeline_key().as_ref() == Some(&pending.key) {
                let (effects, deferred) =
                    self.reduce_app_action_state(AppAction::CloseFocusedContext);
                self.publish_state_delta_from_published();
                // The focused-context transition releases `pending.key`.
                self.apply_deferred_reducer_side_effects(deferred).await;
                self.handle_ui_event_effects(&effects).await;
            } else {
                self.release_focused_timeline(pending.key.clone());
            }
            if pending.generation.is_none() {
                self.emit(CoreEvent::IntentLifecycle {
                    request_id: pending.projection_request_id,
                    outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::Superseded),
                    published_generation: self.state_generation,
                });
            }
        }
        if self
            .pending_event_navigation
            .as_ref()
            .is_some_and(|pending| pending.room_id == room_id)
        {
            self.cancel_event_navigation_owner().await;
        }
        if let Some(request_id) = self.pending_date_navigation_request_id.take() {
            self.cancelled_date_navigation_request_id = Some(request_id);
            self.emit(CoreEvent::IntentLifecycle {
                request_id,
                outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::Superseded),
                published_generation: self.state_generation,
            });
        }
    }

    pub(super) fn unsubscribe_replaced_focused_context_timeline(
        &self,
        room_id: &str,
        event_id: &str,
    ) -> Option<TimelineKey> {
        let replacement_key = TimelineKey {
            account_key: self.current_account_key()?,
            kind: TimelineKind::Focused {
                room_id: room_id.to_owned(),
                event_id: event_id.to_owned(),
            },
        };
        unsubscribe_replaced_focused_context_timeline_key(
            self.current_focused_context_timeline_key(),
            replacement_key,
        )
    }
}

fn unsubscribe_replaced_focused_context_timeline_key(
    current_key: Option<TimelineKey>,
    replacement_key: TimelineKey,
) -> Option<TimelineKey> {
    unsubscribe_replaced_timeline_key(current_key, replacement_key)
}

pub(super) fn unsubscribe_replaced_timeline_key(
    current_key: Option<TimelineKey>,
    replacement_key: TimelineKey,
) -> Option<TimelineKey> {
    current_key.filter(|current_key| current_key != &replacement_key)
}

fn remove_pending_select_request(
    pending_select: &mut std::collections::HashMap<String, std::collections::VecDeque<RequestId>>,
    room_id: &str,
    request_id: RequestId,
) {
    if let Some(queue) = pending_select.get_mut(room_id) {
        if let Some(position) = queue.iter().position(|candidate| *candidate == request_id) {
            queue.remove(position);
        }
        if queue.is_empty() {
            pending_select.remove(room_id);
        }
    }
}

pub(super) fn cancel_replaced_room_timeline_pagination_key(
    current_key: Option<TimelineKey>,
    replacement_room_id: Option<&str>,
) -> Option<TimelineKey> {
    current_key.filter(|current_key| match &current_key.kind {
        TimelineKind::Room { room_id } => {
            replacement_room_id.is_none_or(|replacement| room_id != replacement)
        }
        TimelineKind::Thread { .. } | TimelineKind::Focused { .. } => false,
    })
}

pub(super) fn cancel_replaced_room_timeline_link_previews_key(
    current_key: Option<TimelineKey>,
    replacement_room_id: Option<&str>,
) -> Option<TimelineKey> {
    current_key.filter(|current_key| match &current_key.kind {
        TimelineKind::Room { room_id } => {
            replacement_room_id.is_none_or(|replacement| room_id != replacement)
        }
        TimelineKind::Thread { .. } | TimelineKind::Focused { .. } => false,
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum NavigationReplacementRoomForCleanup {
    Room(String),
    Cleared,
}

impl NavigationReplacementRoomForCleanup {
    pub(super) fn room_id(&self) -> Option<&str> {
        match self {
            Self::Room(room_id) => Some(room_id),
            Self::Cleared => None,
        }
    }
}

/// The selection metadata the post-reduce navigation cleanup needs, extracted
/// before the action is consumed so a large Activity payload is not cloned.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum NavigationCleanupAction {
    SelectRoom(String),
    SelectSpace,
    Other,
}

impl NavigationCleanupAction {
    pub(super) fn from_action(action: &AppAction) -> Self {
        match action {
            AppAction::SelectRoom { room_id } => Self::SelectRoom(room_id.clone()),
            AppAction::SelectSpace { .. } | AppAction::SelectSpaceWithoutRoom { .. } => {
                Self::SelectSpace
            }
            _ => Self::Other,
        }
    }

    pub(super) fn is_select_space(&self) -> bool {
        matches!(self, Self::SelectSpace)
    }

    pub(super) fn replacement_room_for_cleanup(
        &self,
        active_room_before_reduce: Option<&str>,
        active_room_after_reduce: Option<&str>,
    ) -> Option<NavigationReplacementRoomForCleanup> {
        match self {
            Self::SelectRoom(room_id) => {
                Some(NavigationReplacementRoomForCleanup::Room(room_id.clone()))
            }
            Self::SelectSpace if active_room_before_reduce != active_room_after_reduce => {
                Some(match active_room_after_reduce {
                    Some(room_id) => NavigationReplacementRoomForCleanup::Room(room_id.to_owned()),
                    None => NavigationReplacementRoomForCleanup::Cleared,
                })
            }
            Self::SelectSpace | Self::Other => None,
        }
    }
}

pub(super) fn navigation_replacement_room_for_cleanup(
    action: &AppAction,
    active_room_before_reduce: Option<&str>,
    active_room_after_reduce: Option<&str>,
) -> Option<NavigationReplacementRoomForCleanup> {
    NavigationCleanupAction::from_action(action).replacement_room_for_cleanup(
        active_room_before_reduce,
        active_room_after_reduce,
    )
}

const MAX_MATRIX_ID_SCALARS: usize = 255;
const MAX_LOCAL_SPACE_NAME_SCALARS: usize = 128;
const MAX_LOCAL_SPACE_ICON_SCALARS: usize = 12;

fn navigation_preference_exceeds_capacity(
    navigation: &NavigationState,
    update: &NavigationPreferenceUpdate,
) -> bool {
    matches!(
        update,
        NavigationPreferenceUpdate::SetSpacePresentation {
            space_id,
            presentation: Some(_),
        } if !navigation.space_local_presentations.0.contains_key(space_id)
            && navigation.space_local_presentations.0.len() >= MAX_SPACE_LOCAL_PRESENTATIONS
    )
}

fn normalize_navigation_preference_update(
    update: NavigationPreferenceUpdate,
) -> Result<NavigationPreferenceUpdate, ()> {
    match update {
        NavigationPreferenceUpdate::SetHomeSelection { selection } => {
            validate_home_selection(&selection)?;
            Ok(NavigationPreferenceUpdate::SetHomeSelection { selection })
        }
        NavigationPreferenceUpdate::SetSpacePresentation {
            space_id,
            presentation,
        } => {
            validate_matrix_id(&space_id)?;
            Ok(NavigationPreferenceUpdate::SetSpacePresentation {
                space_id,
                presentation: presentation.and_then(normalize_space_presentation),
            })
        }
        NavigationPreferenceUpdate::ImportLegacy {
            home_selection,
            space_local_presentations,
        } => {
            if space_local_presentations.0.len() > MAX_SPACE_LOCAL_PRESENTATIONS {
                return Err(());
            }
            if let Some(selection) = home_selection.as_ref() {
                validate_home_selection(selection)?;
            }
            let mut normalized = std::collections::BTreeMap::new();
            for (space_id, presentation) in space_local_presentations.0 {
                validate_matrix_id(&space_id)?;
                if let Some(presentation) = normalize_space_presentation(presentation) {
                    normalized.insert(space_id, presentation);
                }
            }
            Ok(NavigationPreferenceUpdate::ImportLegacy {
                home_selection,
                space_local_presentations: SpaceLocalPresentations(normalized),
            })
        }
    }
}

fn validate_home_selection(selection: &HomeSelection) -> Result<(), ()> {
    if let HomeSelection::DirectMessage { room_id } = selection {
        validate_matrix_id(room_id)?;
    }
    Ok(())
}

fn validate_matrix_id(value: &str) -> Result<(), ()> {
    (value.starts_with('!')
        && value.chars().count() <= MAX_MATRIX_ID_SCALARS
        && !value.chars().any(char::is_control))
    .then_some(())
    .ok_or(())
}

fn normalize_space_presentation(
    presentation: SpaceLocalPresentation,
) -> Option<SpaceLocalPresentation> {
    let name = normalize_bounded_text(presentation.name, MAX_LOCAL_SPACE_NAME_SCALARS);
    let icon = normalize_bounded_text(presentation.icon, MAX_LOCAL_SPACE_ICON_SCALARS);
    (name.is_some() || icon.is_some()).then_some(SpaceLocalPresentation { name, icon })
}

fn normalize_bounded_text(value: Option<String>, max_scalars: usize) -> Option<String> {
    let value = value?.trim().to_owned();
    (!value.is_empty()
        && value.chars().count() <= max_scalars
        && !value.chars().any(char::is_control))
    .then_some(value)
}

pub(super) fn navigation_session_key(state: &AppState) -> Option<koushi_protocol::SessionKeyId> {
    composer_draft_session_key(state)
}

pub(super) fn command_supersedes_event_navigation(command: &CoreCommand) -> bool {
    matches!(
        command,
        CoreCommand::Room(RoomCommand::SelectRoom { .. })
            | CoreCommand::App(
                AppCommand::OpenThread { .. }
                    | AppCommand::OpenAnchoredTimeline { .. }
                    | AppCommand::OpenTimelineAtTimestamp { .. }
                    | AppCommand::CloseFocusedContext { .. }
            )
    )
}

pub(super) fn effects_open_focused_timeline(effects: &[AppEffect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, AppEffect::OpenFocusedTimeline { .. }))
}

#[cfg(test)]
mod tests;
