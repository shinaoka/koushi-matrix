use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{cjk_display_sort_key, normalize_cjk_search_text};

use super::{
    AppState, AvatarImage, OperationFailureKind, RoomHistoryVisibility, RoomManagementState,
    RoomMemberSummary, SessionState, SpaceSummary, UserProfile,
};

pub const INVITE_ALREADY_IN_SPACE_MESSAGE: &str = "既にスペースにいます";

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct InviteWorkflowState {
    pub query: InviteTargetQueryState,
    #[serde(default)]
    pub selected_targets: Vec<InviteSelectedTarget>,
    #[serde(default)]
    pub scope_plan: Option<InviteScopePlan>,
    #[serde(default)]
    pub selected_scope: Option<InviteScopeSelection>,
    #[serde(default)]
    pub history_policy: Option<InviteHistoryPolicy>,
    #[serde(default)]
    pub operation: InviteOperationState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InviteHistoryReadiness {
    Ready,
    RecoveryRequired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InviteHistoryPolicy {
    pub current_visibility: RoomHistoryVisibility,
    pub encrypted: bool,
    pub can_edit: bool,
    pub readiness: InviteHistoryReadiness,
}

pub fn build_invite_history_policy(state: &AppState, room_id: &str) -> InviteHistoryPolicy {
    let encrypted = state
        .rooms
        .iter()
        .find(|room| room.room_id == room_id)
        .map(|room| room.is_encrypted)
        .unwrap_or(false);
    let settings = state
        .room_management
        .settings
        .as_ref()
        .filter(|settings| settings.room_id == room_id);
    let current_visibility = settings
        .map(|settings| settings.history_visibility)
        .unwrap_or(RoomHistoryVisibility::Joined);
    let can_edit = settings
        .map(|settings| settings.permissions.can_edit_settings)
        .unwrap_or(false);
    let readiness = if encrypted && session_needs_recovery(&state.session) {
        InviteHistoryReadiness::RecoveryRequired
    } else {
        InviteHistoryReadiness::Ready
    };

    InviteHistoryPolicy {
        current_visibility,
        encrypted,
        can_edit,
        readiness,
    }
}

fn session_needs_recovery(session: &SessionState) -> bool {
    matches!(
        session,
        SessionState::AwaitingVerification { .. }
            | SessionState::Verifying { .. }
            | SessionState::AwaitingBootstrapConfirmation { .. }
            | SessionState::Locked(..)
    )
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct InviteTargetQueryState {
    #[serde(default)]
    pub room_id: Option<String>,
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub candidates: Vec<InviteTargetCandidate>,
    #[serde(default)]
    pub explicit_user_id: Option<InviteTargetCandidate>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InviteTargetCandidate {
    pub user_id: String,
    pub display_label: String,
    #[serde(default)]
    pub original_display_label: String,
    #[serde(default)]
    pub avatar: Option<AvatarImage>,
    pub source: InviteTargetCandidateSource,
    pub status: InviteTargetCandidateStatus,
    #[serde(default)]
    pub status_message: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InviteTargetCandidateSource {
    Profile,
    LocalAlias,
    RoomMember,
    DirectMessage,
    MatrixId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InviteTargetCandidateStatus {
    Selectable,
    AlreadySelected,
    AlreadyInRoom,
    InvitedToRoom,
    AlreadyInSpace,
    InvitedToSpace,
    InvalidMatrixId,
}

impl InviteTargetCandidateStatus {
    /// Whether this candidate may be added to the destination. A person who
    /// is only in a parent Space can still be invited to the room inside it.
    pub fn is_selectable_for(self, destination_kind: InviteDestinationKind) -> bool {
        match self {
            Self::Selectable => true,
            Self::AlreadyInSpace | Self::InvitedToSpace => {
                destination_kind == InviteDestinationKind::Room
            }
            Self::AlreadySelected
            | Self::AlreadyInRoom
            | Self::InvitedToRoom
            | Self::InvalidMatrixId => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InviteTargetMembership {
    RoomJoined,
    RoomInvited,
    SpaceJoined,
    SpaceInvited,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InviteSelectedTarget {
    pub user_id: String,
    pub display_label: String,
    #[serde(default)]
    pub avatar: Option<AvatarImage>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InviteScopePlan {
    pub room_id: String,
    pub destination_kind: InviteDestinationKind,
    pub default_scope: InviteScopeSelection,
    pub options: Vec<InviteScopeOption>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InviteDestinationKind {
    Room,
    Space,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum InviteScopeSelection {
    RoomOnly,
    ParentSpaceAndRoom { space_id: String },
}

// #1979: the option names one space, and `InviteTargets` prints this value.
impl std::fmt::Debug for InviteScopeSelection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::RoomOnly => "RoomOnly",
            Self::ParentSpaceAndRoom { .. } => "ParentSpaceAndRoom { space_id: SpaceId(..) }",
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InviteScopeOption {
    pub scope: InviteScopeSelection,
    pub label: String,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum InviteOperationState {
    #[default]
    Idle,
    Pending {
        request_id: u64,
        room_id: String,
        user_ids: Vec<String>,
        scope: InviteScopeSelection,
    },
    Completed {
        request_id: u64,
        room_id: String,
        results: Vec<InviteDestinationResult>,
        #[serde(default)]
        notice: Option<String>,
    },
    Failed {
        request_id: u64,
        room_id: String,
        #[serde(rename = "failureKind")]
        kind: OperationFailureKind,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InviteDestinationResult {
    pub user_id: String,
    pub destination: InviteDestination,
    pub kind: InviteDestinationResultKind,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum InviteDestination {
    Room { room_id: String },
    Space { space_id: String },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InviteDestinationResultKind {
    Invited,
    AlreadyInSpace,
    Failed,
}

pub fn build_invite_target_query_state(
    state: &AppState,
    room_id: String,
    query: String,
) -> InviteTargetQueryState {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return InviteTargetQueryState {
            room_id: Some(room_id),
            query,
            candidates: Vec::new(),
            explicit_user_id: None,
        };
    }

    let normalized_query = normalize_cjk_search_text(trimmed);
    let selected_user_ids = state
        .invite_workflow
        .selected_targets
        .iter()
        .map(|target| target.user_id.as_str())
        .collect::<BTreeSet<_>>();
    let destination_kind = if state.spaces.iter().any(|space| space.space_id == room_id) {
        InviteDestinationKind::Space
    } else {
        InviteDestinationKind::Room
    };
    let memberships = invite_memberships(state, &room_id, destination_kind);
    let context = InviteCandidateContext {
        selected_user_ids: &selected_user_ids,
        memberships: &memberships,
    };
    // People observed in any joined room/space or through an existing DM are
    // the most useful invite targets. Keep this separate from the candidate
    // source so a cached profile can still be ranked as a known person.
    let mut known_user_ids = memberships.keys().cloned().collect::<BTreeSet<_>>();
    known_user_ids.extend(
        state
            .profile
            .room_users
            .values()
            .flat_map(|members| members.keys().cloned()),
    );
    known_user_ids.extend(
        state
            .rooms
            .iter()
            .flat_map(|room| room.dm_user_ids.iter().cloned()),
    );
    known_user_ids.extend(
        state
            .space_members
            .space_joined
            .iter()
            .chain(state.space_members.space_invited.iter())
            .chain(state.space_members.child_room_only.iter())
            .map(|member| member.user_id.clone()),
    );

    let mut candidates_by_user_id = BTreeMap::<String, InviteTargetCandidate>::new();

    for (user_id, profile) in &state.profile.users {
        if profile_matches_query(
            user_id,
            profile,
            state.profile.local_aliases.get(user_id).map(String::as_str),
            &normalized_query,
        ) {
            candidates_by_user_id.insert(
                user_id.clone(),
                candidate_from_profile(
                    user_id,
                    profile,
                    state.profile.local_aliases.get(user_id).map(String::as_str),
                    InviteTargetCandidateSource::Profile,
                    &context,
                ),
            );
        }
    }

    for (user_id, alias) in &state.profile.local_aliases {
        if text_matches_query(alias, &normalized_query)
            || text_matches_query(user_id, &normalized_query)
        {
            candidates_by_user_id
                .entry(user_id.clone())
                .or_insert_with(|| {
                    candidate_from_parts(
                        user_id,
                        alias,
                        alias,
                        None,
                        InviteTargetCandidateSource::LocalAlias,
                        &context,
                    )
                });
        }
    }

    for members in state.profile.room_users.values() {
        for (user_id, profile) in members {
            if profile_matches_query(
                user_id,
                profile,
                state.profile.local_aliases.get(user_id).map(String::as_str),
                &normalized_query,
            ) {
                candidates_by_user_id
                    .entry(user_id.clone())
                    .or_insert_with(|| {
                        candidate_from_profile(
                            user_id,
                            profile,
                            state.profile.local_aliases.get(user_id).map(String::as_str),
                            InviteTargetCandidateSource::RoomMember,
                            &context,
                        )
                    });
            }
        }
    }

    for member in state
        .space_members
        .space_joined
        .iter()
        .chain(state.space_members.space_invited.iter())
        .chain(state.space_members.child_room_only.iter())
    {
        let alias = state
            .profile
            .local_aliases
            .get(&member.user_id)
            .map(String::as_str);
        if text_matches_query(&member.user_id, &normalized_query)
            || text_matches_query(&member.display_label, &normalized_query)
            || member
                .display_name
                .as_deref()
                .is_some_and(|name| text_matches_query(name, &normalized_query))
            || alias.is_some_and(|value| text_matches_query(value, &normalized_query))
        {
            candidates_by_user_id
                .entry(member.user_id.clone())
                .or_insert_with(|| {
                    candidate_from_parts(
                        &member.user_id,
                        alias.unwrap_or(&member.display_label),
                        if member.original_display_label.is_empty() {
                            &member.display_label
                        } else {
                            &member.original_display_label
                        },
                        None,
                        InviteTargetCandidateSource::RoomMember,
                        &context,
                    )
                });
        }
    }

    for member in loaded_members_for_room(&state.room_management, &room_id).unwrap_or(&[]) {
        let alias = state
            .profile
            .local_aliases
            .get(&member.user_id)
            .map(String::as_str);
        if member_matches_query(member, alias, &normalized_query) {
            candidates_by_user_id
                .entry(member.user_id.clone())
                .or_insert_with(|| {
                    candidate_from_parts(
                        &member.user_id,
                        alias.unwrap_or(&member.display_label),
                        if member.original_display_label.is_empty() {
                            member.display_label.as_str()
                        } else {
                            member.original_display_label.as_str()
                        },
                        None,
                        InviteTargetCandidateSource::RoomMember,
                        &context,
                    )
                });
        }
    }

    for room in &state.rooms {
        for user_id in &room.dm_user_ids {
            if text_matches_query(user_id, &normalized_query)
                || state.profile.users.get(user_id).is_some_and(|profile| {
                    profile_matches_query(
                        user_id,
                        profile,
                        state.profile.local_aliases.get(user_id).map(String::as_str),
                        &normalized_query,
                    )
                })
            {
                candidates_by_user_id
                    .entry(user_id.clone())
                    .or_insert_with(|| {
                        candidate_from_optional_profile(
                            user_id,
                            state.profile.users.get(user_id),
                            state.profile.local_aliases.get(user_id).map(String::as_str),
                            InviteTargetCandidateSource::DirectMessage,
                            &context,
                        )
                    });
            }
        }
    }

    let explicit_user_id = if trimmed.starts_with('@') {
        let mut candidate = candidate_from_parts(
            trimmed,
            trimmed,
            trimmed,
            None,
            InviteTargetCandidateSource::MatrixId,
            &context,
        );
        if !is_valid_matrix_user_id(trimmed) {
            candidate.status = InviteTargetCandidateStatus::InvalidMatrixId;
        }
        Some(candidate)
    } else {
        None
    };

    let mut candidates = candidates_by_user_id.into_values().collect::<Vec<_>>();
    candidates.sort_by(|left, right| {
        known_user_ids
            .contains(&right.user_id)
            .cmp(&known_user_ids.contains(&left.user_id))
            .then_with(|| {
                cjk_display_sort_key(&left.display_label)
                    .cmp(&cjk_display_sort_key(&right.display_label))
            })
            .then_with(|| left.user_id.cmp(&right.user_id))
    });
    candidates.truncate(8);

    InviteTargetQueryState {
        room_id: Some(room_id),
        query,
        candidates,
        explicit_user_id,
    }
}

pub fn build_invite_scope_plan(state: &AppState, room_id: String) -> InviteScopePlan {
    if state.spaces.iter().any(|space| space.space_id == room_id) {
        return InviteScopePlan {
            room_id,
            destination_kind: InviteDestinationKind::Space,
            default_scope: InviteScopeSelection::RoomOnly,
            options: vec![InviteScopeOption {
                scope: InviteScopeSelection::RoomOnly,
                label: "Space only".to_owned(),
                detail: None,
            }],
        };
    }

    let parent_space_ids = state
        .rooms
        .iter()
        .find(|room| room.room_id == room_id)
        .map(|room| room.parent_space_ids.clone())
        .unwrap_or_default();
    let mut ordered_parent_space_ids = Vec::new();
    if let Some(active_space_id) = &state.navigation.active_space_id
        && parent_space_ids
            .iter()
            .any(|space_id| space_id == active_space_id)
    {
        ordered_parent_space_ids.push(active_space_id.clone());
    }
    for space_id in parent_space_ids {
        if !ordered_parent_space_ids
            .iter()
            .any(|known| known == &space_id)
        {
            ordered_parent_space_ids.push(space_id);
        }
    }

    let mut options = Vec::new();
    for space_id in ordered_parent_space_ids {
        let label = space_label(&state.spaces, &space_id)
            .map(|name| format!("{name} and room"))
            .unwrap_or_else(|| "Parent space and room".to_owned());
        options.push(InviteScopeOption {
            scope: InviteScopeSelection::ParentSpaceAndRoom { space_id },
            label,
            detail: Some("Invite to the parent space before inviting to this room".to_owned()),
        });
    }
    options.push(InviteScopeOption {
        scope: InviteScopeSelection::RoomOnly,
        label: "Room only".to_owned(),
        detail: None,
    });
    let default_scope = options
        .first()
        .map(|option| option.scope.clone())
        .unwrap_or(InviteScopeSelection::RoomOnly);

    InviteScopePlan {
        room_id,
        destination_kind: InviteDestinationKind::Room,
        default_scope,
        options,
    }
}

pub fn invite_notice_from_results(results: &[InviteDestinationResult]) -> Option<String> {
    results.iter().find_map(|result| {
        (result.kind == InviteDestinationResultKind::AlreadyInSpace).then(|| {
            result
                .message
                .clone()
                .unwrap_or_else(|| INVITE_ALREADY_IN_SPACE_MESSAGE.to_owned())
        })
    })
}

pub fn selected_target_from_query(
    state: &InviteWorkflowState,
    user_id: &str,
) -> Option<InviteSelectedTarget> {
    state
        .query
        .candidates
        .iter()
        .find(|candidate| candidate.user_id == user_id)
        .or_else(|| {
            state
                .query
                .explicit_user_id
                .as_ref()
                .filter(|candidate| candidate.user_id == user_id)
        })
        .filter(|candidate| {
            let destination_kind = state
                .scope_plan
                .as_ref()
                .map(|plan| plan.destination_kind)
                .unwrap_or(InviteDestinationKind::Room);
            candidate.status.is_selectable_for(destination_kind)
        })
        .map(|candidate| InviteSelectedTarget {
            user_id: candidate.user_id.clone(),
            display_label: candidate.display_label.clone(),
            avatar: candidate.avatar.clone(),
        })
}

fn loaded_members_for_room<'a>(
    room_management: &'a RoomManagementState,
    room_id: &str,
) -> Option<&'a [RoomMemberSummary]> {
    room_management
        .settings
        .as_ref()
        .filter(|settings| settings.room_id == room_id)
        .map(|settings| settings.members.as_slice())
}

fn profile_matches_query(
    user_id: &str,
    profile: &UserProfile,
    alias: Option<&str>,
    normalized_query: &str,
) -> bool {
    alias.is_some_and(|value| text_matches_query(value, normalized_query))
        || text_matches_query(user_id, normalized_query)
        || profile
            .display_name
            .as_deref()
            .is_some_and(|value| text_matches_query(value, normalized_query))
        || text_matches_query(&profile.display_label, normalized_query)
        || profile
            .mention_search_terms
            .iter()
            .any(|term| text_matches_query(term, normalized_query))
}

fn member_matches_query(
    member: &RoomMemberSummary,
    alias: Option<&str>,
    normalized_query: &str,
) -> bool {
    alias.is_some_and(|value| text_matches_query(value, normalized_query))
        || text_matches_query(&member.user_id, normalized_query)
        || member
            .display_name
            .as_deref()
            .is_some_and(|value| text_matches_query(value, normalized_query))
        || text_matches_query(&member.display_label, normalized_query)
        || text_matches_query(&member.original_display_label, normalized_query)
}

fn text_matches_query(value: &str, normalized_query: &str) -> bool {
    normalize_cjk_search_text(value).contains(normalized_query)
}

struct InviteCandidateContext<'a> {
    selected_user_ids: &'a BTreeSet<&'a str>,
    memberships: &'a BTreeMap<String, InviteTargetMembership>,
}

fn invite_memberships(
    state: &AppState,
    room_id: &str,
    destination_kind: InviteDestinationKind,
) -> BTreeMap<String, InviteTargetMembership> {
    let mut memberships = BTreeMap::new();
    // #1421: a pending knock is not a destination member; the requester must
    // stay selectable so accepting the request can invite them.
    let loaded = loaded_members_for_room(&state.room_management, room_id).unwrap_or(&[]);
    match destination_kind {
        InviteDestinationKind::Room => {
            for member in loaded {
                if member.membership == crate::RoomMemberMembership::Knocked {
                    continue;
                }
                let membership = if member.membership == crate::RoomMemberMembership::Invited {
                    InviteTargetMembership::RoomInvited
                } else {
                    InviteTargetMembership::RoomJoined
                };
                memberships.insert(member.user_id.clone(), membership);
            }
            let parent_space_loaded = state
                .rooms
                .iter()
                .find(|room| room.room_id == room_id)
                .is_some_and(|room| {
                    room.parent_space_ids.iter().any(|space_id| {
                        state.space_members.selected_space_id.as_deref() == Some(space_id.as_str())
                    })
                });
            if parent_space_loaded {
                for entry in &state.space_members.space_joined {
                    memberships
                        .entry(entry.user_id.clone())
                        .or_insert(InviteTargetMembership::SpaceJoined);
                }
                for entry in &state.space_members.space_invited {
                    memberships
                        .entry(entry.user_id.clone())
                        .or_insert(InviteTargetMembership::SpaceInvited);
                }
            }
        }
        InviteDestinationKind::Space => {
            for member in loaded {
                if member.membership == crate::RoomMemberMembership::Knocked {
                    continue;
                }
                let membership = if member.membership == crate::RoomMemberMembership::Invited {
                    InviteTargetMembership::SpaceInvited
                } else {
                    InviteTargetMembership::SpaceJoined
                };
                memberships.insert(member.user_id.clone(), membership);
            }
            if state.space_members.selected_space_id.as_deref() == Some(room_id) {
                for entry in &state.space_members.space_joined {
                    memberships.insert(entry.user_id.clone(), InviteTargetMembership::SpaceJoined);
                }
                for entry in &state.space_members.space_invited {
                    memberships
                        .entry(entry.user_id.clone())
                        .or_insert(InviteTargetMembership::SpaceInvited);
                }
            }
        }
    }
    memberships
}

fn candidate_from_profile(
    user_id: &str,
    profile: &UserProfile,
    alias: Option<&str>,
    source: InviteTargetCandidateSource,
    context: &InviteCandidateContext<'_>,
) -> InviteTargetCandidate {
    candidate_from_parts(
        user_id,
        alias.unwrap_or_else(|| non_empty(&profile.display_label).unwrap_or(user_id)),
        non_empty(&profile.original_display_label)
            .unwrap_or_else(|| non_empty(&profile.display_label).unwrap_or(user_id)),
        profile.avatar.clone(),
        source,
        context,
    )
}

fn candidate_from_optional_profile(
    user_id: &str,
    profile: Option<&UserProfile>,
    alias: Option<&str>,
    source: InviteTargetCandidateSource,
    context: &InviteCandidateContext<'_>,
) -> InviteTargetCandidate {
    match profile {
        Some(profile) => candidate_from_profile(user_id, profile, alias, source, context),
        None => candidate_from_parts(
            user_id,
            alias.unwrap_or(user_id),
            alias.unwrap_or(user_id),
            None,
            source,
            context,
        ),
    }
}

fn candidate_from_parts(
    user_id: &str,
    display_label: &str,
    original_display_label: &str,
    avatar: Option<AvatarImage>,
    source: InviteTargetCandidateSource,
    context: &InviteCandidateContext<'_>,
) -> InviteTargetCandidate {
    InviteTargetCandidate {
        user_id: user_id.to_owned(),
        display_label: display_label.to_owned(),
        original_display_label: original_display_label.to_owned(),
        avatar,
        source,
        status: candidate_status(user_id, context),
        status_message: None,
    }
}

fn candidate_status(
    user_id: &str,
    context: &InviteCandidateContext<'_>,
) -> InviteTargetCandidateStatus {
    if context.selected_user_ids.contains(user_id) {
        return InviteTargetCandidateStatus::AlreadySelected;
    }
    match context.memberships.get(user_id) {
        Some(InviteTargetMembership::RoomJoined) => InviteTargetCandidateStatus::AlreadyInRoom,
        Some(InviteTargetMembership::RoomInvited) => InviteTargetCandidateStatus::InvitedToRoom,
        Some(InviteTargetMembership::SpaceJoined) => InviteTargetCandidateStatus::AlreadyInSpace,
        Some(InviteTargetMembership::SpaceInvited) => InviteTargetCandidateStatus::InvitedToSpace,
        None => InviteTargetCandidateStatus::Selectable,
    }
}

fn is_valid_matrix_user_id(value: &str) -> bool {
    let Some((localpart, server_name)) = value
        .strip_prefix('@')
        .and_then(|rest| rest.split_once(':'))
    else {
        return false;
    };
    !localpart.is_empty()
        && !server_name.is_empty()
        && !localpart.chars().any(char::is_whitespace)
        && !server_name.chars().any(char::is_whitespace)
}

fn non_empty(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn space_label<'a>(spaces: &'a [SpaceSummary], space_id: &str) -> Option<&'a str> {
    spaces
        .iter()
        .find(|space| space.space_id == space_id)
        .and_then(|space| non_empty(&space.display_name))
}
