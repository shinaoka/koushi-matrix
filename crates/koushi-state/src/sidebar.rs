use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::state::{
    AppState, AvatarImage, InvitePreview, RestrictedConditions, RoomAccessCondition,
    RoomCollection, RoomJoinRule, RoomListSort, RoomNotificationMode, RoomNotificationSettings,
    RoomSummary, RoomTags, SharedMap, SidebarScopeSettings, SidebarSectionKind,
    SidebarSectionReveal, SpaceChildMembership, SpaceChildSummary, SpaceChildrenState,
    SpaceLocalPresentations, SpaceSummary, compare_conversation_activity,
    room_activity_unread_count, room_attention_projection, sidebar_scope_key,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SidebarModel {
    pub active_space_id: Option<String>,
    pub account_home: AccountHomeItem,
    pub space_rail: Vec<SpaceRailItem>,
    pub space_rooms: Vec<RoomListItem>,
    #[serde(default)]
    pub not_joined_space_rooms: Vec<RoomListItem>,
    pub global_dms: Vec<RoomListItem>,
    pub space_unread_count: u64,
    pub dm_unread_count: u64,
    pub space_highlight_count: u64,
    pub dm_highlight_count: u64,
    #[serde(default)]
    pub rooms_sort: RoomListSort,
    #[serde(default)]
    pub dms_sort: RoomListSort,
    #[serde(default)]
    pub rooms_collapsed: bool,
    #[serde(default)]
    pub dms_collapsed: bool,
    #[serde(default)]
    pub low_priority_collapsed: bool,
    pub sections: SidebarSections,
    /// #1363/#1366: the Rust-owned row bound of every bounded section of the
    /// active scope. The `sections` lists stay complete so the renderer can
    /// text-filter them; these counts decide how many rows the bound shows.
    #[serde(default)]
    pub section_bounds: SidebarSectionBounds,
    /// The active Space's add-existing-room rows (#1007); `None` at Home.
    #[serde(default)]
    pub space_add_rooms: Option<crate::space_add_rooms::SpaceAddRoomsModel>,
    /// Initial choices of the create-room dialog for the active scope (#1023).
    #[serde(default)]
    pub create_room_defaults: crate::room_address::CreateRoomDefaults,
}

/// #1363/#1366: the default number of conversations a sidebar section shows
/// before the user expands it. The bound is a Rust-owned projection value; the
/// renderer never computes it and only bypasses it for its search filter.
pub const SIDEBAR_SECTION_DEFAULT_VISIBLE_COUNT: usize = 5;

/// #1363/#1366: the projected row bound of one visible sidebar section.
///
/// `total_count` always reports the whole section, so the section header and its
/// unread badge keep reporting the full section however many rows the bound
/// shows. `expanded` is the user's persisted preference and nothing else: a fold
/// lands even when the open conversation is one of the rows the bound hides
/// (#1939). The open conversation's row stays on screen through
/// `pinned_row_index` instead of holding the whole section open.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SidebarSectionBound {
    /// The rows the bound shows while it applies
    /// ([`SIDEBAR_SECTION_DEFAULT_VISIBLE_COUNT`]).
    pub visible_limit: usize,
    /// Every row the section holds, in its Rust-owned order.
    pub total_count: usize,
    /// The bounded rows the renderer shows before the pinned row: at most
    /// `visible_limit`, or all of them while `expanded`.
    pub visible_count: usize,
    /// `total_count - visible_count - pinned rows`: the count a bound control
    /// names.
    pub hidden_count: usize,
    /// The persisted expansion state the renderer shows.
    pub expanded: bool,
    /// The open conversation's row when the bound would otherwise hide it: the
    /// renderer shows that one row below the bounded rows, so folding lands and
    /// the conversation the user is reading keeps its name on screen. `None`
    /// while `expanded`, while the open conversation is inside the bound, and
    /// while no conversation is open in this section.
    pub pinned_row_index: Option<usize>,
    /// Whether the renderer offers the bound control at all. A section whose
    /// rows are all visible with or without the pin has nothing to reveal and
    /// nothing to fold away.
    pub shows_expand_control: bool,
}

impl SidebarSectionBound {
    /// Project one section's bound.
    ///
    /// `active_room_index` is the open conversation's position in this section,
    /// or `None` when the open conversation is not in it. The open conversation
    /// is never hidden by the bound: a room outside the first
    /// [`SIDEBAR_SECTION_DEFAULT_VISIBLE_COUNT`] rows is pinned as one extra row,
    /// whatever reordering did to its position. Pinning rather than expanding is
    /// what makes the fold control honest: a press that asks for five rows gets
    /// five rows (#1939).
    pub fn project(
        total_count: usize,
        persisted_expanded: bool,
        active_room_index: Option<usize>,
    ) -> Self {
        let visible_limit = SIDEBAR_SECTION_DEFAULT_VISIBLE_COUNT;
        let expanded = persisted_expanded;
        let visible_count = if expanded {
            total_count
        } else {
            total_count.min(visible_limit)
        };
        let pinned_row_index = match active_room_index {
            // Only a folded bound needs the pin: `expanded` already shows every
            // row, and an index inside the bounded rows is visible as it is.
            Some(index) if !expanded && index >= visible_limit && index < total_count => {
                Some(index)
            }
            _ => None,
        };
        let pinned_rows = usize::from(pinned_row_index.is_some());
        let hidden_count = total_count - visible_count - pinned_rows;
        // Whether a control is worth offering is a property of the *folded*
        // bound, never of the state on screen (#1939): the pin follows the open
        // conversation whether or not the section is expanded, so a fold that
        // would leave every row visible (its five bounded rows plus that one
        // pinned row) offers no control that changes nothing.
        let would_pin =
            active_room_index.filter(|index| *index >= visible_limit && *index < total_count);
        let hidden_when_folded = total_count
            .saturating_sub(visible_limit)
            .saturating_sub(usize::from(would_pin.is_some()));
        Self {
            visible_limit,
            total_count,
            visible_count,
            hidden_count,
            expanded,
            pinned_row_index,
            shows_expand_control: hidden_when_folded > 0,
        }
    }
}

/// The bounded sections of one scope. `favourites` is a derived convenience
/// list and Not joined keeps its own behavior, so neither is bounded here.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SidebarSectionBounds {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rooms: Option<SidebarSectionBound>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dms: Option<SidebarSectionBound>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low_priority: Option<SidebarSectionBound>,
}

/// The projection inputs the row bound needs beyond the sections themselves.
#[derive(Clone, Copy, Default)]
pub struct SidebarSectionVisibility<'a> {
    /// The open conversation, which the bound must never hide.
    pub active_room_id: Option<&'a str>,
    /// The section a selection revealed in this session (#1366), if any.
    pub revealed: Option<&'a SidebarSectionReveal>,
}

/// The Rust-owned visible sidebar sections.
///
/// `rooms`, `people`, and `low_priority` are mutually exclusive over the
/// current Home/Space scope, so one conversation renders exactly once
/// (state-machine.md, "Sidebar Sections And Low Priority"). `favourites` is a
/// derived convenience list of favourite rooms that also appear in `rooms`; it
/// is not a separate visible section.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SidebarSections {
    pub favourites: Vec<RoomListItem>,
    pub rooms: Vec<RoomListItem>,
    pub people: Vec<RoomListItem>,
    pub low_priority: Vec<RoomListItem>,
    pub not_joined: Vec<RoomListItem>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AccountHomeItem {
    pub display_name: String,
    /// Unread messages only. Invites are counted separately so the accessible
    /// rail label can name them individually (#330).
    pub unread_count: u64,
    pub highlight_count: u64,
    /// Invites pending for the account. Invites are not room-scoped attention,
    /// so room notification settings do not silence them.
    #[serde(default)]
    pub invite_count: u64,
    /// What the Home rail badge shows: `unread_count + invite_count`. Owned here
    /// rather than summed in the webview, because rail badges render a value
    /// this projection produced.
    #[serde(default)]
    pub attention_count: u64,
    pub is_active: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SpaceRailItem {
    pub space_id: String,
    pub display_name: String,
    #[serde(default)]
    pub local_icon: Option<String>,
    pub avatar: Option<AvatarImage>,
    pub unread_count: u64,
    pub highlight_count: u64,
    pub is_active: bool,
    /// The Space's own authoritative access condition (#1166), from the same
    /// projected slice the room rows use. `None` means it has not been projected
    /// yet, never a guessed rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_join_rule: Option<RoomJoinRule>,
    /// Restricted-rule allow-condition facts; `None` when the rule is not
    /// restricted or has not been projected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_restricted_conditions: Option<RestrictedConditions>,
    /// Display labels of the rooms/Spaces a restricted rule names, resolved from
    /// the projected room list (#1166). An entry with no label is omitted rather
    /// than guessed at or exposed by id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub access_allowed_room_names: Vec<String>,
    /// The verified single-Space membership route (#1220): `Some(name)` only
    /// when the rule names exactly one distinct target, the target's create
    /// event proves it is a Space, and its name resolves. This is the one fact
    /// that lets the people-facing surface say the specific sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_space_members_route: Option<String>,
    /// The joined child rooms the Space-leave confirmation offers to leave
    /// with this Space.
    #[serde(default)]
    pub leave_candidates: Vec<crate::space_leave::SpaceLeaveCandidate>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoomListItem {
    pub room_id: String,
    /// Issue #961: the viewer's relationship to this room. Every item the
    /// joined room list produces is `Joined`; the not-joined lane is the only
    /// producer of anything else, so an older snapshot loads as joined.
    #[serde(default = "joined_membership")]
    pub membership: SpaceChildMembership,
    /// Whether this row offers a join. Always false for a joined room; the
    /// not-joined lane is the only producer of a true.
    #[serde(default)]
    pub can_join: bool,
    /// Issue #1410: a Space admin suggests this not-joined child to members.
    /// Only the not-joined lane produces a true.
    #[serde(default)]
    pub suggested: bool,
    /// The room's authoritative access condition (#1166), from its own
    /// `m.room.join_rules`. `None` means it has not been projected yet, never a
    /// guessed rule; it is independent of encryption, DM status, the viewer's
    /// membership and `can_join`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_join_rule: Option<RoomJoinRule>,
    /// Whether a restricted rule has a usable allow condition (#1166). `None`
    /// when the room's rule is not restricted or has not been projected, so a
    /// reader never claims anything it did not inspect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_restricted_conditions: Option<RestrictedConditions>,
    /// Display labels of the rooms/Spaces a restricted rule names, resolved from
    /// the projected room list (#1166). An entry with no label is omitted rather
    /// than guessed at or exposed by id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub access_allowed_room_names: Vec<String>,
    /// The verified single-Space membership route (#1220), or `None` for every
    /// other restricted shape. See [`SpaceRailItem::access_space_members_route`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_space_members_route: Option<String>,
    pub display_name: String,
    /// Mirrors `RoomSummary.display_label_placeholder` for `display_name`
    /// (#1050): the GUI renders it through the message catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name_placeholder: Option<crate::state::RoomNamePlaceholder>,
    pub avatar: Option<AvatarImage>,
    pub tags: RoomTags,
    pub unread_count: u64,
    pub highlight_count: u64,
    #[serde(default)]
    pub notification_count: u64,
    #[serde(default)]
    pub display_count: u64,
    #[serde(default)]
    pub main_unread_count: u64,
    #[serde(default)]
    pub thread_unread_count: u64,
    #[serde(default)]
    pub has_unread_content: bool,
    #[serde(default)]
    pub is_attention_highlighted: bool,
    #[serde(default)]
    pub has_unread_mention: bool,
    #[serde(default)]
    pub is_muted: bool,
}

/// Compose the sidebar from room/space facts alone.
///
/// Reports no pending invites, because a caller with only rooms and spaces does
/// not know about them. Callers that own `AppState` use
/// [`compose_sidebar_with_account_facts`].
pub fn compose_sidebar(
    active_space_id: Option<&str>,
    spaces: &[SpaceSummary],
    rooms: &(impl RoomCollection + ?Sized),
) -> SidebarModel {
    compose_sidebar_with_account_facts(active_space_id, spaces, rooms, &HashMap::new(), 0)
}

pub fn compose_sidebar_with_account_facts(
    active_space_id: Option<&str>,
    spaces: &[SpaceSummary],
    rooms: &(impl RoomCollection + ?Sized),
    room_notification_settings: &HashMap<String, RoomNotificationSettings>,
    pending_invite_count: u64,
) -> SidebarModel {
    compose_sidebar_with_preferences(
        active_space_id,
        spaces,
        rooms,
        room_notification_settings,
        pending_invite_count,
        RoomListSort::Activity,
        RoomListSort::Activity,
        SidebarScopeSettings::default(),
        &SpaceLocalPresentations::default(),
        &SpaceChildrenState::default(),
        &[],
        // No projected access conditions without room-list state (#1166), and no
        // open-room or selection-reveal facts without navigation state.
        &SharedMap::default(),
        SidebarSectionVisibility::default(),
    )
}

pub fn compose_sidebar_for_state(state: &AppState) -> SidebarModel {
    let scope = state.settings.values.sidebar.scope(
        state.navigation.active_space_id.as_deref(),
        state.settings.values.room_list_sort,
    );
    let mut sidebar = compose_sidebar_with_preferences(
        state.navigation.active_space_id.as_deref(),
        &state.spaces,
        &state.rooms,
        &state.room_notification_settings,
        state.invites.len() as u64,
        scope.rooms.sort,
        scope.dms.sort,
        scope,
        &state.navigation.space_local_presentations,
        &state.space_children,
        &state.invites,
        &state.room_access,
        SidebarSectionVisibility {
            active_room_id: state.navigation.active_room_id.as_deref(),
            revealed: state.navigation.revealed_sidebar_section.as_ref(),
        },
    );
    sidebar.space_add_rooms = crate::space_add_rooms::space_add_rooms_for_state(state);
    sidebar.create_room_defaults = crate::room_address::create_room_defaults_for_state(state);
    sidebar
}

#[expect(
    clippy::too_many_arguments,
    reason = "pre-existing internal signature; grouping its inputs is a separate refactor"
)]
fn compose_sidebar_with_preferences(
    active_space_id: Option<&str>,
    spaces: &[SpaceSummary],
    rooms: &(impl RoomCollection + ?Sized),
    room_notification_settings: &HashMap<String, RoomNotificationSettings>,
    pending_invite_count: u64,
    rooms_sort: RoomListSort,
    dms_sort: RoomListSort,
    section_settings: SidebarScopeSettings,
    local_presentations: &SpaceLocalPresentations,
    space_children: &SpaceChildrenState,
    invites: &[InvitePreview],
    // #1166: the projected per-room access conditions; empty means not yet known.
    room_access: &SharedMap<String, RoomAccessCondition>,
    visibility: SidebarSectionVisibility<'_>,
) -> SidebarModel {
    let rooms_by_id: HashMap<&str, &RoomSummary> = rooms
        .room_iter()
        .map(|room| (room.room_id.as_str(), room))
        .collect();
    // #1166: restricted-rule entries are resolved to the labels this projection
    // already carries; an id without a label here is omitted, never guessed at.
    let access_names_by_room: HashMap<&str, &str> = rooms
        .room_iter()
        .map(|room| (room.room_id.as_str(), room.display_label.as_str()))
        .chain(
            spaces
                .iter()
                .map(|space| (space.space_id.as_str(), space.display_name.as_str())),
        )
        .collect();

    let space_rail = spaces
        .iter()
        .map(|space| {
            let local = local_presentations.0.get(&space.space_id);
            let (access_allowed_room_names, access_space_members_route) =
                access_allow_names(room_access.get(&space.space_id), &access_names_by_room);
            SpaceRailItem {
                space_id: space.space_id.clone(),
                display_name: local
                    .and_then(|presentation| presentation.name.as_ref())
                    .cloned()
                    .unwrap_or_else(|| space.display_name.clone()),
                local_icon: local.and_then(|presentation| presentation.icon.clone()),
                avatar: space.avatar.clone(),
                unread_count: space_unread_count(space, &rooms_by_id, room_notification_settings),
                highlight_count: space_highlight_count(
                    space,
                    &rooms_by_id,
                    room_notification_settings,
                ),
                is_active: active_space_id == Some(space.space_id.as_str()),
                access_join_rule: room_access
                    .get(&space.space_id)
                    .and_then(|condition| condition.join_rule),
                access_restricted_conditions: room_access
                    .get(&space.space_id)
                    .and_then(|condition| condition.restricted),
                access_allowed_room_names,
                access_space_members_route,
                leave_candidates: crate::space_leave::space_leave_candidates(
                    space,
                    spaces,
                    &rooms_by_id,
                ),
            }
        })
        .collect();

    let account_attention =
        account_attention_summary(rooms, room_notification_settings, pending_invite_count);
    let account_home = AccountHomeItem {
        display_name: "Home".to_owned(),
        unread_count: account_attention.unread_count,
        highlight_count: account_attention.highlight_count,
        invite_count: account_attention.invite_count,
        attention_count: account_attention.attention_count,
        is_active: active_space_id.is_none(),
    };

    let mut space_room_summaries: Vec<&RoomSummary> = active_space_id
        .and_then(|space_id| spaces.iter().find(|space| space.space_id == space_id))
        .map(|space| {
            space
                .child_room_ids
                .iter()
                .filter_map(|room_id| rooms_by_id.get(room_id.as_str()).copied())
                .filter(|room| !room.is_dm)
                .collect()
        })
        .unwrap_or_else(|| {
            rooms
                .room_iter()
                .filter(|room| !room.is_dm && room_listed_at_home(room, spaces))
                .collect()
        });
    sort_room_summaries(
        &mut space_room_summaries,
        rooms_sort,
        room_notification_settings,
    );
    let space_rooms: Vec<_> = space_room_summaries
        .iter()
        .map(|room| {
            room_list_item(
                room,
                room_notification_settings,
                room_access,
                &access_names_by_room,
            )
        })
        .collect();

    // Issue #961: the Space's advertised children the account is not in. The
    // joined room list stays authoritative: a child that is already a joined
    // room belongs to the lanes above, whatever a `/hierarchy` response that
    // crossed a join says, and a pending invitation is reported as invited
    // from the account's own invite list rather than from the server summary.
    let invited_room_ids: HashSet<&str> = invites
        .iter()
        .map(|invite| invite.room_id.as_str())
        .collect();
    let joined_space_ids: HashSet<&str> =
        spaces.iter().map(|space| space.space_id.as_str()).collect();
    let mut not_joined_children: Vec<&SpaceChildSummary> = active_space_id
        .map(|space_id| space_children.children_for(space_id))
        .unwrap_or_default()
        .iter()
        // Absence from the joined room list is what decides, not the cached
        // `/hierarchy` membership: a room the user just left is gone from
        // `rooms` long before the next hierarchy fetch would say so, and it
        // must reappear here rather than vanish from the Space entirely.
        .filter(|child| !rooms_by_id.contains_key(child.room_id.as_str()))
        // #1559: a joined Space is never in the joined room list; it lives in
        // `spaces` (and on the Space rail), so a joined sub-space is joined too.
        .filter(|child| !joined_space_ids.contains(child.room_id.as_str()))
        // The hierarchy can contain stale children after every member has
        // left. Keep actionable invitations/knocks and opaque private rooms,
        // but do not expose a described room with no joined members.
        .filter(|child| space_child_is_visible(child, &invited_room_ids))
        // Keep advertised children visible even when the hierarchy endpoint
        // could not describe them. Encrypted/private rooms can legitimately
        // arrive as `Unknown`; hiding them makes a real Space child disappear.
        .collect();
    // #1410: suggested rooms lead the lane, then the name order.
    not_joined_children.sort_by(|left, right| {
        right
            .suggested
            .cmp(&left.suggested)
            .then_with(|| {
                left.display_name
                    .to_lowercase()
                    .cmp(&right.display_name.to_lowercase())
            })
            .then_with(|| left.room_id.cmp(&right.room_id))
    });
    let not_joined_space_rooms: Vec<RoomListItem> = not_joined_children
        .into_iter()
        .map(|child| not_joined_room_list_item(child, &invited_room_ids))
        .collect();

    let mut global_dm_summaries: Vec<&RoomSummary> = rooms
        .room_iter()
        .filter(|room| {
            room.is_dm
                && (active_space_id.is_none()
                    || room
                        .dm_space_ids
                        .iter()
                        .any(|space_id| Some(space_id.as_str()) == active_space_id))
        })
        .collect();
    sort_room_summaries(
        &mut global_dm_summaries,
        dms_sort,
        room_notification_settings,
    );
    let global_dms: Vec<_> = global_dm_summaries
        .iter()
        .map(|room| {
            room_list_item(
                room,
                room_notification_settings,
                room_access,
                &access_names_by_room,
            )
        })
        .collect();
    // Low priority spans both scope lists and is shown once, in the Rooms
    // order, so a low-priority DM and room interleave by the same comparator.
    let mut low_priority_summaries: Vec<&RoomSummary> = space_room_summaries
        .iter()
        .chain(global_dm_summaries.iter())
        .copied()
        .filter(|room| room.tags.low_priority.is_some())
        .collect();
    sort_room_summaries(
        &mut low_priority_summaries,
        rooms_sort,
        room_notification_settings,
    );

    let sections = SidebarSections {
        favourites: space_rooms
            .iter()
            .filter(|room| room.tags.favourite.is_some() && room.tags.low_priority.is_none())
            .cloned()
            .collect(),
        rooms: space_rooms
            .iter()
            .filter(|room| room.tags.low_priority.is_none())
            .cloned()
            .collect(),
        people: global_dms
            .iter()
            .filter(|room| room.tags.low_priority.is_none())
            .cloned()
            .collect(),
        low_priority: low_priority_summaries
            .into_iter()
            .map(|room| {
                room_list_item(
                    room,
                    room_notification_settings,
                    room_access,
                    &access_names_by_room,
                )
            })
            .collect(),
        not_joined: not_joined_space_rooms.clone(),
    };

    // #1366: a selection reveals the section that its persisted collapse would
    // hide, so a notification or permalink entry still shows the selected row.
    // The reveal applies only while the open conversation is in that section and
    // only in the scope it was recorded for, so a stale reveal can never keep an
    // unrelated section open. The user's own collapse choice for the same scope
    // and section clears it; the bound toggle leaves the reveal alone.
    let scope_key = sidebar_scope_key(active_space_id);
    let section_revealed = |section: SidebarSectionKind, rooms: &[RoomListItem]| {
        visibility.revealed.is_some_and(|reveal| {
            reveal.scope == scope_key
                && reveal.section == section
                && active_room_position(rooms, visibility.active_room_id).is_some()
        })
    };
    let section_bounds = SidebarSectionBounds {
        rooms: Some(SidebarSectionBound::project(
            sections.rooms.len(),
            section_settings.rooms.expanded,
            active_room_position(&sections.rooms, visibility.active_room_id),
        )),
        dms: Some(SidebarSectionBound::project(
            sections.people.len(),
            section_settings.dms.expanded,
            active_room_position(&sections.people, visibility.active_room_id),
        )),
        low_priority: Some(SidebarSectionBound::project(
            sections.low_priority.len(),
            section_settings.low_priority.unwrap_or_default().expanded,
            active_room_position(&sections.low_priority, visibility.active_room_id),
        )),
    };

    SidebarModel {
        active_space_id: active_space_id.map(str::to_owned),
        account_home,
        space_unread_count: unread_count(&sections.rooms, room_notification_settings),
        dm_unread_count: unread_count(&sections.people, room_notification_settings),
        space_highlight_count: highlight_count(&sections.rooms, room_notification_settings),
        dm_highlight_count: highlight_count(&sections.people, room_notification_settings),
        rooms_sort,
        dms_sort,
        rooms_collapsed: section_settings.rooms.collapsed
            && !section_revealed(SidebarSectionKind::Rooms, &sections.rooms),
        dms_collapsed: section_settings.dms.collapsed
            && !section_revealed(SidebarSectionKind::Dms, &sections.people),
        low_priority_collapsed: section_settings.low_priority.unwrap_or_default().collapsed
            && !section_revealed(SidebarSectionKind::LowPriority, &sections.low_priority),
        sections,
        section_bounds,
        space_rail,
        space_rooms,
        not_joined_space_rooms,
        global_dms,
        space_add_rooms: None,
        create_room_defaults: Default::default(),
    }
}

/// The open conversation's position in one section, or `None` when it is not in
/// it. Position decides only whether the bound applies; the row order itself
/// stays the Rust-owned sort order.
fn active_room_position(rooms: &[RoomListItem], active_room_id: Option<&str>) -> Option<usize> {
    let active_room_id = active_room_id?;
    rooms.iter().position(|room| room.room_id == active_room_id)
}

/// #1589: with no active Space, a non-DM room is listed under every joined Space
/// whose `child_room_ids` — the list a Space scope renders — holds it, so Home
/// must not list it again. Home keeps every other room, so a room whose parent
/// Space this account has not joined stays reachable, and DMs stay in Home in
/// full.
pub(crate) fn room_listed_at_home(room: &RoomSummary, spaces: &[SpaceSummary]) -> bool {
    room.is_dm
        || !spaces
            .iter()
            .any(|space| space.child_room_ids.contains(&room.room_id))
}

fn sort_room_summaries(
    rooms: &mut Vec<&RoomSummary>,
    sort: RoomListSort,
    room_notification_settings: &HashMap<String, RoomNotificationSettings>,
) {
    rooms.sort_by(|left, right| match sort {
        RoomListSort::Activity => RoomSummary::compare_attention_activity(
            Some(*left),
            room_notification_settings
                .get(left.room_id.as_str())
                .map(|settings| settings.mode),
            Some(*right),
            room_notification_settings
                .get(right.room_id.as_str())
                .map(|settings| settings.mode),
        ),
        RoomListSort::RecentFirst => compare_conversation_activity(Some(*left), Some(*right)),
        RoomListSort::NormalLocale => left
            .display_label
            .to_lowercase()
            .cmp(&right.display_label.to_lowercase())
            .then_with(|| left.room_id.cmp(&right.room_id)),
    });
}

fn space_unread_count(
    space: &SpaceSummary,
    rooms_by_id: &HashMap<&str, &RoomSummary>,
    room_notification_settings: &HashMap<String, RoomNotificationSettings>,
) -> u64 {
    space
        .child_room_ids
        .iter()
        .filter_map(|room_id| rooms_by_id.get(room_id.as_str()).copied())
        .filter(|room| !room.is_dm)
        .filter(|room| contributes_attention(room, room_notification_settings))
        .map(room_activity_unread_count)
        .sum()
}

fn space_highlight_count(
    space: &SpaceSummary,
    rooms_by_id: &HashMap<&str, &RoomSummary>,
    room_notification_settings: &HashMap<String, RoomNotificationSettings>,
) -> u64 {
    space
        .child_room_ids
        .iter()
        .filter_map(|room_id| rooms_by_id.get(room_id.as_str()).copied())
        .filter(|room| !room.is_dm)
        .filter(|room| contributes_attention(room, room_notification_settings))
        .map(|room| room.highlight_count)
        .sum()
}

/// Issue #961: a room the account has not joined has no read state of its own,
/// so every attention field is zero and no tag can apply to it.
fn not_joined_room_list_item(
    child: &SpaceChildSummary,
    invited_room_ids: &HashSet<&str>,
) -> RoomListItem {
    // The account's own lists outrank the cached server summary in both
    // directions: an invitation it no longer holds is not an invitation, and a
    // room it is no longer in is not joined.
    let invited = invited_room_ids.contains(child.room_id.as_str());
    let membership = match (invited, child.membership) {
        (true, _) => SpaceChildMembership::Invited,
        (false, SpaceChildMembership::Joined | SpaceChildMembership::Invited) => {
            SpaceChildMembership::NotJoined
        }
        (false, membership) => membership,
    };
    RoomListItem {
        display_name_placeholder: child.display_name_placeholder.clone(),
        room_id: child.room_id.clone(),
        membership,
        // Accepting an invitation this account holds is always available; for
        // everything else the server's join rule decides.
        can_join: invited || child.can_join,
        suggested: child.suggested,
        // #1166: the not-joined lane projects no access condition yet.
        access_join_rule: None,
        access_restricted_conditions: None,
        access_allowed_room_names: Vec::new(),
        access_space_members_route: None,
        display_name: child.display_name.clone(),
        avatar: child.avatar.clone(),
        tags: RoomTags::default(),
        unread_count: 0,
        highlight_count: 0,
        notification_count: 0,
        display_count: 0,
        main_unread_count: 0,
        thread_unread_count: 0,
        has_unread_content: false,
        is_attention_highlighted: false,
        has_unread_mention: false,
        is_muted: false,
    }
}

fn joined_membership() -> SpaceChildMembership {
    SpaceChildMembership::Joined
}

fn space_child_is_visible(child: &SpaceChildSummary, invited_room_ids: &HashSet<&str>) -> bool {
    // The current invite list is authoritative even when the hierarchy only
    // reports the room as a generic non-joined child.
    if invited_room_ids.contains(child.room_id.as_str()) {
        return true;
    }
    match child.membership {
        SpaceChildMembership::Joined => true,
        SpaceChildMembership::Unknown => child.joined_members > 0,
        // The hierarchy can retain an old invited state after the invite was
        // withdrawn or accepted. Only the account's current invite list makes
        // that state actionable.
        SpaceChildMembership::Invited => invited_room_ids.contains(child.room_id.as_str()),
        SpaceChildMembership::Knocked => true,
        SpaceChildMembership::NotJoined
        | SpaceChildMembership::Left
        | SpaceChildMembership::Banned => child.joined_members > 0,
    }
}

fn room_list_item(
    room: &RoomSummary,
    room_notification_settings: &HashMap<String, RoomNotificationSettings>,
    room_access: &SharedMap<String, RoomAccessCondition>,
    access_names_by_room: &HashMap<&str, &str>,
) -> RoomListItem {
    let mode = room_notification_settings
        .get(&room.room_id)
        .map(|settings| settings.mode);
    let projection = room_attention_projection(room, mode);
    let (access_allowed_room_names, access_space_members_route) =
        access_allow_names(room_access.get(&room.room_id), access_names_by_room);
    RoomListItem {
        display_name_placeholder: room.display_label_placeholder.clone(),
        room_id: room.room_id.clone(),
        membership: SpaceChildMembership::Joined,
        can_join: false,
        suggested: false,
        access_join_rule: room_access
            .get(&room.room_id)
            .and_then(|condition| condition.join_rule),
        access_restricted_conditions: room_access
            .get(&room.room_id)
            .and_then(|condition| condition.restricted),
        access_allowed_room_names,
        access_space_members_route,
        display_name: room.display_label.clone(),
        avatar: room.avatar.clone(),
        tags: room.tags.clone(),
        unread_count: projection.unread_count,
        highlight_count: projection.highlight_count,
        notification_count: projection.notification_count,
        display_count: projection.display_count,
        main_unread_count: projection.main_unread_count,
        thread_unread_count: projection.thread_unread_count,
        has_unread_content: projection.has_unread_content,
        is_attention_highlighted: projection.is_attention_highlighted,
        has_unread_mention: projection.has_unread_mention,
        is_muted: projection.is_muted,
    }
}

/// Display labels for a restricted rule's named membership routes (#1166) and
/// the verified single-Space route (#1220).
///
/// Only ids this projection can name become text: an unknown, invisible or
/// id-shaped entry stays out rather than being guessed at or shown as a raw id.
/// The specific Space route additionally requires exactly one distinct target
/// whose create event proved it a Space, so an ordinary-room target, several
/// targets or an unknown type never claims it.
fn access_allow_names(
    condition: Option<&RoomAccessCondition>,
    names_by_room: &HashMap<&str, &str>,
) -> (Vec<String>, Option<String>) {
    let Some(condition) = condition else {
        return (Vec::new(), None);
    };
    let resolved = |target: &crate::state::RoomAllowTarget| -> Option<&str> {
        let name = *names_by_room.get(target.room_id.as_str())?;
        let name = name.trim();
        if name.is_empty() || name == target.room_id {
            None
        } else {
            Some(name)
        }
    };
    let names = condition
        .allow_targets
        .iter()
        .filter_map(|target| resolved(target).map(str::to_owned))
        .collect();
    let space_members_route = match condition.restricted {
        Some(RestrictedConditions::MembershipOnly) if condition.allow_targets.len() == 1 => {
            let target = &condition.allow_targets[0];
            (target.kind == crate::state::RoomAllowTargetKind::Space)
                .then(|| resolved(target).map(str::to_owned))
                .flatten()
        }
        _ => None,
    };
    (names, space_members_route)
}

fn unread_count(
    rooms: &[RoomListItem],
    room_notification_settings: &HashMap<String, RoomNotificationSettings>,
) -> u64 {
    rooms
        .iter()
        .filter(|room| !room_is_muted(&room.room_id, room_notification_settings))
        .map(|room| room.unread_count)
        .sum()
}

fn highlight_count(
    rooms: &[RoomListItem],
    room_notification_settings: &HashMap<String, RoomNotificationSettings>,
) -> u64 {
    rooms
        .iter()
        .filter(|room| !room_is_muted(&room.room_id, room_notification_settings))
        .map(|room| room.highlight_count)
        .sum()
}

/// Whether a room feeds the Home/Space/Rooms/DMs attention aggregates.
///
/// Muted and low-priority conversations keep their own raw counts but never
/// contribute to an aggregate badge (state-machine.md, "Sidebar Sections And
/// Low Priority"). The room's notification mode is not an aggregate exclusion:
/// a Mentions-only room keeps contributing its raw unread, exactly as before
/// #1219.
fn contributes_attention(
    room: &RoomSummary,
    room_notification_settings: &HashMap<String, RoomNotificationSettings>,
) -> bool {
    room.tags.low_priority.is_none() && !room_is_muted(&room.room_id, room_notification_settings)
}

/// One Rust-owned per-account attention policy (#1219).
///
/// The account tab conversation badge and that account's Home aggregate read
/// this same `unread_count`, so the two conversation counts cannot disagree.
/// `unread_count` is the sum of [`room_activity_unread_count`] over the rooms
/// that [`contributes_attention`]; pending invites are counted separately and
/// added into `attention_count` only for aggregate attention policy. The UI
/// renders invitations separately from unread conversations.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AccountAttentionSummary {
    pub unread_count: u64,
    pub highlight_count: u64,
    pub invite_count: u64,
    pub attention_count: u64,
}

pub fn account_attention_summary(
    rooms: &(impl RoomCollection + ?Sized),
    room_notification_settings: &HashMap<String, RoomNotificationSettings>,
    pending_invite_count: u64,
) -> AccountAttentionSummary {
    let mut summary = AccountAttentionSummary {
        invite_count: pending_invite_count,
        ..AccountAttentionSummary::default()
    };
    for room in rooms.room_iter() {
        if !contributes_attention(room, room_notification_settings) {
            continue;
        }
        summary.unread_count += room_activity_unread_count(room);
        summary.highlight_count += room.highlight_count;
    }
    summary.attention_count = summary.unread_count + summary.invite_count;
    summary
}

/// Per-account attention for one runtime, as the account-tab snapshot reads it.
pub fn account_attention_summary_for_state(state: &AppState) -> AccountAttentionSummary {
    account_attention_summary(
        &state.rooms,
        &state.room_notification_settings,
        state.invites.len() as u64,
    )
}

fn room_is_muted(
    room_id: &str,
    room_notification_settings: &HashMap<String, RoomNotificationSettings>,
) -> bool {
    room_notification_settings
        .get(room_id)
        .is_some_and(|settings| settings.mode == RoomNotificationMode::Mute)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn child(membership: SpaceChildMembership, joined_members: u64) -> SpaceChildSummary {
        SpaceChildSummary {
            room_id: "!room:example.invalid".to_owned(),
            display_name: "Room".to_owned(),
            display_name_placeholder: None,
            avatar: None,
            membership,
            topic: None,
            can_join: false,
            suggested: false,
            is_space: false,
            joined_members,
        }
    }

    #[test]
    fn sidebar_hides_empty_described_children_but_keeps_actionable_or_opaque_rooms() {
        let no_invites = HashSet::new();
        assert!(!space_child_is_visible(
            &child(SpaceChildMembership::NotJoined, 0),
            &no_invites
        ));
        assert!(!space_child_is_visible(
            &child(SpaceChildMembership::Left, 0),
            &no_invites
        ));
        assert!(space_child_is_visible(
            &child(SpaceChildMembership::NotJoined, 1),
            &no_invites
        ));
        assert!(!space_child_is_visible(
            &child(SpaceChildMembership::Invited, 0),
            &no_invites
        ));
        let mut current_invites = HashSet::new();
        current_invites.insert("!room:example.invalid");
        assert!(space_child_is_visible(
            &child(SpaceChildMembership::Invited, 0),
            &current_invites
        ));
        assert!(!space_child_is_visible(
            &child(SpaceChildMembership::Unknown, 0),
            &no_invites
        ));
        assert!(space_child_is_visible(
            &child(SpaceChildMembership::Unknown, 2),
            &no_invites
        ));
    }
}
