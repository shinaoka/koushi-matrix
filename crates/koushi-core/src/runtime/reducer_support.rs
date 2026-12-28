use std::collections::BTreeMap;

use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel, record};
use koushi_protocol::event::{CoreEvent, IntentNoOpReason, IntentOutcome};
use koushi_state::{
    ActivityState, AppAction, AppEffect, AppState, ComposerDraftStore, NavigationState,
    RoomActivityState, SearchState, reduce,
};

use super::composer::{
    ComposerDraftTransitionPolicy, active_composer_targets, composer_draft_session_key,
    composer_draft_transition_policy,
};
use super::navigation::{
    NavigationPersistenceStatus, event_navigation_owner_cleanup_required,
    is_internal_event_navigation_select, navigation_session_key,
};
use super::profile_display_diagnostics::{
    live_receipt_profile_diagnostic_event, profile_resolution_diagnostic_event,
    record_native_attention_recomputed,
};
use super::room_preferences_session_key;
use super::scheduled_send::{DeferredScheduledSendPersist, scheduled_send_session_key};

use crate::unread_trace;

fn live_receipt_source_changes(action: &AppAction) -> Option<(String, Vec<String>)> {
    match action {
        AppAction::LiveRoomReceiptSummariesUpdated {
            room_id,
            scope: _,
            scoped_event_ids,
            receipts_by_event,
        } => {
            let mut event_ids = scoped_event_ids.clone();
            event_ids.extend(
                receipts_by_event
                    .iter()
                    .map(|summary| summary.event_id.clone()),
            );
            event_ids.sort_unstable();
            event_ids.dedup();
            Some((room_id.clone(), event_ids))
        }
        AppAction::LiveRoomReceiptsWindowReconciled {
            room_id,
            scope: _,
            scoped_event_ids,
            receipts_by_event,
        } => {
            let mut event_ids = scoped_event_ids.clone();
            event_ids.extend(
                receipts_by_event
                    .iter()
                    .map(|summary| summary.event_id.clone()),
            );
            event_ids.sort_unstable();
            event_ids.dedup();
            Some((room_id.clone(), event_ids))
        }
        _ => None,
    }
}

fn live_room_profile_changes(
    state: &AppState,
    action: &AppAction,
) -> Option<(String, BTreeMap<String, Option<koushi_state::UserProfile>>)> {
    let AppAction::LiveRoomProfilesObserved { room_id, profiles } = action else {
        return None;
    };
    let existing = state.profile.room_users.get(room_id);
    let mut before = BTreeMap::new();
    for profile in profiles {
        before.entry(profile.user_id.clone()).or_insert_with(|| {
            existing
                .and_then(|profiles| profiles.get(&profile.user_id))
                .cloned()
        });
    }
    Some((room_id.clone(), before))
}

/// What the search state says about a dispatched request.
enum SearchRequestStatus {
    /// The request is the state's own and has not produced a result yet.
    Awaiting,
    /// The request produced the terminal result the state now holds.
    Settled,
    /// Another search state replaced the request.
    Superseded,
}

fn search_request_status(
    search: &SearchState,
    request_id: &koushi_protocol::ids::RequestId,
    state_connection_id: Option<u64>,
) -> SearchRequestStatus {
    // A sequence is connection-local and every connection starts at one, so the
    // connection that submitted the request is part of its identity.
    let owns = |state_request_id: &u64| {
        *state_request_id == request_id.sequence
            && state_connection_id == Some(request_id.connection_id.0)
    };
    match search {
        SearchState::TooShort {
            request_id: state_request_id,
            ..
        }
        | SearchState::Searching {
            request_id: state_request_id,
            ..
        } => {
            if owns(state_request_id) {
                SearchRequestStatus::Awaiting
            } else {
                SearchRequestStatus::Superseded
            }
        }
        SearchState::Results {
            request_id: state_request_id,
            ..
        }
        | SearchState::Failed {
            request_id: state_request_id,
            ..
        } => {
            if owns(state_request_id) {
                SearchRequestStatus::Settled
            } else {
                SearchRequestStatus::Superseded
            }
        }
        SearchState::Closed | SearchState::Editing { .. } => SearchRequestStatus::Superseded,
    }
}

fn reduce_with_unread_diagnostics(
    state: &mut AppState,
    unread_trace_ledger: &mut unread_trace::UnreadTraceLedger,
    action: AppAction,
) -> Vec<AppEffect> {
    let room_list_trace = match &action {
        AppAction::RoomListUpdated { rooms, .. }
        | AppAction::RoomListSnapshotProvisional { rooms, .. }
        | AppAction::RoomListSnapshotAuthoritative { rooms, .. } => Some(
            unread_trace::capture_room_list_applied(rooms, &state.room_notification_settings),
        ),
        _ => None,
    };
    if let Some(event) = live_receipt_profile_diagnostic_event(state, &action) {
        record(event);
    }
    if let Some(event) = profile_resolution_diagnostic_event(state, &action) {
        record(event);
    }
    let effects = reduce(state, action);
    if let Some(input) = room_list_trace {
        unread_trace::trace_room_list_applied(unread_trace_ledger, &input, &state.rooms);
    }
    for effect in &effects {
        record_native_attention_recomputed(effect);
    }
    effects
}

#[derive(Default)]
pub(super) struct DeferredReducerSideEffects {
    cancel_activity_resolution: bool,
    cancel_event_navigation_owner: bool,
    navigation: Option<(koushi_protocol::SessionKeyId, NavigationState, bool)>,
    /// #1364: the persisted per-room activity cache, written when a reduce
    /// advanced it.
    room_activity: Option<(koushi_protocol::SessionKeyId, RoomActivityState)>,
    composer_drafts: Option<(koushi_protocol::SessionKeyId, ComposerDraftStore)>,
    composer_drafts_discarded: bool,
    scheduled_sends: Option<DeferredScheduledSendPersist>,
    /// #1037/#1046: the reducer closed or replaced the focused context (an
    /// accepted send leaving anchored history, a room switch, ...). Core owns
    /// that `TimelineKind::Focused` actor and its room lease, so it releases
    /// them for every reducer transition, not only the explicit close command.
    release_focused_timeline: Option<koushi_protocol::ids::TimelineKey>,
    /// A search request this transition left behind (a new query, an edited
    /// query, too-short, close, room selection).
    superseded_search_request: Option<koushi_protocol::ids::RequestId>,
}

impl DeferredReducerSideEffects {
    pub(super) fn is_empty(&self) -> bool {
        !self.cancel_activity_resolution
            && !self.cancel_event_navigation_owner
            && self.navigation.is_none()
            && self.room_activity.is_none()
            && self.composer_drafts.is_none()
            && !self.composer_drafts_discarded
            && self.scheduled_sends.is_none()
            && self.release_focused_timeline.is_none()
            && self.superseded_search_request.is_none()
    }

    pub(super) fn discards_composer_drafts(&self) -> bool {
        self.composer_drafts_discarded
    }

    pub(super) fn cancel_composer_draft_persist(&mut self) {
        self.composer_drafts = None;
    }

    pub(super) fn has_navigation_persist(&self) -> bool {
        self.navigation.is_some()
    }

    pub(super) fn has_composer_draft_persist(&self) -> bool {
        self.composer_drafts.is_some()
    }

    pub(super) fn has_scheduled_send_persist(&self) -> bool {
        self.scheduled_sends.is_some()
    }
}

impl super::AppActor {
    // Keep this future off the command dispatcher's debug stack: each match
    // arm otherwise embeds another large reducer future temporary.
    pub(super) fn reduce_app_action(
        &mut self,
        action: AppAction,
    ) -> impl std::future::Future<Output = Vec<AppEffect>> + '_ {
        Box::pin(async move {
            let (effects, deferred) = self.reduce_app_action_state(action);
            self.apply_deferred_reducer_side_effects(deferred).await;
            effects
        })
    }

    pub(super) fn reduce_app_action_state(
        &mut self,
        action: AppAction,
    ) -> (Vec<AppEffect>, DeferredReducerSideEffects) {
        let explicit_navigation_preference_mutation =
            matches!(&action, AppAction::NavigationPreferenceUpdated { .. });
        let composer_draft_transition = composer_draft_transition_policy(&action);
        let destructive_state_before = (composer_draft_transition
            == ComposerDraftTransitionPolicy::Discard)
            .then(|| self.state.clone());
        let activity_was_open = matches!(self.state.activity, ActivityState::Open { .. });
        let previous_session = composer_draft_session_key(&self.state);
        let previous_draft_revision = self.state.composer_drafts.revision();
        let previous_drafts = (composer_draft_transition
            == ComposerDraftTransitionPolicy::PreservePrevious)
            .then(|| self.state.composer_drafts.clone());
        let previous_composer_targets = active_composer_targets(&self.state);
        let previous_navigation_session = navigation_session_key(&self.state);
        let previous_navigation = self.state.navigation.clone();
        // #1364: the activity cache advances from the authoritative room list
        // and from the persisted load; the runtime writes it when it changed.
        let previous_room_activity = self.state.room_activity.clone();
        let previous_event_navigation = self.state.navigation.event_navigation.clone();
        let previous_scheduled_session = scheduled_send_session_key(&self.state);
        let previous_scheduled_sends = self.state.scheduled_sends.clone();
        let internal_event_navigation_select = is_internal_event_navigation_select(
            self.pending_event_navigation.as_ref(),
            &self.pending_select,
            &action,
        );
        let room_list_filter_selected = matches!(&action, AppAction::RoomListFilterSelected { .. });
        let previous_receipt_locale = koushi_protocol::view::ReceiptTimestampLocale::from(
            koushi_state::resolve_catalog_locale(&self.state.settings.values.locale),
        );
        let receipt_source_changes = live_receipt_source_changes(&action);
        let room_profile_changes = live_room_profile_changes(&self.state, &action);
        let avatar_thumbnail_change = match &action {
            AppAction::AvatarThumbnailUpdated { mxc_uri, thumbnail } => {
                Some((mxc_uri.clone(), thumbnail.clone()))
            }
            _ => None,
        };
        let focused_timeline_before = self.current_focused_context_timeline_key();
        let navigation_request = if let AppAction::SelectRoom { room_id } = &action {
            self.pending_select
                .get(room_id)
                .and_then(|queue| queue.front())
                .copied()
        } else {
            None
        };
        let navigation_observation = crate::navigation_diagnostics::NavigationObservation::begin(
            &self.state,
            &action,
            koushi_diagnostics::NavigationOrigin::Unknown,
            navigation_request,
        );
        let previous_session_state = self.state.session.clone();
        let previous_disclosure_epoch = self.state.session_disclosure_epoch;
        let effects =
            reduce_with_unread_diagnostics(&mut self.state, &mut self.unread_trace_ledger, action);
        if self.state.session != previous_session_state {
            self.state.session_disclosure_epoch =
                crate::session_access_token::next_disclosure_epoch();
            // #2605: platform media-cache leases are bound to the session
            // epoch that acquired them. Logout, disconnect, an account switch
            // or a lock ends that session, so its leases are released here
            // rather than surviving until their 30-minute inactivity expiry.
            // F1: retiring also fences the old epoch in the lease registry,
            // because this runs before the new snapshot is published and a
            // concurrent hold may still read the old epoch from it.
            crate::timeline::retire_media_cache_session(previous_disclosure_epoch);
            self.session_revision = self
                .session_revision
                .and_then(|revision| revision.checked_add(1));
            // #1915: these ledgers outlive the session they describe, and a new
            // session's first trace of a room must not be suppressed by the
            // previous session's values for it.
            self.unread_trace_ledger = Default::default();
            self.activity_projection.forget_trace_history();
        }
        if self.state.session == previous_session_state {
            self.state.session_disclosure_epoch = previous_disclosure_epoch;
        }
        navigation_observation.finish(&self.state);
        // Account teardown (logout, switch) drops the whole timeline manager;
        // only release a focused timeline within the same account.
        let release_focused_timeline = focused_timeline_before.filter(|before| {
            self.current_account_key().as_ref() == Some(&before.account_key)
                && self.current_focused_context_timeline_key().as_ref() != Some(before)
        });
        crate::session_check_diagnostics::observe_schedule(&self.state);
        // A scoped reader can be the only consumer of this resource. Its
        // completion must not depend on a legacy/global projection changing.
        if let Some((mxc_uri, thumbnail)) = avatar_thumbnail_change.as_ref() {
            self.view_scopes.reader_avatar_thumbnail_changed(mxc_uri);
            self.activity_projection
                .note_avatar_thumbnail(mxc_uri, thumbnail);
        }
        if let Some((room_id, before)) = room_profile_changes {
            let changed_users: Vec<_> = before
                .into_iter()
                .filter_map(|(user_id, previous)| {
                    let current = self
                        .state
                        .profile
                        .room_users
                        .get(&room_id)
                        .and_then(|profiles| profiles.get(&user_id));
                    (previous.as_ref() != current).then_some(user_id)
                })
                .collect();
            if !changed_users.is_empty() {
                self.view_scopes
                    .reader_room_profiles_changed(&room_id, &changed_users);
            }
        }
        if let Some((room_id, event_ids)) = receipt_source_changes.as_ref()
            && !event_ids.is_empty()
            && let koushi_state::SessionState::Ready(info) = &self.state.session
        {
            for event_id in event_ids {
                self.view_scopes
                    .reader_receipt_source_changed(&info.user_id, room_id, event_id);
            }
        }
        for effect in &effects {
            if let AppEffect::EmitUiEvent(koushi_state::UiEvent::ProfileChanged(change)) = effect {
                self.view_scopes.reader_profiles_changed(&change.user_ids);
            }
        }
        let receipt_locale = koushi_protocol::view::ReceiptTimestampLocale::from(
            koushi_state::resolve_catalog_locale(&self.state.settings.values.locale),
        );
        if receipt_locale != previous_receipt_locale {
            self.view_scopes.reader_locale_changed();
        }
        if internal_event_navigation_select {
            // Room selection owns the room/timeline projection, but its ordinary
            // reducer transition must not close the outer event-navigation owner.
            self.state.navigation.event_navigation = previous_event_navigation.clone();
        }
        if room_list_filter_selected && let Some(pending) = self.pending_event_navigation.as_mut() {
            // A sidebar filter the user picked while an event navigation is
            // pending does not supersede the navigation and must survive a
            // subsequent cancel/restore instead of rolling back to the
            // pre-navigation snapshot.
            pending.prior_selection.active_filter = self.state.room_list.active_filter;
        }
        if composer_draft_session_key(&self.state) != previous_session {
            self.view_scopes.retire_session();
            self.composer_draft_reload_required = true;
        }
        let destructive_state_changed = destructive_state_before
            .as_ref()
            .is_some_and(|before| before != &self.state);
        if destructive_state_changed {
            self.pending_composer_draft_persist.take();
        }
        let current_composer_targets = active_composer_targets(&self.state);
        let mut drafts_changed = self.state.composer_drafts.revision() != previous_draft_revision;
        if drafts_changed || previous_composer_targets != current_composer_targets {
            self.reconcile_composer_draft_lifecycle_with_active(current_composer_targets);
            drafts_changed = self.state.composer_drafts.revision() != previous_draft_revision;
        }
        let mut deferred = DeferredReducerSideEffects {
            cancel_activity_resolution: activity_was_open
                && matches!(self.state.activity, ActivityState::Closed { .. }),
            cancel_event_navigation_owner: !internal_event_navigation_select
                && event_navigation_owner_cleanup_required(
                    &previous_event_navigation,
                    &self.state.navigation.event_navigation,
                ),
            composer_drafts_discarded: destructive_state_changed,
            release_focused_timeline,
            ..DeferredReducerSideEffects::default()
        };
        // A search request the state no longer tracks can never receive a
        // terminal outcome: `SearchActor` aborts a superseded in-flight query
        // without emitting one, and the reducer ignores a late action whose
        // request identity no longer matches. Settle it at the transition that
        // left it behind, so a caller awaiting the request stops waiting.
        if let Some(active) = self.active_search_request {
            match search_request_status(
                &self.state.search,
                &active.request_id,
                self.state.search_request_connection_id,
            ) {
                // Still in flight: this transition did not touch it.
                SearchRequestStatus::Awaiting => {}
                // The request produced its own result. Nothing to settle, and a
                // later transition must not report it as superseded; the identity
                // is kept because publication of that result still needs it.
                SearchRequestStatus::Settled => {
                    self.active_search_request = Some(super::ActiveSearchRequest {
                        settled: true,
                        ..active
                    });
                }
                SearchRequestStatus::Superseded => {
                    self.active_search_request = None;
                    if !active.settled {
                        deferred.superseded_search_request = Some(active.request_id);
                    }
                }
            }
        }
        let previous_persisted_navigation = previous_navigation.persistence_view();
        let current_persisted_navigation = self.state.navigation.persistence_view();
        if previous_persisted_navigation != current_persisted_navigation {
            let current_navigation_session = navigation_session_key(&self.state);
            let cleared_for_session_transition = previous_navigation_session.is_some()
                && current_navigation_session.is_none()
                && current_persisted_navigation == NavigationState::default();
            if !cleared_for_session_transition
                && let Some(key_id) = current_navigation_session.or(previous_navigation_session)
            {
                deferred.navigation = Some((
                    key_id,
                    current_persisted_navigation,
                    explicit_navigation_preference_mutation,
                ));
            }
        }
        if previous_room_activity != self.state.room_activity
            && let Some(key_id) = room_preferences_session_key(&self.state)
        {
            deferred.room_activity = Some((key_id, self.state.room_activity.clone()));
        }
        match composer_draft_transition {
            ComposerDraftTransitionPolicy::Discard => {}
            ComposerDraftTransitionPolicy::PreservePrevious => {
                if let Some(previous_drafts) = previous_drafts
                    && previous_drafts != self.state.composer_drafts
                    && let Some(key_id) = previous_session
                {
                    deferred.composer_drafts = Some((key_id, previous_drafts));
                }
            }
            ComposerDraftTransitionPolicy::Normal if drafts_changed => {
                let current_session = composer_draft_session_key(&self.state);
                let session_changed = current_session != previous_session;
                let target_session = if session_changed {
                    previous_session
                } else {
                    current_session
                };
                if let Some(key_id) = target_session {
                    if session_changed {
                        if let Some(previous_drafts) = previous_drafts {
                            deferred.composer_drafts = Some((key_id, previous_drafts));
                        }
                    } else {
                        deferred.composer_drafts =
                            Some((key_id, self.state.composer_drafts.clone()));
                    }
                }
            }
            ComposerDraftTransitionPolicy::Normal => {}
        }
        if previous_scheduled_sends != self.state.scheduled_sends {
            let current_scheduled_session = scheduled_send_session_key(&self.state);
            let cleared_for_session_transition = self.state.scheduled_sends.items.is_empty()
                && previous_scheduled_session.is_some()
                && current_scheduled_session.is_none();

            deferred.scheduled_sends = if cleared_for_session_transition {
                Some(DeferredScheduledSendPersist::ClearLoadedMarker)
            } else {
                current_scheduled_session
                    .or(previous_scheduled_session)
                    .map(|key_id| DeferredScheduledSendPersist::Persist {
                        key_id,
                        scheduled_sends: self.state.scheduled_sends.clone(),
                    })
            };
        }
        (effects, deferred)
    }

    pub(super) async fn apply_deferred_reducer_side_effects(
        &mut self,
        deferred: DeferredReducerSideEffects,
    ) {
        if let Some(request_id) = deferred.superseded_search_request {
            self.emit(CoreEvent::IntentLifecycle {
                request_id,
                outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::Superseded),
                published_generation: self.state_generation,
            });
        }
        // Release before the event-navigation owner cleanup so a matching
        // pending focused navigation is unsubscribed exactly once here.
        if let Some(key) = deferred.release_focused_timeline {
            self.release_focused_timeline(key);
        }
        if deferred.cancel_event_navigation_owner {
            self.cancel_event_navigation_owner().await;
        }
        if deferred.cancel_activity_resolution {
            // #1060: this runs inside the action-batch commit.
            self.dispatch_cancel_activity_resolution();
        }
        if let Some((key_id, navigation, explicit_preference_mutation)) = deferred.navigation {
            let load_failed = self.navigation_persistence_status
                == NavigationPersistenceStatus::LoadFailed(key_id.clone());
            if !load_failed || explicit_preference_mutation {
                if explicit_preference_mutation {
                    // Preference edits stay immediate.
                    self.persist_navigation(key_id, navigation).await;
                } else {
                    // Scroll anchors change ~10x/sec while the wheel moves, and
                    // each distinct anchor is a whole-state change. Coalesce
                    // them into one durable write (#971).
                    self.schedule_navigation_persist(key_id, navigation).await;
                }
            } else {
                record(
                    DiagnosticEvent::new(
                        DiagnosticLevel::Warn,
                        "core.navigation_store",
                        "persistence_skipped_after_load_failure",
                    )
                    .field(DiagnosticField::boolean(
                        "explicit_preference_mutation",
                        false,
                    )),
                );
            }
        }
        if let Some((key_id, activity)) = deferred.room_activity {
            self.persist_room_activity(key_id, activity).await;
        }
        if let Some((key_id, drafts)) = deferred.composer_drafts {
            self.schedule_composer_draft_persist(key_id, drafts).await;
        }
        match deferred.scheduled_sends {
            Some(DeferredScheduledSendPersist::ClearLoadedMarker) => {
                // `clear_session_views` intentionally clears the in-memory
                // projection on lock, logout, and account switch. That is not
                // a user cancellation, so do not overwrite the account's
                // persisted scheduled sends with an empty store.
                self.scheduled_sends_loaded_for = None;
            }
            Some(DeferredScheduledSendPersist::Persist {
                key_id,
                scheduled_sends,
            }) => {
                self.persist_scheduled_sends(key_id, scheduled_sends).await;
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod unread_dedup_tests;
