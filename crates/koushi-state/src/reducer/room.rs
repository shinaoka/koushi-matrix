use std::collections::{BTreeSet, HashMap};

use crate::{
    effect::{AppEffect, UiEvent},
    state::{
        AppError, AppState, OperationFailureKind, PinOp, PinOperationState, PinnedEvent,
        RoomAccessObservation, RoomListFailureKind, RoomListFilter, RoomListReadiness,
        RoomListSource, RoomReadActivity, RoomSummary, RoomTagInfo, RoomTagKind,
        ScheduledSendsListState, SpaceSummary, ThreadAttentionState, ThreadPaneState,
        ThreadsListState, TimelinePaneState,
    },
};

use super::{
    active_room_left_selected_space,
    avatar::{collect_known_avatar_thumbnails, preserve_avatar_thumbnail},
    first_default_room_id, has_session_projection_context, is_session_ready,
    preferred_room_id_in_active_space, recompute_room_list_projection,
    refresh_timeline_media_gallery, refresh_timeline_scheduled_sends,
    refresh_timeline_upload_staging, retain_navigation_room_memory,
    retarget_active_room_for_selected_space, room_exists,
    select_active_room_after_room_list_update, session_user_id,
};

const PIN_EVENT_FAILED_MESSAGE: &str = "Pinning the event failed";
const UNPIN_EVENT_FAILED_MESSAGE: &str = "Unpinning the event failed";

/// Project each joined room's own access condition (#1166).
///
/// The payload rides the same generation/source decision as its room-list
/// snapshot: an authoritative snapshot replaces the slice, a provisional one
/// merges it (mirroring how provisional snapshots merge rooms, and leaving the
/// slice alone when the provisional payload is empty), and a stale or rejected
/// snapshot changes nothing. Rooms removed by a local leave are pruned there.
pub(crate) fn handle_room_access_updated(
    state: &mut AppState,
    generation: u64,
    source: RoomListSource,
    authoritative: bool,
    observations: std::collections::BTreeMap<String, crate::state::RoomAccessObservation>,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    // The snapshot arm of this batch already ran, so the accepted room list is
    // in state: a room or Space filtered out there (local leave, unjoined) must
    // not keep or regain an access condition through a stale payload. Spaces
    // carry their own condition on the rail, so they are retained too.
    let retained: std::collections::BTreeSet<&str> = state
        .rooms
        .iter()
        .map(|room| room.room_id.as_str())
        .chain(state.spaces.iter().map(|space| space.space_id.as_str()))
        .collect();
    let observations = observations
        .into_iter()
        .filter(|(room_id, _)| retained.contains(room_id.as_str()))
        .collect::<std::collections::BTreeMap<_, _>>();

    let mut advanced_rooms: Vec<(String, AccessObservationAdvance)> = Vec::new();
    let mut list_changed = false;
    if authoritative {
        if !room_list_authoritative_matches_current(&state.room_list.readiness, generation, source)
        {
            return Vec::new();
        }
        // A room the accepted snapshot dropped leaves both ledgers.
        let removed: Vec<String> = state
            .room_access
            .keys()
            .chain(state.room_access_observed.keys())
            .filter(|room_id| !observations.contains_key(room_id.as_str()))
            .cloned()
            .collect();
        for room_id in &removed {
            state.room_access.remove(room_id);
            state.room_access_observed.remove(room_id);
            state.room_access_pre_send.remove(room_id);
        }
        list_changed = !removed.is_empty();
        apply_room_access_observations(
            state,
            &observations,
            &mut advanced_rooms,
            &mut list_changed,
        );
    } else {
        if !room_list_provisional_matches_current(&state.room_list.readiness, generation, source)
            || observations.is_empty()
        {
            return Vec::new();
        }
        apply_room_access_observations(
            state,
            &observations,
            &mut advanced_rooms,
            &mut list_changed,
        );
    }
    if advanced_rooms.is_empty() {
        return Vec::new();
    }
    let mut effects = Vec::new();
    if list_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::RoomListChanged));
    }
    let Some(open_room_id) = state
        .room_management
        .settings
        .as_ref()
        .map(|settings| settings.room_id.clone())
    else {
        return effects;
    };
    let Some((_, advance)) = advanced_rooms
        .iter()
        .find(|(room_id, _)| room_id == &open_room_id)
    else {
        return effects;
    };
    if let Some(observation) = state.room_access_observed.get(&open_room_id).cloned()
        && reconcile_open_settings(state, &open_room_id, &observation, *advance)
    {
        effects.push(AppEffect::EmitUiEvent(UiEvent::RoomManagementChanged));
    }
    effects
}

/// Which property of a room's observed access tuple advanced (#1177).
///
/// Access and history are written by separate state events, so one echo can
/// carry a newly accepted access rule beside an unchanged old history (or the
/// reverse). Only a property whose own observed value moved may overwrite a
/// locally accepted value for that property; a metadata/order-only access
/// advance must not release an unrelated old history value.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct AccessObservationAdvance {
    pub(crate) access: bool,
    pub(crate) history: bool,
}

/// Apply the observations that advanced since the last one (#1177), property
/// by property. An unchanged old value for a property is skipped, so it never
/// rolls back a value this client accepted locally but has not yet observed.
/// `list_changed` reports whether the access projection itself moved; a
/// history-only advance still lands in `advanced_rooms` so the open settings
/// can reconcile it.
fn apply_room_access_observations(
    state: &mut AppState,
    observations: &std::collections::BTreeMap<String, crate::state::RoomAccessObservation>,
    advanced_rooms: &mut Vec<(String, AccessObservationAdvance)>,
    list_changed: &mut bool,
) {
    for (room_id, observation) in observations {
        let previous = state.room_access_observed.get(room_id);
        let advance = AccessObservationAdvance {
            access: previous.is_none_or(|previous| previous.access != observation.access),
            history: previous.is_none_or(|previous| {
                previous.history_visibility != observation.history_visibility
            }),
        };
        if !advance.access && !advance.history {
            continue;
        }
        state
            .room_access_observed
            .insert(room_id.clone(), observation.clone());
        if advance.access && state.room_access.get(room_id) != Some(&observation.access) {
            state
                .room_access
                .insert(room_id.clone(), observation.access.clone());
            *list_changed = true;
        }
        advanced_rooms.push((room_id.clone(), advance));
    }
}

/// Reconcile the open settings snapshot from an advancing observation (#1177).
///
/// Only the properties whose own observation advanced move; the caller passes
/// that decision so an old value of the other property is never released. The
/// observation is the shared `room_access_observed` tuple, so ordinary rooms
/// reconcile too, not only Spaces. Canonical equality of the editable policy
/// (rule plus sorted, deduplicated allow target ids) suppresses a false change,
/// but it must not suppress authoritative metadata or availability advances: a
/// target-kind advance (`unknown` -> verified `space`), a completeness advance
/// and a join-rule availability advance all reach the open settings. Only the
/// access-relevant fields move; name, topic, avatar, permissions and members
/// stay.
fn reconcile_open_settings(
    state: &mut AppState,
    room_id: &str,
    observed: &RoomAccessObservation,
    advance: AccessObservationAdvance,
) -> bool {
    let Some(settings) = state
        .room_management
        .settings
        .as_mut()
        .filter(|settings| settings.room_id == room_id)
    else {
        return false;
    };
    let mut changed = false;
    if advance.access && settings.access != observed.access {
        let same_editable_policy = crate::state::canonical_access_policy(&settings.access)
            .is_some()
            && crate::state::canonical_access_policy(&settings.access)
                == crate::state::canonical_access_policy(&observed.access);
        if same_editable_policy {
            // Same editable policy: advance the authoritative metadata in place
            // and keep the locally held target order. A reordered server allow
            // list with identical facts is not a change at all.
            let before = settings.access.clone();
            apply_observed_access_metadata(&mut settings.access, &observed.access);
            if settings.access != before {
                settings.join_rule = settings.access.join_rule.unwrap_or(settings.join_rule);
                changed = true;
            }
        } else {
            settings.access = observed.access.clone();
            settings.join_rule = settings.access.join_rule.unwrap_or(settings.join_rule);
            changed = true;
        }
    }
    if advance.history && settings.history_visibility != observed.history_visibility {
        settings.history_visibility = observed.history_visibility;
        changed = true;
    }
    changed
}

/// Advance the authoritative metadata of an equal editable policy: the rule
/// availability, the restricted completeness and the verified target kinds.
fn apply_observed_access_metadata(
    current: &mut crate::state::RoomAccessCondition,
    observed: &crate::state::RoomAccessCondition,
) {
    current.join_rule = observed.join_rule;
    current.restricted = observed.restricted;
    for target in &mut current.allow_targets {
        if let Some(observed_target) = observed
            .allow_targets
            .iter()
            .find(|candidate| candidate.room_id == target.room_id)
        {
            target.kind = observed_target.kind;
        }
    }
}

pub(crate) fn handle_room_list_updated(
    state: &mut AppState,
    spaces: Vec<crate::state::SpaceSummary>,
    rooms: Vec<crate::state::RoomSummary>,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    if matches!(state.room_list.readiness, RoomListReadiness::Uninitialized) {
        state.room_list.readiness = RoomListReadiness::Ready {
            source: RoomListSource::Cache,
            generation: 0,
        };
    }
    handle_room_list_updated_with_crawler(state, spaces, rooms, true, true)
}

/// Apply a successful local leave before the room-list service catches up.
/// Provisional snapshots deliberately merge with the previous list, so they
/// cannot be used to remove a room that has just been left.
pub(crate) fn handle_room_left_locally(state: &mut AppState, room_id: String) -> Vec<AppEffect> {
    // #1737: a declined invite is the same local decision as a leave. The
    // provisional merge retains invites it did not observe, so the decision has
    // to be recorded here or the invite would come back.
    let declined_invite = state.invites.iter().any(|invite| invite.room_id == room_id);
    if !is_session_ready(state)
        || (!declined_invite
            && !state.rooms.iter().any(|room| room.room_id == room_id)
            && !state.spaces.iter().any(|space| space.space_id == room_id))
    {
        return Vec::new();
    }
    state
        .room_list
        .locally_left_room_ids
        .insert(room_id.clone());
    let effects = if declined_invite {
        state.invites.retain(|invite| invite.room_id != room_id);
        vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
    } else {
        Vec::new()
    };
    // #1166: the room left the list, so its projected access condition goes with it.
    state.room_access.remove(&room_id);
    state.room_access_observed.remove(&room_id);
    state.room_access_pre_send.remove(&room_id);
    let joined_members_before_leave = state
        .rooms
        .iter()
        .find(|room| room.room_id == room_id)
        .map(|room| room.joined_members);
    let mut rooms = state.rooms.to_vec();
    rooms.retain(|room| room.room_id != room_id);
    let mut effects = effects;
    effects.extend(handle_room_list_updated_with_crawler(
        state,
        state.spaces.clone(),
        rooms,
        false,
        false,
    ));
    // #2780: leaving a room or Space changes the known Space graph, so
    // re-project the effective indexing policy even before the room-list
    // service catches up.
    let (room_ids, latest_event_ids) = super::search::search_crawler_rooms(state);
    effects.push(AppEffect::NotifySearchCrawlerRoomsAvailable {
        room_ids,
        latest_event_ids,
        disabled_room_ids: crate::state::disabled_indexing_rooms(state),
        settings: state.settings.values.search_crawler.clone(),
    });
    // After the room-list update, so a Space deselected by this leave asks for
    // nothing.
    effects.extend(super::space_children::handle_room_left(
        state,
        &room_id,
        joined_members_before_leave,
    ));
    effects
}

pub(crate) fn handle_room_joined_locally(state: &mut AppState, room_id: String) -> Vec<AppEffect> {
    state.room_list.locally_left_room_ids.remove(&room_id);
    super::space_children::record_room_joined(state, &room_id);
    Vec::new()
}

fn handle_room_list_updated_with_crawler(
    state: &mut AppState,
    spaces: Vec<crate::state::SpaceSummary>,
    rooms: Vec<crate::state::RoomSummary>,
    admit_crawler: bool,
    // #445: only an authoritative projection may invalidate per-Space navigation
    // memory. Kept separate from `admit_crawler` even though the current callers
    // pass the same value: conflating "may notify the search crawler" with "is
    // trustworthy enough to forget a user's selection" is how memory got erased.
    authoritative: bool,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    let own_user_id = session_user_id(state).map(str::to_owned);
    let mut rooms = rooms;
    // shortcut: external rejoins stay suppressed; revisit with ordered membership evidence.
    rooms.retain(|room| {
        !state
            .room_list
            .locally_left_room_ids
            .contains(&room.room_id)
    });
    // A removed room's old per-root receipts cannot be reused on rejoin. A
    // provisional list may be incomplete, so only prune it for a confirmed
    // local leave; an authoritative list may prune every absent room.
    let retained_room_ids = rooms
        .iter()
        .map(|room| room.room_id.clone())
        .collect::<BTreeSet<_>>();
    state.thread_unread.retain(|(room_id, _), _| {
        if authoritative {
            retained_room_ids.contains(room_id)
        } else {
            !state.room_list.locally_left_room_ids.contains(room_id)
        }
    });
    state.locally_read_activity.retain(|room_id, _| {
        if authoritative {
            retained_room_ids.contains(room_id)
        } else {
            !state.room_list.locally_left_room_ids.contains(room_id)
        }
    });
    let mut spaces = spaces;
    spaces.retain(|space| {
        !state
            .room_list
            .locally_left_room_ids
            .contains(&space.space_id)
    });
    preserve_known_avatar_thumbnails(state, &mut spaces, &mut rooms);
    suppress_stale_unread_after_local_read(state, &mut rooms);
    // #1238: a room-list snapshot never carries the thread counts, so re-derive
    // them from the reducer-held per-root values before any projection reads the
    // badge. `suppress_stale_unread_after_local_read` above deliberately leaves
    // these fields alone: a main-timeline read never touches a threaded receipt.
    super::thread::apply_thread_badge_totals(&state.thread_unread, &mut rooms);
    crate::state::refresh_room_summary_display_projection(
        &mut rooms,
        &state.profile,
        own_user_id.as_deref(),
    );
    let newly_unread_room_id = newly_unread_room_id(&state.rooms, &rooms);
    let preview_room_id = newly_unread_room_id
        .as_deref()
        .filter(|room_id| {
            latest_event_is_new_and_foreign(&state.rooms, &rooms, room_id, own_user_id.as_deref())
        })
        .map(str::to_owned);
    let had_active_room_before_update = state.navigation.active_room_id.is_some();
    crate::space_order::reconcile_space_order_echoes(
        &mut state.space_order_echoes,
        &mut spaces,
        authoritative,
    );
    crate::sort_spaces_by_order(&mut spaces);
    state.spaces = spaces;
    // The renderable allow-target subset depends on which Spaces are joined
    // (#1177), so refresh it whenever the space list moves.
    super::room_management::sync_draft_renderable_targets(state);
    let removed_room_interactions = if authoritative {
        let before = state.room_interactions.len();
        state
            .room_interactions
            .retain(|room_id, _| retained_room_ids.contains(room_id));
        before != state.room_interactions.len()
    } else {
        false
    };
    // #1364: merge the activity this client remembers for a room into the
    // snapshot before it becomes authoritative, then advance the cache from the
    // snapshot's live values. A provisional or partial list may only prune the
    // rooms it knows left locally, exactly like the other room-keyed memory.
    state.room_activity.merge_into_rooms(&mut rooms);
    for room in &rooms {
        if let Some(activity) = room.conversation_activity {
            state.room_activity.observe(&room.room_id, activity);
        }
    }
    if authoritative {
        state
            .room_activity
            .retain_rooms(|room_id| retained_room_ids.contains(room_id));
    } else {
        let locally_left = &state.room_list.locally_left_room_ids;
        state
            .room_activity
            .retain_rooms(|room_id| !locally_left.contains(room_id));
    }
    state.rooms.set(rooms);
    retain_navigation_room_memory(state, authoritative);
    recompute_room_list_projection(state);
    state.composer_drafts.retain_rooms(&retained_room_ids);
    state.scheduled_sends.retain_rooms(&retained_room_ids);
    state.upload_staging.retain_rooms(&retained_room_ids);
    state.media_gallery.retain_rooms(&retained_room_ids);
    refresh_timeline_scheduled_sends(state);
    refresh_timeline_upload_staging(state);
    refresh_timeline_media_gallery(state);

    let mut effects = vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)];
    if removed_room_interactions {
        effects.push(AppEffect::EmitUiEvent(UiEvent::RoomInteractionsChanged));
    }
    let observation = if newly_unread_room_id.is_some() {
        crate::state::NativeAttentionObservationKind::Live
    } else {
        crate::state::NativeAttentionObservationKind::InitialSync
    };
    let (native_attention_changed, native_attention_diagnostic) =
        super::native_attention::recompute_native_attention_from_rooms_for_live_room(
            state,
            observation,
            newly_unread_room_id.as_deref(),
            preview_room_id.as_deref(),
        );
    effects.push(native_attention_diagnostic);
    if native_attention_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged));
    }

    // Notify the search crawler of all current joined rooms on every
    // RoomListUpdate so it can idempotently start/resume any missing
    // crawls. The actor is responsible for deduplication.
    if admit_crawler {
        // Emit for every authoritative room list, whatever the crawler speed and
        // even when it is empty: the notification also carries the account's
        // content policy (which governs queries while crawling is paused) and is
        // what prunes commitments for rooms that are gone. A paused setting only
        // means the actor starts no crawls.
        let crawler_settings = &state.settings.values.search_crawler;
        let (room_ids, latest_event_ids) = super::search::search_crawler_rooms(state);
        effects.push(AppEffect::NotifySearchCrawlerRoomsAvailable {
            room_ids,
            latest_event_ids,
            disabled_room_ids: crate::state::disabled_indexing_rooms(state),
            settings: crawler_settings.clone(),
        });
    }

    if state
        .navigation
        .active_space_id
        .as_deref()
        .is_some_and(|active_space_id| {
            !state
                .spaces
                .iter()
                .any(|space| space.space_id == active_space_id)
        })
    {
        state.navigation.active_space_id = None;
        if super::space_members::handle_selected(state, None) {
            effects.push(AppEffect::EmitUiEvent(UiEvent::SpaceMembersChanged));
        }
        if super::space_children::handle_selected(state, None) {
            effects.push(AppEffect::EmitUiEvent(UiEvent::SpaceChildrenChanged));
        }
    }
    // #1410: a Space this account is no longer in withdraws its offer.
    if super::space_children::withdraw_suggested_offer_for_left_space(state) {
        effects.push(AppEffect::EmitUiEvent(UiEvent::SpaceChildrenChanged));
    }

    if let Some(active_room_id) = state.navigation.active_room_id.clone() {
        let room_still_exists = state
            .rooms
            .iter()
            .any(|room| room.room_id == active_room_id);

        if !room_still_exists {
            state.navigation.active_room_id = None;
            let previous_room_id = state.timeline.room_id.clone().unwrap_or(active_room_id);
            let had_thread = state.thread != ThreadPaneState::Closed
                || state.thread_attention != ThreadAttentionState::Closed;
            let had_threads_list = state.threads_list != ThreadsListState::Closed;

            state.timeline = Default::default();
            state.thread = ThreadPaneState::Closed;
            state.thread_attention = ThreadAttentionState::Closed;
            state.threads_list = ThreadsListState::Closed;
            // #1160: the active room disappeared, so the room-scoped panel
            // projection closes with it (the backing queue stays authoritative).
            state.scheduled_sends_list = ScheduledSendsListState::Closed;
            state.navigation.event_navigation = crate::state::EventNavigationState::Idle;

            effects.push(AppEffect::EmitUiEvent(UiEvent::TimelineChanged {
                room_id: previous_room_id,
            }));
            if had_thread {
                effects.push(AppEffect::EmitUiEvent(UiEvent::ThreadChanged));
            }
            if had_threads_list {
                effects.push(AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged));
            }
        }
    }

    if had_active_room_before_update
        && state.navigation.active_room_id.is_none()
        && state.navigation.active_space_id.is_some()
        && let Some(room_id) = preferred_room_id_in_active_space(state)
    {
        select_active_room_after_room_list_update(state, &mut effects, room_id);
    }

    if let Some(active_room_id) = state.navigation.active_room_id.clone()
        && active_room_left_selected_space(state, &active_room_id)
    {
        retarget_active_room_for_selected_space(state, &mut effects, active_room_id);
    }

    if let Some(active_room_id) = state.navigation.active_room_id.clone()
        && state.timeline.room_id.as_deref() != Some(active_room_id.as_str())
        && room_exists(state, &active_room_id)
    {
        select_active_room_after_room_list_update(state, &mut effects, active_room_id);
    }

    if !had_active_room_before_update && state.navigation.active_room_id.is_none() {
        let next_room_id = if state.navigation.active_space_id.is_some() {
            preferred_room_id_in_active_space(state)
        } else {
            first_default_room_id(state)
        };
        if let Some(room_id) = next_room_id {
            state.navigation.active_room_id = Some(room_id.clone());
            state.timeline = TimelinePaneState {
                room_id: Some(room_id.clone()),
                is_subscribed: false,
                is_paginating_backwards: false,
                composer: state.composer_drafts.composer_for_room(&room_id),
                submission_registry: state.timeline.submission_registry.clone(),
                scheduled_send_capability: state.scheduled_sends.capability.clone(),
                scheduled_sends: state.scheduled_sends.items_for_room(&room_id),
                staged_uploads: state.upload_staging.items_for_room(&room_id),
                media_gallery: state.media_gallery.items_for_room(&room_id),
                media_gallery_pagination: state.media_gallery.pagination_for_room(&room_id),
                display_media: Default::default(),
                media_downloads: Default::default(),
                reply_quote_thumbnails: Default::default(),
                continuity: Default::default(),
            };
            effects.push(AppEffect::SubscribeTimeline {
                room_id: room_id.clone(),
            });
            effects.push(AppEffect::EmitUiEvent(UiEvent::TimelineChanged { room_id }));
        }
    }

    recompute_room_list_projection(state);
    effects
}

pub(crate) fn handle_room_list_bootstrap_started(
    state: &mut AppState,
    generation: u64,
    source: RoomListSource,
) -> Vec<AppEffect> {
    if !is_session_ready(state) || generation <= room_list_generation(&state.room_list.readiness) {
        return Vec::new();
    }
    state.room_list.readiness = RoomListReadiness::Loading { source, generation };
    recompute_room_list_projection(state);
    vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
}

pub(crate) fn handle_room_list_snapshot_provisional(
    state: &mut AppState,
    generation: u64,
    source: RoomListSource,
    spaces: Vec<crate::state::SpaceSummary>,
    rooms: Vec<crate::state::RoomSummary>,
    mut invites: Vec<crate::state::InvitePreview>,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    if !room_list_provisional_matches_current(&state.room_list.readiness, generation, source)
        || (spaces.is_empty() && rooms.is_empty() && invites.is_empty())
    {
        return Vec::new();
    }
    preserve_known_invite_avatar_thumbnails(state, &mut invites);
    // #1737: a provisional projection may omit an invite simply because the
    // cache does not hold it, so it refreshes known invites and retains the ones
    // it did not observe. Only an authoritative snapshot may retract one.
    let locally_left = &state.room_list.locally_left_room_ids;
    let mut merged_invites = state.invites.clone();
    merged_invites.retain(|invite| !locally_left.contains(&invite.room_id));
    for invite in invites {
        if locally_left.contains(&invite.room_id) {
            continue;
        }
        if let Some(existing) = merged_invites
            .iter_mut()
            .find(|existing| existing.room_id == invite.room_id)
        {
            *existing = invite;
        } else {
            merged_invites.push(invite);
        }
    }
    state.invites = merged_invites;
    let mut merged_spaces = state.spaces.clone();
    for space in spaces {
        if let Some(existing) = merged_spaces
            .iter_mut()
            .find(|existing| existing.space_id == space.space_id)
        {
            *existing = space;
        } else {
            merged_spaces.push(space);
        }
    }
    let mut merged_rooms = state.rooms.to_vec();
    merged_rooms.retain(|room| {
        !merged_spaces
            .iter()
            .any(|space| space.space_id == room.room_id)
    });
    for room in rooms {
        if merged_spaces
            .iter()
            .any(|space| space.space_id == room.room_id)
        {
            merged_rooms.retain(|existing| existing.room_id != room.room_id);
        } else if let Some(existing) = merged_rooms
            .iter_mut()
            .find(|existing| existing.room_id == room.room_id)
        {
            *existing = room;
        } else {
            merged_rooms.push(room);
        }
    }
    let effects =
        handle_room_list_updated_with_crawler(state, merged_spaces, merged_rooms, false, false);
    if state.room_list.active_filter == RoomListFilter::Invites {
        recompute_room_list_projection(state);
    }
    effects
}

pub(crate) fn handle_room_list_snapshot_authoritative(
    state: &mut AppState,
    generation: u64,
    source: RoomListSource,
    spaces: Vec<crate::state::SpaceSummary>,
    rooms: Vec<crate::state::RoomSummary>,
    mut invites: Vec<crate::state::InvitePreview>,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    if !room_list_authoritative_matches_current(&state.room_list.readiness, generation, source) {
        return Vec::new();
    }
    preserve_known_invite_avatar_thumbnails(state, &mut invites);
    state.room_list.readiness = RoomListReadiness::Ready { source, generation };
    state.invites = invites;
    let mut effects = handle_room_list_updated_with_crawler(state, spaces, rooms, true, true);
    if state.room_list.active_filter == RoomListFilter::Invites {
        recompute_room_list_projection(state);
    }
    effects.extend(super::navigation::seed_legacy_space_order(state));
    effects
}

pub(crate) fn handle_room_list_bootstrap_failed(
    state: &mut AppState,
    generation: u64,
    source: RoomListSource,
    kind: RoomListFailureKind,
) -> Vec<AppEffect> {
    if !matches!(
        state.room_list.readiness,
        RoomListReadiness::Loading {
            source: current_source,
            generation: current_generation,
        } if current_generation == generation && current_source == source
    ) {
        return Vec::new();
    }
    state.room_list.readiness = RoomListReadiness::Failed {
        source,
        generation,
        kind,
    };
    recompute_room_list_projection(state);
    vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
}

fn room_list_generation(readiness: &RoomListReadiness) -> u64 {
    match readiness {
        RoomListReadiness::Uninitialized => 0,
        RoomListReadiness::Loading { generation, .. }
        | RoomListReadiness::Ready { generation, .. }
        | RoomListReadiness::Failed { generation, .. } => *generation,
    }
}

pub(super) fn room_list_provisional_matches_current(
    readiness: &RoomListReadiness,
    generation: u64,
    source: RoomListSource,
) -> bool {
    matches!(
        readiness,
        RoomListReadiness::Uninitialized
            if source == RoomListSource::Cache && generation == 0
    ) || matches!(
        readiness,
        RoomListReadiness::Loading {
            source: current_source,
            generation: current_generation,
        }
        | RoomListReadiness::Ready {
            source: current_source,
            generation: current_generation,
        } if *current_generation == generation && *current_source == source
    )
}

fn room_list_authoritative_matches_current(
    readiness: &RoomListReadiness,
    generation: u64,
    source: RoomListSource,
) -> bool {
    matches!(
        readiness,
        RoomListReadiness::Loading {
            source: current_source,
            generation: current_generation,
        }
        | RoomListReadiness::Ready {
            source: current_source,
            generation: current_generation,
        } if *current_generation == generation && *current_source == source
    )
}

/// #1364: apply the persisted per-room conversation-activity cache.
///
/// Merging is additive: a room keeps whichever timestamp is newer, so a load
/// that lands after a live projection never moves a room backwards.
pub(crate) fn handle_room_activity_loaded(
    state: &mut AppState,
    activity: crate::state::RoomActivityState,
) -> Vec<AppEffect> {
    state.room_activity = activity;
    let merged = state
        .room_activity
        .merge_into_shared_rooms(&mut state.rooms);
    if !merged {
        return Vec::new();
    }
    recompute_room_list_projection(state);
    vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
}

fn newly_unread_room_id(
    previous_rooms: &impl crate::state::RoomCollection,
    rooms: &impl crate::state::RoomCollection,
) -> Option<String> {
    let previous_by_id: HashMap<&str, &RoomSummary> = previous_rooms
        .room_iter()
        .map(|room| (room.room_id.as_str(), room))
        .collect();
    rooms
        .room_iter()
        .filter_map(|room| {
            let previous = previous_by_id.get(room.room_id.as_str())?;
            (room.unread_count > previous.unread_count)
                .then(|| (room.unread_count - previous.unread_count, room))
        })
        .max_by_key(|(increase, room)| (*increase, room.recency_stamp.unwrap_or_default()))
        .map(|(_, room)| room.room_id.clone())
}

/// Whether `room_id`'s latest event changed in this observation and another user sent
/// it: the only case in which the OS preview may show that event's text (#994). A
/// latest event that stayed the same is not what raised the unread count, and an
/// event of the user's own is never shown back to them.
fn latest_event_is_new_and_foreign(
    previous_rooms: &impl crate::state::RoomCollection,
    rooms: &impl crate::state::RoomCollection,
    room_id: &str,
    own_user_id: Option<&str>,
) -> bool {
    let latest_event_id = |list: &dyn crate::state::RoomCollection| {
        list.room_iter()
            .find(|room| room.room_id == room_id)
            .and_then(|room| room.latest_event.as_ref())
            .map(|event| (event.event_id.clone(), event.sender_id.clone()))
    };
    let Some((event_id, sender_id)) = latest_event_id(rooms) else {
        return false;
    };
    let changed = latest_event_id(previous_rooms)
        .is_none_or(|(previous_event_id, _)| previous_event_id != event_id);
    let foreign = match (sender_id.as_deref(), own_user_id) {
        (Some(sender), Some(own)) => sender != own,
        // Without both ids nothing proves the sender is someone else.
        _ => false,
    };
    changed && !event_id.is_empty() && foreign
}

fn suppress_stale_unread_after_local_read(state: &AppState, rooms: &mut [RoomSummary]) {
    for room in rooms {
        if !room_has_unread_metrics(room) {
            continue;
        }
        let Some(existing_room) = state
            .rooms
            .iter()
            .find(|candidate| candidate.room_id == room.room_id)
        else {
            continue;
        };
        if room_has_unread_metrics(existing_room) {
            continue;
        }
        let fully_read_event_id_present = state
            .live_signals
            .rooms
            .get(&room.room_id)
            .and_then(|signals| signals.fully_read_event_id.as_deref())
            .is_some();
        // Compare with the activity the local read cleared, not with the
        // current state: that can since have moved to a newer latest event
        // without its counts (#1683), and that zero is no read of it.
        let read_this_activity = state
            .locally_read_activity
            .get(&room.room_id)
            .is_some_and(|read| *read == RoomReadActivity::of(room));
        if !fully_read_event_id_present || !read_this_activity {
            continue;
        }
        room.marked_unread = false;
        room.unread_count = 0;
        room.notification_count = 0;
        room.highlight_count = 0;
    }
}

fn room_has_unread_metrics(room: &RoomSummary) -> bool {
    room.unread_count > 0
        || room.notification_count > 0
        || room.highlight_count > 0
        || room.marked_unread
}

/// Preserve an invite avatar thumbnail only from the same room id and the same
/// MXC URI. A changed face must stay unrequested rather than inherit the old
/// thumbnail.
fn preserve_known_invite_avatar_thumbnails(
    state: &AppState,
    invites: &mut [crate::state::InvitePreview],
) {
    let known_thumbnails = collect_known_avatar_thumbnails(state, true);

    for invite in invites {
        let Some(previous) = state
            .invites
            .iter()
            .find(|existing| existing.room_id == invite.room_id)
            .and_then(|existing| existing.avatar.as_ref())
        else {
            continue;
        };
        let Some(next) = invite.avatar.as_ref() else {
            continue;
        };
        if previous.mxc_uri != next.mxc_uri {
            continue;
        }
        preserve_avatar_thumbnail(&known_thumbnails, &mut invite.avatar);
    }
}

fn preserve_known_avatar_thumbnails(
    state: &AppState,
    spaces: &mut [SpaceSummary],
    rooms: &mut [crate::state::RoomSummary],
) {
    let known_thumbnails = collect_known_avatar_thumbnails(state, false);

    for room in rooms {
        preserve_avatar_thumbnail(&known_thumbnails, &mut room.avatar);
    }
    for space in spaces {
        preserve_avatar_thumbnail(&known_thumbnails, &mut space.avatar);
    }
}

pub(crate) fn handle_room_list_filter_selected(
    state: &mut AppState,
    filter: RoomListFilter,
) -> Vec<AppEffect> {
    if !is_session_ready(state) || state.room_list.active_filter == filter {
        return Vec::new();
    }

    state.room_list.active_filter = filter;
    recompute_room_list_projection(state);
    vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
}

pub(crate) fn handle_room_list_filter_applied(
    state: &mut AppState,
    projection: crate::state::RoomListProjection,
) -> Vec<AppEffect> {
    if !is_session_ready(state) || state.room_list == projection {
        return Vec::new();
    }

    state.room_list = projection;
    vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
}

pub(crate) fn handle_room_tags_updated(
    state: &mut AppState,
    room_id: String,
    tags: crate::state::RoomTags,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    let Some(current) = state.rooms.iter().find(|room| room.room_id == room_id) else {
        return Vec::new();
    };
    if current.tags == tags {
        return Vec::new();
    }
    let Some(room) = state.room_mut(&room_id) else {
        return Vec::new();
    };
    room.tags = tags;
    vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
}

pub(crate) fn handle_room_tag_set(
    state: &mut AppState,
    room_id: String,
    tag: RoomTagKind,
    info: RoomTagInfo,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    let Some(current) = state.rooms.iter().find(|room| room.room_id == room_id) else {
        return Vec::new();
    };
    let mut tags = current.tags.clone();
    tags.set(tag, info);
    if current.tags == tags {
        return Vec::new();
    }
    let Some(room) = state.room_mut(&room_id) else {
        return Vec::new();
    };
    room.tags = tags;
    vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
}

pub(crate) fn handle_room_tag_removed(
    state: &mut AppState,
    room_id: String,
    tag: RoomTagKind,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    let Some(current) = state.rooms.iter().find(|room| room.room_id == room_id) else {
        return Vec::new();
    };
    let mut tags = current.tags.clone();
    tags.remove(tag);
    if current.tags == tags {
        return Vec::new();
    }
    let Some(room) = state.room_mut(&room_id) else {
        return Vec::new();
    };
    room.tags = tags;
    vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
}

pub(crate) fn handle_room_pinned_events_updated(
    state: &mut AppState,
    room_id: String,
    mut pinned: Vec<PinnedEvent>,
) -> Vec<AppEffect> {
    if !has_session_projection_context(state) {
        return Vec::new();
    }

    let own_user_id = session_user_id(state);
    for event in &mut pinned {
        event.sender_label = event.sender.as_deref().and_then(|sender| {
            crate::state::resolve_timeline_user_display_label_in_room(
                &state.profile,
                &room_id,
                sender,
                event.sender_label.as_deref(),
                own_user_id,
            )
        });
    }

    let entry = state.room_interactions.entry(room_id).or_default();
    if entry.pinned_events == pinned {
        return Vec::new();
    }

    entry.pinned_events = pinned;
    vec![AppEffect::EmitUiEvent(UiEvent::RoomInteractionsChanged)]
}

pub(crate) fn handle_pin_event_requested(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    event_id: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state) || event_id.is_empty() || !room_exists(state, &room_id) {
        return Vec::new();
    }

    let entry = state.room_interactions.entry(room_id.clone()).or_default();
    if !entry.pin_operation.accepts_new_request() {
        return Vec::new();
    }

    entry.pin_operation = PinOperationState::Pending {
        request_id,
        room_id,
        event_id,
        op: PinOp::Pin,
    };
    vec![AppEffect::EmitUiEvent(UiEvent::RoomInteractionsChanged)]
}

pub(crate) fn handle_pin_event_completed(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
) -> Vec<AppEffect> {
    if !has_session_projection_context(state) {
        return Vec::new();
    }

    let Some(entry) = state.room_interactions.get_mut(&room_id) else {
        return Vec::new();
    };
    if !matches!(
        entry.pin_operation,
        PinOperationState::Pending {
            request_id: pending_request_id,
            op: PinOp::Pin,
            ..
        } if pending_request_id == request_id
    ) {
        return Vec::new();
    }

    entry.pin_operation = PinOperationState::Idle;
    vec![AppEffect::EmitUiEvent(UiEvent::RoomInteractionsChanged)]
}

pub(crate) fn handle_pin_event_failed(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    _kind: crate::state::OperationFailureKind,
) -> Vec<AppEffect> {
    if !has_session_projection_context(state) {
        return Vec::new();
    }

    let Some(entry) = state.room_interactions.get_mut(&room_id) else {
        return Vec::new();
    };
    let PinOperationState::Pending {
        request_id: pending_request_id,
        event_id,
        op: PinOp::Pin,
        ..
    } = &entry.pin_operation
    else {
        return Vec::new();
    };
    if *pending_request_id != request_id {
        return Vec::new();
    };
    let event_id = event_id.clone();

    entry.pin_operation = PinOperationState::Failed {
        room_id,
        event_id,
        op: PinOp::Pin,
        recoverable: true,
    };
    state.errors.push(AppError {
        code: "pin_event_failed".to_owned(),
        message: PIN_EVENT_FAILED_MESSAGE.to_owned(),
        recoverable: true,
        reason: None,
    });
    vec![
        AppEffect::EmitUiEvent(UiEvent::RoomInteractionsChanged),
        AppEffect::EmitUiEvent(UiEvent::ErrorChanged),
    ]
}

pub(crate) fn handle_unpin_event_requested(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    event_id: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state) || event_id.is_empty() || !room_exists(state, &room_id) {
        return Vec::new();
    }

    let entry = state.room_interactions.entry(room_id.clone()).or_default();
    if !entry.pin_operation.accepts_new_request() {
        return Vec::new();
    }

    entry.pin_operation = PinOperationState::Pending {
        request_id,
        room_id,
        event_id,
        op: PinOp::Unpin,
    };
    vec![AppEffect::EmitUiEvent(UiEvent::RoomInteractionsChanged)]
}

pub(crate) fn handle_unpin_event_completed(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
) -> Vec<AppEffect> {
    if !has_session_projection_context(state) {
        return Vec::new();
    }

    let Some(entry) = state.room_interactions.get_mut(&room_id) else {
        return Vec::new();
    };
    if !matches!(
        entry.pin_operation,
        PinOperationState::Pending {
            request_id: pending_request_id,
            op: PinOp::Unpin,
            ..
        } if pending_request_id == request_id
    ) {
        return Vec::new();
    }

    entry.pin_operation = PinOperationState::Idle;
    vec![AppEffect::EmitUiEvent(UiEvent::RoomInteractionsChanged)]
}

pub(crate) fn handle_unpin_event_failed(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    _kind: crate::state::OperationFailureKind,
) -> Vec<AppEffect> {
    if !has_session_projection_context(state) {
        return Vec::new();
    }

    let Some(entry) = state.room_interactions.get_mut(&room_id) else {
        return Vec::new();
    };
    let PinOperationState::Pending {
        request_id: pending_request_id,
        event_id,
        op: PinOp::Unpin,
        ..
    } = &entry.pin_operation
    else {
        return Vec::new();
    };
    if *pending_request_id != request_id {
        return Vec::new();
    };
    let event_id = event_id.clone();

    entry.pin_operation = PinOperationState::Failed {
        room_id,
        event_id,
        op: PinOp::Unpin,
        recoverable: true,
    };
    state.errors.push(AppError {
        code: "unpin_event_failed".to_owned(),
        message: UNPIN_EVENT_FAILED_MESSAGE.to_owned(),
        recoverable: true,
        reason: None,
    });
    vec![
        AppEffect::EmitUiEvent(UiEvent::RoomInteractionsChanged),
        AppEffect::EmitUiEvent(UiEvent::ErrorChanged),
    ]
}

pub(crate) fn handle_room_marked_as_read_requested(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    event_id: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state) || !room_exists(state, &room_id) {
        return Vec::new();
    }

    let _ = (request_id, event_id);
    vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
}

pub(crate) fn handle_room_marked_as_read_succeeded(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
) -> Vec<AppEffect> {
    if !has_session_projection_context(state) || !room_exists(state, &room_id) {
        return Vec::new();
    }

    let _ = request_id;
    if let Some(room) = state.room_mut(&room_id) {
        room.marked_unread = false;
        room.unread_count = 0;
        room.notification_count = 0;
        room.highlight_count = 0;
        let activity = RoomReadActivity::of(room);
        state.locally_read_activity.insert(room_id, activity);
        recompute_room_list_projection(state);
    }
    // #1803: `Candidate --> Idle: RoomMarkedRead`. The counts just moved, so the
    // published candidate and the badge are recomputed from the projection in
    // this same reduce; waiting for the next room-list snapshot left the banner
    // and sound gate raised while the badge was already zero.
    let (native_attention_changed, native_attention_diagnostic) =
        super::native_attention::recompute_native_attention_from_rooms(
            state,
            crate::state::NativeAttentionObservationKind::InitialSync,
        );
    let mut effects = vec![
        AppEffect::EmitUiEvent(UiEvent::RoomListChanged),
        native_attention_diagnostic,
    ];
    if native_attention_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged));
    }
    effects
}

/// #2030 B2: settle the room list for a confirmed main-room read boundary.
///
/// The boundary is proof only while the room list's own newest activity is still
/// that event: then every event the list counts is at or before the boundary, so
/// the main unread and attention it carries are stale. A list that moved on --
/// a newer event, whether the timeline or the list saw it first -- keeps its
/// counts, because a message that arrived before the read was confirmed is still
/// unread.
///
/// `marked_unread` and the thread counts are different scopes and stay as they
/// are: an explicit mark-unread is the reader's own intent, and a thread reply is
/// never part of the main-room boundary. A room the reader marked unread also
/// records no locally-read activity, so the stale-snapshot suppression below
/// cannot clear that intent later.
///
/// Returns whether the projection changed.
pub(crate) fn settle_room_list_read_boundary(
    state: &mut AppState,
    room_id: &str,
    boundary_event_id: &str,
) -> bool {
    if !has_session_projection_context(state) {
        return false;
    }

    let Some(room) = state.rooms.iter().find(|room| room.room_id == room_id) else {
        return false;
    };
    let list_shows_boundary = room
        .latest_event
        .as_ref()
        .map(|latest| latest.event_id.as_str())
        == Some(boundary_event_id);
    if !list_shows_boundary {
        return false;
    }
    // An explicit mark-unread is the reader's own intent, not a read position, and
    // clearing counts under it would leave a dot that the next snapshot restores as
    // stale counts.
    if room.marked_unread {
        return false;
    }
    let cleared = room.unread_count > 0 || room.notification_count > 0 || room.highlight_count > 0;
    // Room-level counters can include thread replies this device has not observed
    // yet, and a thread highlight cannot be restored once dropped; keep them for
    // the echo, which knows the thread's own read state.
    let clear_thread_counters = room.thread_unread_count == 0;
    let needs_update = room.unread_count > 0
        || (clear_thread_counters && (room.notification_count > 0 || room.highlight_count > 0));
    // Record the covered activity even when there was nothing left to clear: the
    // echo may have settled these counts already, and a later snapshot that still
    // shows this activity is stale either way.
    let activity = RoomReadActivity::of(room);
    state
        .locally_read_activity
        .insert(room_id.to_owned(), activity);
    if needs_update && let Some(room) = state.room_mut(room_id) {
        room.unread_count = 0;
        if clear_thread_counters {
            room.notification_count = 0;
            room.highlight_count = 0;
        }
    }
    if !cleared {
        return false;
    }
    recompute_room_list_projection(state);
    true
}

pub(crate) fn handle_room_marked_as_read_failed(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    kind: OperationFailureKind,
) -> Vec<AppEffect> {
    if !has_session_projection_context(state) || !room_exists(state, &room_id) {
        return Vec::new();
    }

    let _ = (request_id, kind);
    vec![AppEffect::EmitUiEvent(UiEvent::ErrorChanged)]
}

pub(crate) fn handle_room_and_threads_marked_as_read_requested(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state) || !room_exists(state, &room_id) {
        return Vec::new();
    }

    let _ = request_id;
    vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
}

/// #2216: settle a room-wide read only while the room list still shows the
/// boundary the command wrote. A later remote event keeps its counts; the
/// server-side manual unread flag is cleared either way because sending the
/// read receipts clears it in the SDK.
pub(crate) fn handle_room_and_threads_marked_as_read_succeeded(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    boundary_event_id: Option<String>,
) -> Vec<AppEffect> {
    if !has_session_projection_context(state) || !room_exists(state, &room_id) {
        return Vec::new();
    }

    let _ = request_id;
    let list_shows_boundary = state
        .rooms
        .iter()
        .find(|room| room.room_id == room_id)
        .is_some_and(|room| match boundary_event_id.as_deref() {
            Some(boundary_event_id) => {
                room.latest_event
                    .as_ref()
                    .map(|latest| latest.event_id.as_str())
                    == Some(boundary_event_id)
            }
            None => room.latest_event.is_none(),
        });

    let mut room_list_changed = false;
    if let Some(room) = state.room_mut(&room_id) {
        if room.marked_unread {
            room.marked_unread = false;
            room_list_changed = true;
        }
        if list_shows_boundary {
            let counts_changed = room.unread_count > 0
                || room.notification_count > 0
                || room.highlight_count > 0
                || room.thread_unread_count > 0
                || room.thread_highlight_count > 0;
            room.unread_count = 0;
            room.notification_count = 0;
            room.highlight_count = 0;
            let activity = RoomReadActivity::of(room);
            state
                .locally_read_activity
                .insert(room_id.clone(), activity);
            room_list_changed |= counts_changed;
        }
    }

    let threads_list_changed =
        list_shows_boundary && super::thread::clear_room_thread_unread(state, &room_id);
    room_list_changed |= threads_list_changed;
    if room_list_changed {
        recompute_room_list_projection(state);
    }

    // #1803: the room-wide read moves the same attention counts as the
    // main-timeline read, so the candidate and native badge settle here too.
    let (native_attention_changed, native_attention_diagnostic) =
        super::native_attention::recompute_native_attention_from_rooms(
            state,
            crate::state::NativeAttentionObservationKind::InitialSync,
        );
    let mut effects = vec![
        AppEffect::EmitUiEvent(UiEvent::RoomListChanged),
        native_attention_diagnostic,
    ];
    if threads_list_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged));
    }
    if native_attention_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged));
    }
    effects
}

pub(crate) fn handle_room_and_threads_marked_as_read_failed(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    kind: OperationFailureKind,
) -> Vec<AppEffect> {
    if !has_session_projection_context(state) || !room_exists(state, &room_id) {
        return Vec::new();
    }

    let _ = (request_id, kind);
    vec![AppEffect::EmitUiEvent(UiEvent::ErrorChanged)]
}

pub(crate) fn handle_room_marked_as_unread_requested(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    unread: bool,
) -> Vec<AppEffect> {
    if !is_session_ready(state) || !room_exists(state, &room_id) {
        return Vec::new();
    }

    let _ = (request_id, unread);
    vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
}

pub(crate) fn handle_room_marked_as_unread_succeeded(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    unread: bool,
) -> Vec<AppEffect> {
    if !has_session_projection_context(state) || !room_exists(state, &room_id) {
        return Vec::new();
    }

    let _ = request_id;
    if let Some(room) = state.room_mut(&room_id) {
        room.marked_unread = unread;
        recompute_room_list_projection(state);
    }
    vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
}

pub(crate) fn handle_room_marked_as_unread_failed(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    kind: OperationFailureKind,
) -> Vec<AppEffect> {
    if !has_session_projection_context(state) || !room_exists(state, &room_id) {
        return Vec::new();
    }

    let _ = (request_id, kind);
    vec![AppEffect::EmitUiEvent(UiEvent::ErrorChanged)]
}
