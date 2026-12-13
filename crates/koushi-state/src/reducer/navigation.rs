use crate::{
    effect::{AppEffect, UiEvent},
    sidebar::compose_sidebar_for_state,
    state::{
        AppState, EventNavigationFailureKind, EventNavigationSource, EventNavigationState,
        NavigationState, RoomListFilter, RoomListReadiness, RoomListSource,
        ScheduledSendsListState, SearchScope, SearchState, SidebarSectionKind,
        SidebarSectionReveal, SpaceConversationSurface, sidebar_scope_key,
    },
};

use super::{
    avatar::{collect_known_avatar_thumbnails, preserve_avatar_thumbnail},
    clear_active_room_for_navigation, is_session_ready, preferred_selection_in_space,
    recompute_room_list_projection, remember_active_room_for_current_space,
    select_active_room_for_navigation,
};

const MAX_ROOM_SCROLL_ANCHORS: usize = 200;

/// #1366: record the section a settled conversation selection revealed.
///
/// Selecting a conversation through a notification or permalink must show its
/// row even when the scope's persisted state would hide it: a collapsed section
/// hides every row, and the bound hides rows past
/// [`crate::SIDEBAR_SECTION_DEFAULT_VISIBLE_COUNT`]. The projection already keeps
/// the open conversation inside the bound; this transition keeps its section
/// uncollapsed. The reveal is scoped and session-only, and the user's own
/// collapse choice for the same scope and section clears it, so the persisted
/// preferences stay the user's. The bound toggle is a separate dimension and
/// leaves the reveal alone.
pub(crate) fn reveal_sidebar_section_for_room(state: &mut AppState, room_id: &str) {
    let scope_key = sidebar_scope_key(state.navigation.active_space_id.as_deref()).to_owned();
    let section = collapsed_section_containing(state, room_id);
    state.navigation.revealed_sidebar_section = section.map(|section| SidebarSectionReveal {
        scope: scope_key,
        section,
    });
}

/// Clear a reveal the user has overridden, or that no longer applies.
pub(crate) fn clear_revealed_sidebar_section(state: &mut AppState) {
    state.navigation.revealed_sidebar_section = None;
}

/// The section of the active scope that holds `room_id` and is collapsed.
fn collapsed_section_containing(state: &AppState, room_id: &str) -> Option<SidebarSectionKind> {
    let sections = compose_sidebar_for_state(state).sections;
    let section = if sections.rooms.iter().any(|room| room.room_id == room_id) {
        SidebarSectionKind::Rooms
    } else if sections.people.iter().any(|room| room.room_id == room_id) {
        SidebarSectionKind::Dms
    } else if sections
        .low_priority
        .iter()
        .any(|room| room.room_id == room_id)
    {
        SidebarSectionKind::LowPriority
    } else {
        return None;
    };
    let scope = state.settings.values.sidebar.scope(
        state.navigation.active_space_id.as_deref(),
        state.settings.values.room_list_sort,
    );
    section
        .scope_field(&scope)
        .is_some_and(|settings| settings.collapsed)
        .then_some(section)
}

pub(crate) fn handle_invite_list_updated(
    state: &mut AppState,
    mut invites: Vec<crate::state::InvitePreview>,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    preserve_known_avatar_thumbnails(state, &mut invites);
    state.invites = invites;
    if state.room_list.active_filter == RoomListFilter::Invites {
        recompute_room_list_projection(state);
    }
    vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
}

pub(crate) fn handle_navigation_loaded(
    state: &mut AppState,
    navigation: NavigationState,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    let previous_active_space_id = state.navigation.active_space_id.clone();
    state.navigation = normalize_navigation_state(navigation);
    let space_changed = previous_active_space_id != state.navigation.active_space_id;
    let space_members_changed = space_changed
        && super::space_members::handle_selected(state, state.navigation.active_space_id.clone());
    let space_children_changed = space_changed
        && super::space_children::handle_selected(state, state.navigation.active_space_id.clone());
    recompute_room_list_projection(state);
    let mut effects = vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)];
    if space_members_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::SpaceMembersChanged));
    }
    if space_children_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::SpaceChildrenChanged));
    }
    // The live room list may have arrived first.
    effects.extend(seed_legacy_space_order(state));
    effects
}

pub(crate) fn handle_navigation_preference_updated(
    state: &mut AppState,
    update: crate::state::NavigationPreferenceUpdate,
) -> Vec<AppEffect> {
    if !is_session_ready(state) || !state.navigation.apply_preference_update(update) {
        return Vec::new();
    }
    vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
}

pub(crate) fn handle_timeline_scroll_anchor_updated(
    state: &mut AppState,
    room_id: String,
    anchor: crate::state::TimelineScrollAnchor,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    let should_update = state.navigation.room_scroll_anchors.get(&room_id) != Some(&anchor);
    if !should_update {
        return Vec::new();
    }

    state.navigation.room_scroll_anchors.insert(room_id, anchor);
    prune_room_scroll_anchors(&mut state.navigation.room_scroll_anchors);
    Vec::new()
}

/// #161: enter event-anchored main-pane mode. Guarded: session must be ready
/// and `room_id` must be the active, known room. The main pane then renders the
/// event-focused timeline (core routes the `TimelineKind::Focused` subscription;
/// this reducer only owns the mode state).
pub(crate) fn handle_enter_anchored_timeline(
    state: &mut AppState,
    room_id: String,
    event_id: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    if state.navigation.active_room_id.as_deref() != Some(room_id.as_str()) {
        return Vec::new();
    }
    if !state.rooms.iter().any(|room| room.room_id == room_id) {
        return Vec::new();
    }

    let anchor = crate::state::MainTimelineAnchor { event_id };
    if state.navigation.main_timeline_anchor.as_ref() == Some(&anchor) {
        return Vec::new();
    }
    state.navigation.main_timeline_anchor = Some(anchor);
    Vec::new()
}

/// #161: return the main pane to the live timeline (live-edge control). Guarded:
/// session ready and `room_id` is the active room. No-op when already live.
pub(crate) fn handle_return_main_timeline_to_live(
    state: &mut AppState,
    room_id: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    if state.navigation.active_room_id.as_deref() != Some(room_id.as_str()) {
        return Vec::new();
    }
    let event_navigation_active = !matches!(
        state.navigation.event_navigation,
        EventNavigationState::Idle
    );
    if state.navigation.main_timeline_anchor.is_none() && !event_navigation_active {
        return Vec::new();
    }
    state.navigation.main_timeline_anchor = None;
    state.navigation.event_navigation = EventNavigationState::Idle;
    Vec::new()
}

pub(crate) fn handle_event_navigation_started(
    state: &mut AppState,
    source: EventNavigationSource,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    let generation = state
        .navigation
        .event_navigation
        .generation()
        .saturating_add(1);
    state.navigation.event_navigation = EventNavigationState::Opening { generation, source };
    Vec::new()
}

pub(crate) fn handle_event_navigation_anchored(
    state: &mut AppState,
    generation: u64,
) -> Vec<AppEffect> {
    let Some(source) = event_navigation_opening_source(state, generation) else {
        return Vec::new();
    };
    state.navigation.event_navigation = EventNavigationState::Anchored { generation, source };
    Vec::new()
}

pub(crate) fn handle_event_navigation_live_fallback(
    state: &mut AppState,
    generation: u64,
) -> Vec<AppEffect> {
    let Some(source) = event_navigation_opening_source(state, generation) else {
        return Vec::new();
    };
    state.navigation.event_navigation = EventNavigationState::LiveFallback { generation, source };
    Vec::new()
}

/// #1981: settle the current navigation on a row the live room timeline
/// already shows. Only a live main pane has that row on screen.
pub(crate) fn handle_event_navigation_in_place(
    state: &mut AppState,
    generation: u64,
    event_id: String,
) -> Vec<AppEffect> {
    let Some(source) = event_navigation_opening_source(state, generation) else {
        return Vec::new();
    };
    if state.navigation.main_timeline_anchor.is_some() {
        return Vec::new();
    }
    state.navigation.event_navigation = EventNavigationState::InPlace {
        generation,
        source,
        event_id,
    };
    Vec::new()
}

pub(crate) fn handle_event_navigation_failed(
    state: &mut AppState,
    generation: u64,
    kind: EventNavigationFailureKind,
) -> Vec<AppEffect> {
    let Some(source) = event_navigation_opening_source(state, generation) else {
        return Vec::new();
    };
    state.navigation.event_navigation = EventNavigationState::Failed {
        generation,
        source,
        failure_kind: kind,
    };
    Vec::new()
}

pub(crate) fn handle_event_navigation_cleared(state: &mut AppState) -> Vec<AppEffect> {
    state.navigation.event_navigation = EventNavigationState::Idle;
    Vec::new()
}

pub(crate) fn handle_event_navigation_failure_dismissed(state: &mut AppState) -> Vec<AppEffect> {
    if !matches!(
        state.navigation.event_navigation,
        EventNavigationState::Failed { .. }
    ) {
        return Vec::new();
    }
    state.navigation.event_navigation = EventNavigationState::Idle;
    Vec::new()
}

fn event_navigation_opening_source(
    state: &AppState,
    generation: u64,
) -> Option<EventNavigationSource> {
    match state.navigation.event_navigation {
        EventNavigationState::Opening {
            generation: current,
            source,
        } if current == generation => Some(source),
        _ => None,
    }
}

fn preserve_known_avatar_thumbnails(
    state: &AppState,
    next_invites: &mut [crate::state::InvitePreview],
) {
    let known_thumbnails = collect_known_avatar_thumbnails(state, true);

    for invite in next_invites {
        preserve_avatar_thumbnail(&known_thumbnails, &mut invite.avatar);
    }
}

fn normalize_navigation_state(mut navigation: NavigationState) -> NavigationState {
    prune_room_scroll_anchors(&mut navigation.room_scroll_anchors);
    navigation.event_navigation = EventNavigationState::Idle;
    navigation
}

fn prune_room_scroll_anchors(
    room_scroll_anchors: &mut std::collections::BTreeMap<
        String,
        crate::state::TimelineScrollAnchor,
    >,
) {
    if room_scroll_anchors.len() <= MAX_ROOM_SCROLL_ANCHORS {
        return;
    }

    let mut ordered_room_ids: Vec<(String, u64)> = room_scroll_anchors
        .iter()
        .map(|(room_id, anchor)| (room_id.clone(), anchor.updated_at_ms))
        .collect();
    ordered_room_ids.sort_by(
        |(left_room_id, left_updated_at_ms), (right_room_id, right_updated_at_ms)| {
            left_updated_at_ms
                .cmp(right_updated_at_ms)
                .then_with(|| left_room_id.cmp(right_room_id))
        },
    );
    let overflow = room_scroll_anchors
        .len()
        .saturating_sub(MAX_ROOM_SCROLL_ANCHORS);

    for (room_id, _) in ordered_room_ids.into_iter().take(overflow) {
        room_scroll_anchors.remove(&room_id);
    }
}

fn close_current_room_search_for_room_change(
    state: &mut AppState,
    next_room_id: Option<&str>,
    effects: &mut Vec<AppEffect>,
) {
    let should_close = match &state.search {
        SearchState::Editing { scope, .. }
        | SearchState::TooShort { scope, .. }
        | SearchState::Searching { scope, .. }
        | SearchState::Results { scope, .. }
        | SearchState::Failed { scope, .. } => match scope {
            SearchScope::CurrentRoom { room_id } => next_room_id != Some(room_id.as_str()),
            SearchScope::CurrentSpace { .. } | SearchScope::AllRooms => false,
        },
        SearchState::Closed => false,
    };

    if should_close {
        state.search_request_connection_id = None;
        state.search = SearchState::Closed;
        effects.push(AppEffect::EmitUiEvent(UiEvent::SearchChanged));
    }
}

/// Which room a Space selection opens (#1850).
#[derive(Clone, Copy, PartialEq, Eq)]
enum SpaceRoomChoice {
    /// `SelectSpace`: the Space's remembered selection or its first room.
    Preferred,
    /// `SelectSpaceWithoutRoom`: the Space is shown with no room open.
    NoRoom,
}

pub(crate) fn handle_select_space(
    state: &mut AppState,
    space_id: Option<String>,
) -> Vec<AppEffect> {
    select_space(state, space_id, SpaceRoomChoice::Preferred)
}

/// #1850: the cancel-restore path puts back a prior Space that had no open
/// room. Setting the Space and clearing the room in one action keeps the
/// displaced navigation's room out of every published projection.
pub(crate) fn handle_select_space_without_room(
    state: &mut AppState,
    space_id: String,
) -> Vec<AppEffect> {
    select_space(state, Some(space_id), SpaceRoomChoice::NoRoom)
}

/// #1850/#1879: put back the room-list filter and per-Space selection memory
/// displaced by a cancelled event navigation. When the room list is live
/// (authoritative), restored memory is pruned against the current Spaces and
/// rooms so a room or Space that departed while the navigation was pending is
/// not resurrected.
pub(crate) fn handle_restore_prior_navigation_snapshot(
    state: &mut AppState,
    active_filter: RoomListFilter,
    last_selection_by_space_id: std::collections::BTreeMap<
        String,
        crate::state::SpaceNavigationSelection,
    >,
    last_room_by_space_id: std::collections::BTreeMap<String, String>,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    let previous_filter = state.room_list.active_filter;
    let previous_selections = state.navigation.last_selection_by_space_id.clone();
    let previous_legacy = state.navigation.last_room_by_space_id.clone();

    state.navigation.last_selection_by_space_id = last_selection_by_space_id;
    state.navigation.last_room_by_space_id = last_room_by_space_id;
    let live = matches!(
        state.room_list.readiness,
        RoomListReadiness::Ready {
            source: RoomListSource::Live,
            ..
        }
    );
    super::retain_navigation_room_memory(state, live);
    state.room_list.active_filter = active_filter;

    let filter_changed = state.room_list.active_filter != previous_filter;
    let memory_changed = state.navigation.last_selection_by_space_id != previous_selections
        || state.navigation.last_room_by_space_id != previous_legacy;
    if !filter_changed && !memory_changed {
        return Vec::new();
    }
    if filter_changed {
        recompute_room_list_projection(state);
        vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
    } else {
        Vec::new()
    }
}

fn select_space(
    state: &mut AppState,
    space_id: Option<String>,
    room_choice: SpaceRoomChoice,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    // #1160: a Home/Space selection always closes the scoped scheduled-sends
    // panel, including the no-room-change and Home-with-no-previous-room paths
    // where the threads helpers below are skipped.
    state.scheduled_sends_list = ScheduledSendsListState::Closed;

    remember_active_room_for_current_space(state);
    let previous_room_id = state.navigation.active_room_id.clone();
    state.navigation.active_space_id =
        space_id.filter(|space_id| state.spaces.iter().any(|space| space.space_id == *space_id));
    let selected_space_id = state.navigation.active_space_id.clone();
    // #445: restore the surface this Space was last on BEFORE projecting its room
    // list, so the projection is computed for the surface the user left rather
    // than whatever surface the previous Space happened to be showing. Only an
    // actual remembered entry may move the filter; a Space with no memory leaves
    // the current filter alone.
    let restored_selection = selected_space_id.as_deref().map(|space_id| {
        let remembered = state
            .navigation
            .last_selection_by_space_id
            .contains_key(space_id);
        (preferred_selection_in_space(state, space_id), remembered)
    });
    if let Some((selection, true)) = restored_selection.as_ref() {
        state.room_list.active_filter = match selection.surface {
            SpaceConversationSurface::Dms => RoomListFilter::People,
            SpaceConversationSurface::Rooms => RoomListFilter::Rooms,
        };
    }
    let space_members_changed =
        super::space_members::handle_selected(state, selected_space_id.clone());
    // Issue #961: the new Space's advertised children are not the previous
    // Space's. Clearing here also bumps the generation the frontend must quote
    // when it asks for them.
    let space_children_changed = super::space_children::handle_selected(state, selected_space_id);
    recompute_room_list_projection(state);
    if state.navigation.active_space_id.is_none() {
        let mut effects = vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)];
        if space_members_changed {
            effects.push(AppEffect::EmitUiEvent(UiEvent::SpaceMembersChanged));
        }
        if space_children_changed {
            effects.push(AppEffect::EmitUiEvent(UiEvent::SpaceChildrenChanged));
        }
        close_current_room_search_for_room_change(state, None, &mut effects);
        // #1366: selecting Home clears the open conversation, so no section
        // stays revealed for a conversation that is no longer open.
        clear_revealed_sidebar_section(state);
        if let Some(previous_room_id) = previous_room_id {
            clear_active_room_for_navigation(state, &mut effects, previous_room_id);
        }
        return effects;
    }
    let target_room_id = match room_choice {
        SpaceRoomChoice::Preferred => {
            restored_selection.and_then(|(selection, _)| selection.room_id)
        }
        SpaceRoomChoice::NoRoom => None,
    };
    let mut effects = vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)];
    if space_members_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::SpaceMembersChanged));
    }
    if space_children_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::SpaceChildrenChanged));
    }
    if target_room_id != state.navigation.active_room_id {
        match target_room_id {
            Some(room_id) => {
                close_current_room_search_for_room_change(
                    state,
                    Some(room_id.as_str()),
                    &mut effects,
                );
                select_active_room_for_navigation(state, &mut effects, room_id);
            }
            None => {
                close_current_room_search_for_room_change(state, None, &mut effects);
                if let Some(previous_room_id) = previous_room_id {
                    clear_active_room_for_navigation(state, &mut effects, previous_room_id);
                }
            }
        }
    }
    match state.navigation.active_room_id.clone() {
        Some(room_id) => reveal_sidebar_section_for_room(state, &room_id),
        None => clear_revealed_sidebar_section(state),
    }
    remember_active_room_for_current_space(state);
    effects
}

pub(crate) fn handle_reorder_spaces(
    state: &mut AppState,
    space_ids: Vec<String>,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    let Some(writes) = crate::plan_space_order_writes(&state.spaces, &space_ids) else {
        return Vec::new();
    };
    show_and_write_space_orders(state, writes)
}

pub(crate) fn handle_space_order_write_failed(
    state: &mut AppState,
    space_id: String,
    order: String,
) -> Vec<AppEffect> {
    if crate::space_order::fail_space_order_write(
        &mut state.space_order_echoes,
        &mut state.spaces,
        &space_id,
        &order,
    ) {
        vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
    } else {
        Vec::new()
    }
}

/// Carries a pre-`m.space_order` local order into the account once, after a
/// live authoritative room list and the navigation store are both present.
/// The legacy order is dropped either way, so it is never seeded twice.
pub(crate) fn seed_legacy_space_order(state: &mut AppState) -> Vec<AppEffect> {
    let live = matches!(
        state.room_list.readiness,
        RoomListReadiness::Ready {
            source: RoomListSource::Live,
            ..
        }
    );
    if !is_session_ready(state)
        || !live
        || state.spaces.is_empty()
        || state.navigation.legacy_space_order.is_empty()
    {
        return Vec::new();
    }
    let legacy_order = std::mem::take(&mut state.navigation.legacy_space_order);
    let writes = crate::space_order::legacy_space_order_writes(&state.spaces, &legacy_order);
    show_and_write_space_orders(state, writes)
}

fn show_and_write_space_orders(
    state: &mut AppState,
    writes: Vec<crate::SpaceOrderWrite>,
) -> Vec<AppEffect> {
    if !crate::space_order::apply_space_order_writes(
        &mut state.space_order_echoes,
        &mut state.spaces,
        &writes,
    ) {
        return Vec::new();
    }
    vec![
        AppEffect::EmitUiEvent(UiEvent::RoomListChanged),
        AppEffect::WriteSpaceOrders { writes },
    ]
}

pub(crate) fn handle_select_room(state: &mut AppState, room_id: String) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    let Some(selected_room) = state
        .rooms
        .iter()
        .find(|room| room.room_id == room_id)
        .cloned()
    else {
        return Vec::new();
    };

    // #1160: a room selection always closes the scoped scheduled-sends panel,
    // including a same-room selection that returns below without changing the
    // timeline.
    state.scheduled_sends_list = ScheduledSendsListState::Closed;

    remember_active_room_for_current_space(state);
    let previous_active_space_id = state.navigation.active_space_id.clone();
    if !selected_room.is_dm {
        let active_space_contains_selected_room = state
            .navigation
            .active_space_id
            .as_ref()
            .is_some_and(|space_id| selected_room.parent_space_ids.contains(space_id));
        if !active_space_contains_selected_room {
            // #1589: only a joined Space is a scope the sidebar can render, so a
            // room that also names a Space this account is not in still opens
            // under a Space whose list shows it.
            state.navigation.active_space_id = selected_room
                .parent_space_ids
                .iter()
                .find(|space_id| {
                    state
                        .spaces
                        .iter()
                        .any(|space| &space.space_id == *space_id)
                })
                .cloned();
        }
    }
    let mut effects = Vec::new();
    if previous_active_space_id != state.navigation.active_space_id {
        let space_members_changed =
            super::space_members::handle_selected(state, state.navigation.active_space_id.clone());
        let space_children_changed =
            super::space_children::handle_selected(state, state.navigation.active_space_id.clone());
        recompute_room_list_projection(state);
        effects.push(AppEffect::EmitUiEvent(UiEvent::RoomListChanged));
        if space_members_changed {
            effects.push(AppEffect::EmitUiEvent(UiEvent::SpaceMembersChanged));
        }
        if space_children_changed {
            effects.push(AppEffect::EmitUiEvent(UiEvent::SpaceChildrenChanged));
        }
    }
    close_current_room_search_for_room_change(state, Some(room_id.as_str()), &mut effects);
    if state.navigation.active_room_id.as_deref() == Some(room_id.as_str())
        && state.timeline.room_id.as_deref() == Some(room_id.as_str())
    {
        // #1366: re-selecting the open conversation still reveals its section,
        // so a notification for the room already on screen shows its row.
        reveal_sidebar_section_for_room(state, &room_id);
        remember_active_room_for_current_space(state);
        return effects;
    }
    reveal_sidebar_section_for_room(state, &room_id);
    select_active_room_for_navigation(state, &mut effects, room_id);
    remember_active_room_for_current_space(state);
    effects
}
