#[cfg(test)]
use crate::MatrixRoomMemberRoleOption;
use crate::room_projection::{
    matrix_public_room_from_chunk, matrix_room, matrix_room_operation_failure_kind,
    matrix_room_settings_snapshot, matrix_space_members_projection, non_empty_name,
    room_settings_snapshot_with_change, room_settings_snapshot_with_member_power_level,
    sdk_history_visibility, sdk_join_rule_for_access_policy, sdk_join_rule_for_update,
};
use crate::{
    MatrixClientSession, MatrixRoomAccessFacts, MatrixRoomMemberSummary, MatrixRoomTagKind,
    MatrixSpaceMembersProjection,
};
use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel};
#[cfg(test)]
use koushi_state::SessionInfo;
use serde::{Deserialize, Serialize};
use std::{fmt, time::Duration};
use thiserror::Error;

#[derive(Debug, Error, Eq, PartialEq)]
pub enum MatrixRoomOperationError {
    #[error("Matrix room id is invalid")]
    InvalidRoomId,
    #[error("Matrix room alias is invalid")]
    InvalidRoomAlias,
    #[error("Matrix room setting is invalid")]
    InvalidRoomSetting,
    #[error("Matrix event id is invalid")]
    InvalidEventId,
    #[error("Matrix user id is invalid")]
    InvalidUserId,
    #[error("Matrix server name is invalid")]
    InvalidServerName,
    #[error("Matrix room is not available")]
    RoomUnavailable,
    #[error("Matrix invitation is invalid")]
    InvalidInvite,
    /// A public create request cannot carry an explicit restricted policy
    /// (#1177).
    #[error("A public room cannot require a restricted join rule")]
    PublicRoomWithRestrictedAccess,
    /// An explicit create access policy cannot be combined with the legacy
    /// invite-only flag (#1177).
    #[error("An explicit access policy cannot be combined with an invite-only room")]
    ExplicitAccessPolicyWithInvitedOnly,
    /// A restricted create access policy needs at least one allow target
    /// (#1177).
    #[error("A restricted access policy needs at least one allow target")]
    EmptyAccessPolicyTargets,
    /// The server returned a directory visibility this client does not model
    /// (#1177). An unknown value must not become a confirmed non-listing claim;
    /// the publication is unavailable instead.
    #[error("Matrix room directory visibility is unavailable")]
    DirectoryVisibilityUnavailable,
    #[error("Matrix room operation failed: {0}")]
    Sdk(MatrixRoomOperationFailureKind),
}

impl MatrixRoomOperationError {
    pub fn failure_kind(&self) -> Option<MatrixRoomOperationFailureKind> {
        match self {
            Self::Sdk(kind) => Some(*kind),
            Self::InvalidRoomId
            | Self::InvalidRoomAlias
            | Self::InvalidRoomSetting
            | Self::InvalidEventId
            | Self::InvalidUserId
            | Self::InvalidServerName
            | Self::RoomUnavailable
            | Self::InvalidInvite
            | Self::PublicRoomWithRestrictedAccess
            | Self::ExplicitAccessPolicyWithInvitedOnly
            | Self::EmptyAccessPolicyTargets
            | Self::DirectoryVisibilityUnavailable => None,
        }
    }

    pub(super) fn from_sdk_error(error: matrix_sdk::Error) -> Self {
        Self::Sdk(matrix_room_operation_failure_kind(&error))
    }

    fn from_invite_accept_error(error: matrix_sdk::Error) -> Self {
        let invalid_invite = matches!(
            &error,
            matrix_sdk::Error::Http(error)
                if matches!(
                    error.client_api_error_kind(),
                    Some(matrix_sdk::ruma::api::error::ErrorKind::Unknown)
                )
        );
        if invalid_invite {
            Self::InvalidInvite
        } else {
            Self::from_sdk_error(error)
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatrixRoomOperationFailureKind {
    AliasInUse,
    AuthenticationRequired,
    Encryption,
    Forbidden,
    Http,
    Store,
    SecureBackupRequired,
    WrongRoomState,
    InvalidInvite,
    Sdk,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatrixSpaceInviteCancellationOutcome {
    Cancelled,
    NotInvited,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatrixSpaceMemberRoleFailureKind {
    Forbidden,
    Stale,
    NotFound,
    Network,
    Timeout,
    Invalid,
    Sdk,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MatrixSpaceMemberRoleUpdateResult {
    pub succeeded: bool,
    pub failure_kind: Option<MatrixSpaceMemberRoleFailureKind>,
    pub sent_revision: Option<String>,
    pub projection: Option<MatrixSpaceMembersProjection>,
}

impl fmt::Display for MatrixRoomOperationFailureKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.token())
    }
}

impl MatrixRoomOperationFailureKind {
    pub fn token(self) -> &'static str {
        match self {
            Self::AliasInUse => "alias_in_use",
            Self::AuthenticationRequired => "authentication_required",
            Self::Encryption => "encryption",
            Self::Forbidden => "forbidden",
            Self::Http => "http",
            Self::Store => "store",
            Self::SecureBackupRequired => "secure_backup_required",
            Self::WrongRoomState => "wrong_room_state",
            Self::InvalidInvite => "invalid_invite",
            Self::Sdk => "sdk",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MatrixPublicRoomDirectoryQuery {
    pub term: Option<String>,
    pub server_name: Option<String>,
    pub limit: Option<u32>,
    pub since: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MatrixPublicRoomDirectoryResult {
    pub rooms: Vec<MatrixPublicRoomDirectoryRoom>,
    pub next_batch: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MatrixPublicRoomDirectoryRoom {
    pub room_id: String,
    pub canonical_alias: Option<String>,
    /// Matrix `room_type`, e.g. `m.space`. Absent for an ordinary room.
    pub room_type: Option<String>,
    /// Empty when the directory entry has no name; the caller decides how to
    /// label it, because a room and a space need different fallbacks.
    pub name: String,
    pub topic: Option<String>,
    pub avatar_url: Option<String>,
    pub joined_members: u64,
    pub world_readable: bool,
    pub guest_can_join: bool,
}

#[derive(Clone, Eq, PartialEq)]
pub struct MatrixCreateRoomOptions {
    pub name: String,
    pub topic: Option<String>,
    pub alias_localpart: Option<String>,
    pub encrypted: bool,
    pub invited_only: bool,
    pub visibility: MatrixCreateRoomVisibility,
    pub parent_space: Option<MatrixCreateRoomParentSpace>,
    /// An explicit access policy (#1177): the join rule and the selected
    /// membership allow Spaces. `None` keeps the legacy visibility/invite-only
    /// presets. An explicitly selected allow Space is independent of
    /// `parent_space` and never writes an `m.space.child`.
    pub access_policy: Option<MatrixCreateRoomAccessPolicy>,
    /// An explicit history visibility (#1177). `None` keeps the legacy
    /// private-in-Space `invited` default.
    pub history: Option<MatrixRoomHistoryVisibility>,
}

impl fmt::Debug for MatrixCreateRoomOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MatrixCreateRoomOptions")
            .field("name", &"RoomName(..)")
            .field("topic", &self.topic.as_ref().map(|_| "RoomTopic(..)"))
            .field(
                "alias_localpart",
                &self
                    .alias_localpart
                    .as_ref()
                    .map(|_| "RoomAliasLocalpart(..)"),
            )
            .field("encrypted", &self.encrypted)
            .field("invited_only", &self.invited_only)
            .field("visibility", &self.visibility)
            .field(
                "has_parent_space",
                &self
                    .parent_space
                    .as_ref()
                    .map(|parent| !parent.space_id.is_empty()),
            )
            .field("access_policy", &self.access_policy)
            .field("history", &self.history)
            .finish()
    }
}

/// An explicit create-room access policy (#1177).
#[derive(Clone, Eq, PartialEq)]
pub struct MatrixCreateRoomAccessPolicy {
    pub rule: MatrixRoomJoinRule,
    /// The selected allow Space ids, canonicalized on projection.
    pub allow: Vec<String>,
}

impl fmt::Debug for MatrixCreateRoomAccessPolicy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MatrixCreateRoomAccessPolicy")
            .field("rule", &self.rule)
            .field("allow_target_count", &self.allow.len())
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MatrixCreateRoomVisibility {
    Private,
    Public,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MatrixCreateRoomParentSpace {
    pub space_id: String,
    /// Routing for the new room's `m.space.parent`. Empty means `create_room`
    /// derives it from the Space with the SDK routing algorithm; it is never
    /// parsed from the Space ID, which room version 12 leaves domainless.
    pub via_servers: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MatrixRoomSettingsSnapshot {
    pub room_id: String,
    pub name: Option<String>,
    pub topic: Option<String>,
    pub avatar_url: Option<String>,
    pub canonical_alias: Option<String>,
    pub alternate_aliases: Vec<String>,
    pub share_link: Option<String>,
    pub join_rule: MatrixRoomJoinRule,
    /// The room's verified access facts (#1220): rule availability, restricted
    /// allow-condition completeness and target kinds. The editor re-validates
    /// an edit against this pre-send read.
    pub access: MatrixRoomAccessFacts,
    pub history_visibility: MatrixRoomHistoryVisibility,
    pub permissions: MatrixRoomPermissionFacts,
    pub members: Vec<MatrixRoomMemberSummary>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatrixRoomMemberRole {
    Creator,
    Administrator,
    Moderator,
    User,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatrixUserTrustState {
    Unverified,
    Verified,
    IdentityReset,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatrixRoomJoinRule {
    Public,
    Invite,
    Knock,
    Restricted,
    KnockRestricted,
    Private,
    /// A join rule this client does not model. It is reported as-is rather
    /// than folded into a known rule, and it is never sent back.
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MatrixRoomHistoryVisibility {
    WorldReadable,
    #[default]
    Shared,
    Invited,
    Joined,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MatrixRoomPermissionFacts {
    pub can_edit_settings: bool,
    /// Whether the account may send `m.room.join_rules` on its own, which is
    /// all that changing who can join requires.
    pub can_change_join_rule: bool,
    pub can_change_topic: bool,
    pub can_edit_roles: bool,
    pub can_invite: bool,
    pub can_kick: bool,
    pub can_ban: bool,
    pub can_unban: bool,
}

#[derive(Clone, Eq, PartialEq)]
pub enum MatrixRoomSettingChange {
    Name(Option<String>),
    Topic(Option<String>),
    AvatarUrl(Option<String>),
    /// A picture that is uploaded first; its URI then becomes the avatar.
    AvatarImage {
        mime_type: String,
        bytes: Vec<u8>,
    },
    JoinRule(MatrixRoomJoinRule),
    /// Set a restricted rule with its canonical membership allow list, or a
    /// non-restricted rule that carries none (#1177).
    AccessPolicy {
        rule: MatrixRoomJoinRule,
        allow: Vec<String>,
    },
    HistoryVisibility(MatrixRoomHistoryVisibility),
}

impl std::fmt::Debug for MatrixRoomSettingChange {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Name(_) => "Name(..)",
            Self::Topic(_) => "Topic(..)",
            Self::AvatarUrl(_) => "AvatarUrl(..)",
            Self::AvatarImage { .. } => "AvatarImage(..)",
            Self::JoinRule(_) => "JoinRule(..)",
            Self::AccessPolicy { .. } => "AccessPolicy(..)",
            Self::HistoryVisibility(_) => "HistoryVisibility(..)",
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatrixRoomModerationAction {
    Kick,
    Ban,
    Unban,
}

pub async fn room_can_send_text_message(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<bool, MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    if room.state() != matrix_sdk::RoomState::Joined {
        return Ok(false);
    }

    let power_levels = room.power_levels_or_default().await;
    Ok(power_levels.user_can_send_message(
        room.own_user_id(),
        matrix_sdk::ruma::events::MessageLikeEventType::RoomMessage,
    ))
}

/// Local-only selected settings metadata; never fetches room members or keys.
pub async fn get_room_topic_metadata(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<(Option<String>, bool), MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    if room.state() != matrix_sdk::RoomState::Joined {
        return Err(MatrixRoomOperationError::RoomUnavailable);
    }
    let powers = room.power_levels_or_default().await;
    Ok((
        super::room_projection::normalized_room_topic(&room),
        powers.user_can_send_state(
            room.own_user_id(),
            matrix_sdk::ruma::events::StateEventType::RoomTopic,
        ),
    ))
}

pub async fn get_room_settings_snapshot(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<MatrixRoomSettingsSnapshot, MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    Ok(matrix_room_settings_snapshot(&room).await)
}

/// Where a confirmed room is published in the queried server directory (#1177).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatrixRoomDirectoryVisibility {
    Public,
    Private,
}

/// Read a confirmed room's directory publication (#1177). This is the only read
/// of `m.room.directory` state; a join-rule write never changes it implicitly.
pub async fn get_room_directory_visibility(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<MatrixRoomDirectoryVisibility, MatrixRoomOperationError> {
    use matrix_sdk::ruma::api::client::room::Visibility;
    let room = matrix_room(session, room_id)?;
    let visibility = room
        .privacy_settings()
        .get_room_visibility()
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)?;
    Ok(match visibility {
        Visibility::Public => MatrixRoomDirectoryVisibility::Public,
        Visibility::Private => MatrixRoomDirectoryVisibility::Private,
        _ => return Err(MatrixRoomOperationError::DirectoryVisibilityUnavailable),
    })
}

async fn upload_room_avatar(
    session: &MatrixClientSession,
    mime_type: &str,
    bytes: Vec<u8>,
) -> Result<String, MatrixRoomOperationError> {
    let mime = mime_type
        .parse::<mime::Mime>()
        .map_err(|_| MatrixRoomOperationError::InvalidRoomSetting)?;
    let uploaded = session
        .client()
        .media()
        .upload(&mime, bytes, None)
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)?;
    Ok(uploaded.content_uri.to_string())
}

pub async fn update_room_setting(
    session: &MatrixClientSession,
    room_id: &str,
    change: MatrixRoomSettingChange,
) -> Result<MatrixRoomSettingsSnapshot, MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    let change = match change {
        MatrixRoomSettingChange::AvatarImage { mime_type, bytes } => {
            MatrixRoomSettingChange::AvatarUrl(Some(
                upload_room_avatar(session, &mime_type, bytes).await?,
            ))
        }
        change => change,
    };
    if let MatrixRoomSettingChange::Topic(topic) = &change {
        return topic_commit::update_topic(&room, topic.as_deref().unwrap_or_default()).await;
    }
    let snapshot = matrix_room_settings_snapshot(&room).await;
    match &change {
        MatrixRoomSettingChange::Name(name) => {
            room.set_name(name.clone().unwrap_or_default())
                .await
                .map_err(MatrixRoomOperationError::from_sdk_error)?;
        }
        MatrixRoomSettingChange::Topic(_) => {
            unreachable!("topic writes settle through local commit")
        }
        MatrixRoomSettingChange::AvatarUrl(Some(avatar_url)) => {
            let avatar_url = matrix_sdk::ruma::OwnedMxcUri::from(avatar_url.clone());
            room.set_avatar_url(avatar_url.as_ref(), None)
                .await
                .map_err(MatrixRoomOperationError::from_sdk_error)?;
        }
        MatrixRoomSettingChange::AvatarImage { .. } => {
            unreachable!("an uploaded picture is set by its URI")
        }
        MatrixRoomSettingChange::AvatarUrl(None) => {
            room.remove_avatar()
                .await
                .map_err(MatrixRoomOperationError::from_sdk_error)?;
        }
        MatrixRoomSettingChange::JoinRule(join_rule) => {
            let join_rule = sdk_join_rule_for_update(*join_rule)?;
            room.privacy_settings()
                .update_join_rule(join_rule)
                .await
                .map_err(MatrixRoomOperationError::from_sdk_error)?;
        }
        MatrixRoomSettingChange::AccessPolicy { rule, allow } => {
            let join_rule = sdk_join_rule_for_access_policy(*rule, allow)?;
            room.privacy_settings()
                .update_join_rule(join_rule)
                .await
                .map_err(MatrixRoomOperationError::from_sdk_error)?;
        }
        MatrixRoomSettingChange::HistoryVisibility(history_visibility) => {
            room.privacy_settings()
                .update_room_history_visibility(sdk_history_visibility(*history_visibility))
                .await
                .map_err(MatrixRoomOperationError::from_sdk_error)?;
        }
    }

    Ok(room_settings_snapshot_with_change(snapshot, &change))
}

pub async fn moderate_room_member(
    session: &MatrixClientSession,
    room_id: &str,
    target_user_id: &str,
    action: MatrixRoomModerationAction,
    reason: Option<&str>,
) -> Result<(), MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    let target_user_id = matrix_sdk::ruma::UserId::parse(target_user_id)
        .map_err(|_| MatrixRoomOperationError::InvalidUserId)?;

    match action {
        MatrixRoomModerationAction::Kick => room.kick_user(&target_user_id, reason).await,
        MatrixRoomModerationAction::Ban => room.ban_user(&target_user_id, reason).await,
        MatrixRoomModerationAction::Unban => room.unban_user(&target_user_id, reason).await,
    }
    .map_err(MatrixRoomOperationError::from_sdk_error)
}

struct RawSpacePowerLevels {
    revision: Option<String>,
    content: matrix_sdk::ruma::events::room::power_levels::RoomPowerLevelsEventContent,
}

async fn raw_space_power_levels(
    room: &matrix_sdk::Room,
) -> Result<RawSpacePowerLevels, MatrixRoomOperationError> {
    let event = room
        .get_state_event_static::<
            matrix_sdk::ruma::events::room::power_levels::RoomPowerLevelsEventContent,
        >()
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)?;
    let Some(event) = event else {
        return Ok(RawSpacePowerLevels {
            revision: None,
            content: matrix_sdk::ruma::events::room::power_levels::RoomPowerLevelsEventContent::new(
                &matrix_sdk::ruma::room_version_rules::AuthorizationRules::V1,
            ),
        });
    };
    let state = event
        .deserialize()
        .map_err(|_| MatrixRoomOperationError::InvalidRoomSetting)?;
    let revision = state.event_id().map(ToString::to_string);
    let content = state
        .original_content()
        .cloned()
        .ok_or(MatrixRoomOperationError::InvalidRoomSetting)?;
    Ok(RawSpacePowerLevels { revision, content })
}

fn effective_space_power_level(
    content: &matrix_sdk::ruma::events::room::power_levels::RoomPowerLevelsEventContent,
    user_id: &matrix_sdk::ruma::UserId,
) -> i64 {
    content
        .users
        .get(user_id)
        .copied()
        .unwrap_or(content.users_default)
        .into()
}

fn unrelated_power_levels_equal(
    left: &matrix_sdk::ruma::events::room::power_levels::RoomPowerLevelsEventContent,
    right: &matrix_sdk::ruma::events::room::power_levels::RoomPowerLevelsEventContent,
    target_user_id: &matrix_sdk::ruma::UserId,
) -> bool {
    left.ban == right.ban
        && left.events == right.events
        && left.events_default == right.events_default
        && left.invite == right.invite
        && left.kick == right.kick
        && left.redact == right.redact
        && left.state_default == right.state_default
        && left.users_default == right.users_default
        && left.notifications.room == right.notifications.room
        && left
            .users
            .iter()
            .filter(|(user_id, _)| *user_id != target_user_id)
            .eq(right
                .users
                .iter()
                .filter(|(user_id, _)| *user_id != target_user_id))
}

fn set_space_power_level(
    content: &mut matrix_sdk::ruma::events::room::power_levels::RoomPowerLevelsEventContent,
    target_user_id: matrix_sdk::ruma::OwnedUserId,
    power_level: i64,
) -> Result<(), MatrixRoomOperationError> {
    let power_level = matrix_sdk::ruma::Int::try_from(power_level)
        .map_err(|_| MatrixRoomOperationError::InvalidRoomSetting)?;
    if power_level == content.users_default {
        content.users.remove(&target_user_id);
    } else {
        content.users.insert(target_user_id, power_level);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SpaceRoleConvergenceDecision {
    Waiting,
    Succeeded,
    Failed(MatrixSpaceMemberRoleFailureKind),
}

fn classify_space_role_observation(
    observed_revision: Option<&str>,
    expected_revision: Option<&str>,
    sent_revision: &str,
    target_matches: bool,
    unrelated_matches: bool,
) -> SpaceRoleConvergenceDecision {
    if observed_revision == expected_revision {
        SpaceRoleConvergenceDecision::Waiting
    } else if observed_revision == Some(sent_revision) {
        if target_matches && unrelated_matches {
            SpaceRoleConvergenceDecision::Succeeded
        } else {
            SpaceRoleConvergenceDecision::Failed(MatrixSpaceMemberRoleFailureKind::Stale)
        }
    } else if observed_revision.is_some() {
        SpaceRoleConvergenceDecision::Failed(MatrixSpaceMemberRoleFailureKind::Stale)
    } else {
        SpaceRoleConvergenceDecision::Waiting
    }
}

fn rederive_space_role_outcome(
    proven_success: bool,
    provisional_failure: MatrixSpaceMemberRoleFailureKind,
    latest_revision: Option<&str>,
    expected_revision: Option<&str>,
    sent_revision: &str,
    latest_target_matches: bool,
) -> SpaceRoleConvergenceDecision {
    let latest_revision_is_authoritative = latest_revision == Some(sent_revision)
        || (latest_revision.is_some() && latest_revision != expected_revision);
    if (proven_success || latest_revision_is_authoritative) && latest_target_matches {
        SpaceRoleConvergenceDecision::Succeeded
    } else if latest_target_matches {
        SpaceRoleConvergenceDecision::Failed(provisional_failure)
    } else {
        SpaceRoleConvergenceDecision::Failed(MatrixSpaceMemberRoleFailureKind::Stale)
    }
}

async fn send_space_power_levels(
    room: &matrix_sdk::Room,
    content: matrix_sdk::ruma::events::room::power_levels::RoomPowerLevelsEventContent,
) -> Result<String, MatrixRoomOperationError> {
    room.send_state_event(content)
        .await
        .map(|response| response.event_id.to_string())
        .map_err(MatrixRoomOperationError::from_sdk_error)
}

fn role_update_result(
    succeeded: bool,
    failure_kind: Option<MatrixSpaceMemberRoleFailureKind>,
    sent_revision: Option<String>,
    projection: Option<MatrixSpaceMembersProjection>,
) -> MatrixSpaceMemberRoleUpdateResult {
    MatrixSpaceMemberRoleUpdateResult {
        succeeded,
        failure_kind,
        sent_revision,
        projection,
    }
}

fn projection_target_power_level(
    projection: &MatrixSpaceMembersProjection,
    target_user_id: &str,
) -> Option<i64> {
    projection
        .space_joined
        .iter()
        .find(|entry| entry.user_id == target_user_id)
        .and_then(|entry| entry.power_level)
}

fn projection_target_has_option(
    projection: &MatrixSpaceMembersProjection,
    target_user_id: &str,
    power_level: i64,
    confirmed: bool,
) -> bool {
    projection
        .space_joined
        .iter()
        .find(|entry| entry.user_id == target_user_id)
        .and_then(|entry| {
            entry
                .role_options
                .iter()
                .find(|option| option.power_level == power_level)
        })
        .is_some_and(|option| !option.requires_confirmation || confirmed)
}

const SPACE_MEMBER_ROLE_UPDATE_DEADLINE: Duration = Duration::from_secs(10);

/// Update one directly-joined Space member with a revision-scoped, event-driven
/// convergence wait. The returned projection is always a fresh SDK projection;
/// no local role patch is returned.
pub async fn update_space_member_power_level(
    session: &MatrixClientSession,
    space_id: &str,
    target_user_id: &str,
    expected_power_levels_revision: Option<&str>,
    expected_power_level: i64,
    power_level: i64,
    confirmed: bool,
) -> Result<MatrixSpaceMemberRoleUpdateResult, MatrixRoomOperationError> {
    let room = matrix_room(session, space_id)?;
    let target_user_id = matrix_sdk::ruma::UserId::parse(target_user_id)
        .map_err(|_| MatrixRoomOperationError::InvalidUserId)?;
    let initial_projection = matrix_space_members_projection(session, space_id).await?;
    if initial_projection.power_levels_revision.as_deref() != expected_power_levels_revision {
        return Ok(role_update_result(
            false,
            Some(MatrixSpaceMemberRoleFailureKind::Stale),
            None,
            Some(initial_projection),
        ));
    }
    if !initial_projection.can_edit_roles {
        return Ok(role_update_result(
            false,
            Some(MatrixSpaceMemberRoleFailureKind::Forbidden),
            None,
            Some(initial_projection),
        ));
    }
    if projection_target_power_level(&initial_projection, target_user_id.as_str())
        != Some(expected_power_level)
    {
        return Ok(role_update_result(
            false,
            Some(MatrixSpaceMemberRoleFailureKind::Stale),
            None,
            Some(initial_projection),
        ));
    }
    if !projection_target_has_option(
        &initial_projection,
        target_user_id.as_str(),
        power_level,
        confirmed,
    ) {
        return Ok(role_update_result(
            false,
            Some(MatrixSpaceMemberRoleFailureKind::Invalid),
            None,
            Some(initial_projection),
        ));
    }

    // Subscribe before the final preflight: a cached immediate read is not a
    // terminal observation and may still show expected_revision.
    let mut updates = room.subscribe_to_updates();
    let final_raw = raw_space_power_levels(&room).await?;
    let final_projection = matrix_space_members_projection(session, space_id).await?;
    if final_raw.revision.as_deref() != expected_power_levels_revision
        || final_projection.power_levels_revision.as_deref() != expected_power_levels_revision
        || projection_target_power_level(&final_projection, target_user_id.as_str())
            != Some(expected_power_level)
    {
        return Ok(role_update_result(
            false,
            Some(MatrixSpaceMemberRoleFailureKind::Stale),
            None,
            Some(final_projection),
        ));
    }
    if !final_projection.can_edit_roles
        || !projection_target_has_option(
            &final_projection,
            target_user_id.as_str(),
            power_level,
            confirmed,
        )
    {
        return Ok(role_update_result(
            false,
            Some(MatrixSpaceMemberRoleFailureKind::Forbidden),
            None,
            Some(final_projection),
        ));
    }

    let mut send_content = final_raw.content.clone();
    set_space_power_level(&mut send_content, target_user_id.to_owned(), power_level)?;
    let sent_revision = send_space_power_levels(&room, send_content.clone()).await?;

    let mut proven_success = false;
    let mut provisional_failure = MatrixSpaceMemberRoleFailureKind::Timeout;
    let deadline = tokio::time::Instant::now() + SPACE_MEMBER_ROLE_UPDATE_DEADLINE;
    loop {
        let observed = raw_space_power_levels(&room).await?;
        let target_matches =
            effective_space_power_level(&observed.content, &target_user_id) == power_level;
        let unrelated_matches =
            unrelated_power_levels_equal(&observed.content, &send_content, &target_user_id);
        match classify_space_role_observation(
            observed.revision.as_deref(),
            expected_power_levels_revision,
            &sent_revision,
            target_matches,
            unrelated_matches,
        ) {
            SpaceRoleConvergenceDecision::Waiting => {}
            SpaceRoleConvergenceDecision::Succeeded => {
                proven_success = true;
                break;
            }
            SpaceRoleConvergenceDecision::Failed(kind) => {
                provisional_failure = kind;
                break;
            }
        }

        match tokio::time::timeout_at(deadline, updates.recv()).await {
            Ok(Ok(_)) => {}
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {
                provisional_failure = MatrixSpaceMemberRoleFailureKind::Network;
                break;
            }
            Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => {
                provisional_failure = MatrixSpaceMemberRoleFailureKind::Network;
                break;
            }
            Err(_) => {
                provisional_failure = MatrixSpaceMemberRoleFailureKind::Timeout;
                break;
            }
        }
    }

    let latest_raw = raw_space_power_levels(&room).await?;
    let latest_projection = matrix_space_members_projection(session, space_id).await?;
    let latest_target = projection_target_power_level(&latest_projection, target_user_id.as_str());
    let latest_target_matches = latest_target == Some(power_level)
        && latest_projection.power_levels_revision == latest_raw.revision
        && latest_raw
            .content
            .users
            .get(&target_user_id)
            .copied()
            .unwrap_or(latest_raw.content.users_default)
            == matrix_sdk::ruma::Int::try_from(power_level)
                .map_err(|_| MatrixRoomOperationError::InvalidRoomSetting)?;

    match rederive_space_role_outcome(
        proven_success,
        provisional_failure,
        latest_raw.revision.as_deref(),
        expected_power_levels_revision,
        &sent_revision,
        latest_target_matches,
    ) {
        SpaceRoleConvergenceDecision::Succeeded => Ok(role_update_result(
            true,
            None,
            Some(sent_revision),
            Some(latest_projection),
        )),
        SpaceRoleConvergenceDecision::Failed(kind) => Ok(role_update_result(
            false,
            Some(kind),
            Some(sent_revision),
            Some(latest_projection),
        )),
        SpaceRoleConvergenceDecision::Waiting => Ok(role_update_result(
            false,
            Some(provisional_failure),
            Some(sent_revision),
            Some(latest_projection),
        )),
    }
}

pub async fn update_room_member_power_level(
    session: &MatrixClientSession,
    room_id: &str,
    target_user_id: &str,
    power_level: i64,
) -> Result<MatrixRoomSettingsSnapshot, MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    let target_user_id = matrix_sdk::ruma::UserId::parse(target_user_id)
        .map_err(|_| MatrixRoomOperationError::InvalidUserId)?;
    let power_level = matrix_sdk::ruma::Int::try_from(power_level)
        .map_err(|_| MatrixRoomOperationError::InvalidRoomSetting)?;

    room.update_power_levels(vec![(target_user_id.as_ref(), power_level)])
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)?;

    let target_user_id_ref: &matrix_sdk::ruma::UserId = target_user_id.as_ref();
    Ok(room_settings_snapshot_with_member_power_level(
        matrix_room_settings_snapshot(&room).await,
        target_user_id_ref.as_str(),
        power_level.into(),
    ))
}

pub async fn create_room(
    session: &MatrixClientSession,
    options: MatrixCreateRoomOptions,
) -> Result<String, MatrixRoomOperationError> {
    if matches!(options.visibility, MatrixCreateRoomVisibility::Public)
        && preview_room_address(
            options.alias_localpart.as_deref().unwrap_or(""),
            session.client().user_id().map(|id| id.as_str()),
        )
        .error
        .is_some()
    {
        return Err(MatrixRoomOperationError::InvalidRoomAlias);
    }
    let mut options = options;
    if let Some(parent_space) = options.parent_space.as_mut()
        && parent_space.via_servers.is_empty()
    {
        parent_space.via_servers = parent_space_routing(session, &parent_space.space_id)
            .await?
            .into_iter()
            .map(|server| server.to_string())
            .collect();
    }
    let request = create_room_request(options)?;
    let room = session
        .client()
        .create_room(request)
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)?;
    Ok(room.room_id().to_string())
}

async fn parent_space_routing(
    session: &MatrixClientSession,
    space_id: &str,
) -> Result<Vec<matrix_sdk::ruma::OwnedServerName>, MatrixRoomOperationError> {
    match matrix_room(session, space_id) {
        Ok(space) => space_child::routing_servers(session, &space).await,
        // The Space is not in the local store: this account's homeserver is
        // still the route through which it will be joined.
        Err(MatrixRoomOperationError::RoomUnavailable) => Ok(space_child::route_or_own_server(
            Vec::new(),
            session.client().user_id().map(|id| id.server_name()),
        )),
        Err(error) => Err(error),
    }
}

pub async fn create_public_directory_room(
    session: &MatrixClientSession,
    name: &str,
    alias_localpart: &str,
) -> Result<String, MatrixRoomOperationError> {
    // A directory room is found by its address (#1416).
    if alias_localpart.trim().is_empty() {
        return Err(MatrixRoomOperationError::InvalidRoomAlias);
    }
    create_room(
        session,
        MatrixCreateRoomOptions {
            name: name.to_owned(),
            topic: None,
            alias_localpart: Some(alias_localpart.to_owned()),
            encrypted: false,
            invited_only: false,
            visibility: MatrixCreateRoomVisibility::Public,
            parent_space: None,
            access_policy: None,
            history: None,
        },
    )
    .await
}

pub(super) fn create_room_request(
    options: MatrixCreateRoomOptions,
) -> Result<matrix_sdk::ruma::api::client::room::create_room::v3::Request, MatrixRoomOperationError>
{
    let mut request = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
    request.name = non_empty_name(&options.name);
    request.topic = options
        .topic
        .as_deref()
        .map(str::trim)
        .filter(|topic| !topic.is_empty())
        .map(ToOwned::to_owned);

    let is_public = matches!(options.visibility, MatrixCreateRoomVisibility::Public);
    let has_explicit_policy = options.access_policy.is_some();
    // #1177: an explicit access policy is the create dialog's own choice; the
    // legacy visibility/invite-only flags only apply when it is absent. Each
    // rejected combination is a typed failure, never a silent ignore.
    if let Some(policy) = &options.access_policy {
        if options.invited_only {
            return Err(MatrixRoomOperationError::ExplicitAccessPolicyWithInvitedOnly);
        }
        if is_public
            && matches!(
                policy.rule,
                MatrixRoomJoinRule::Restricted | MatrixRoomJoinRule::KnockRestricted
            )
        {
            return Err(MatrixRoomOperationError::PublicRoomWithRestrictedAccess);
        }
        if matches!(
            policy.rule,
            MatrixRoomJoinRule::Restricted | MatrixRoomJoinRule::KnockRestricted
        ) && policy.allow.iter().all(|target| target.trim().is_empty())
        {
            return Err(MatrixRoomOperationError::EmptyAccessPolicyTargets);
        }
    } else if is_public && options.invited_only {
        return Err(MatrixRoomOperationError::InvalidRoomSetting);
    }
    if is_public {
        let alias_localpart = options
            .alias_localpart
            .as_deref()
            .map(str::trim)
            .filter(|alias| !alias.is_empty());
        match alias_localpart {
            Some(alias_localpart) => {
                validate_alias_localpart(alias_localpart)?;
                request.room_alias_name = Some(alias_localpart.to_owned());
            }
            // #1416: a public room always has an address.
            None => return Err(MatrixRoomOperationError::InvalidRoomAlias),
        }
        request.visibility = matrix_sdk::ruma::api::client::room::Visibility::Public;
        request.preset =
            Some(matrix_sdk::ruma::api::client::room::create_room::v3::RoomPreset::PublicChat);
    } else if !has_explicit_policy && (options.invited_only || options.parent_space.is_none()) {
        // Make the invite-only behaviour explicit. Without a preset, the
        // homeserver infers private_chat from visibility, but an explicit
        // preset keeps the result consistent across homeservers and makes the
        // access policy visible in the request itself. An explicit access policy
        // (#1177/#1421) writes its own join rule; the QA `knock_room_created`
        // check observed the private_chat preset winning over that event on the
        // disposable local servers, so it is omitted here.
        request.preset =
            Some(matrix_sdk::ruma::api::client::room::create_room::v3::RoomPreset::PrivateChat);
    }

    if options.encrypted && !is_public {
        request.initial_state.push(
            matrix_sdk::ruma::events::InitialStateEvent::with_empty_state_key(
                matrix_sdk::ruma::events::room::encryption::RoomEncryptionEventContent::with_recommended_defaults(),
            )
            .to_raw_any(),
        );
    }

    // #1177: one initial-state projection serves both the explicit policy and
    // the legacy private-in-Space preset. The preset derives a restricted rule
    // naming the attached Space; an explicit policy names its own allow Spaces,
    // whatever the attachment, and never writes `m.space.child`.
    let parent_space_id = options
        .parent_space
        .as_ref()
        .map(|parent_space| {
            matrix_sdk::ruma::OwnedRoomId::try_from(parent_space.space_id.clone())
                .map_err(|_| MatrixRoomOperationError::InvalidRoomId)
        })
        .transpose()?;
    let policy_join_rule = options
        .access_policy
        .as_ref()
        .map(|policy| sdk_join_rule_for_access_policy(policy.rule, &policy.allow))
        .transpose()?;
    let legacy_space_rule = policy_join_rule.is_none()
        && !is_public
        && !options.invited_only
        && parent_space_id.is_some();
    let join_rule = policy_join_rule.or_else(|| {
        legacy_space_rule.then(|| {
            matrix_sdk::ruma::events::room::join_rules::JoinRule::Restricted(
                matrix_sdk::ruma::events::room::join_rules::Restricted::new(vec![
                    matrix_sdk::ruma::events::room::join_rules::AllowRule::room_membership(
                        parent_space_id.clone().expect("checked above"),
                    ),
                ]),
            )
        })
    });

    if let Some(parent_space) = options.parent_space {
        let via_servers = parent_space
            .via_servers
            .into_iter()
            .map(|server| {
                matrix_sdk::ruma::OwnedServerName::try_from(server)
                    .map_err(|_| MatrixRoomOperationError::InvalidServerName)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if via_servers.is_empty() {
            return Err(MatrixRoomOperationError::InvalidServerName);
        }
        let mut parent_content =
            matrix_sdk::ruma::events::space::parent::SpaceParentEventContent::new(via_servers);
        parent_content.canonical = true;
        request.initial_state.push(
            matrix_sdk::ruma::events::InitialStateEvent::new(
                parent_space_id
                    .clone()
                    .expect("a parent space resolves to an id"),
                parent_content,
            )
            .to_raw_any(),
        );
    }

    // #1421: a restricted rule needs a version that supports it (>= 8) and a
    // knock or knock_restricted rule needs one that supports knocking (>= 7,
    // and >= 10 for knock_restricted). Each is pinned explicitly rather than
    // trusting a server default, which is what makes the availability a Rust
    // decision instead of a server probe; a non-restricted explicit policy does
    // not pin.
    let membership_rule_version = match join_rule {
        Some(matrix_sdk::ruma::events::room::join_rules::JoinRule::Restricted(_)) => {
            Some(matrix_sdk::ruma::RoomVersionId::V9)
        }
        Some(matrix_sdk::ruma::events::room::join_rules::JoinRule::Knock)
        | Some(matrix_sdk::ruma::events::room::join_rules::JoinRule::KnockRestricted(_)) => {
            Some(matrix_sdk::ruma::RoomVersionId::V10)
        }
        _ => None,
    };
    let pinned_version = if has_explicit_policy {
        membership_rule_version
    } else if !is_public && parent_space_id.is_some() {
        // The legacy private-in-Space preset always writes a restricted rule.
        Some(matrix_sdk::ruma::RoomVersionId::V9)
    } else {
        None
    };
    if let Some(version) = pinned_version {
        request.room_version = Some(version);
    }
    if let Some(join_rule) = join_rule {
        request.initial_state.push(
            matrix_sdk::ruma::events::InitialStateEvent::with_empty_state_key(
                matrix_sdk::ruma::events::room::join_rules::RoomJoinRulesEventContent::new(
                    join_rule,
                ),
            )
            .to_raw_any(),
        );
    }

    // History is optional: an explicit value wins, otherwise the legacy
    // private-in-Space `invited` default applies. Exactly one event is sent.
    let history = options.history.or_else(|| {
        (!is_public && parent_space_id.is_some()).then_some(MatrixRoomHistoryVisibility::Invited)
    });
    if let Some(history) = history {
        request.initial_state.push(
            matrix_sdk::ruma::events::InitialStateEvent::with_empty_state_key(
                matrix_sdk::ruma::events::room::history_visibility::RoomHistoryVisibilityEventContent::new(
                    sdk_history_visibility(history),
                ),
            )
            .to_raw_any(),
        );
    }

    Ok(request)
}

/// Resolve an address against the account's Matrix server; this never probes
/// availability. The create session's default address is chosen by Core
/// (#1416); this only normalizes, validates and qualifies a local part.
pub fn preview_room_address(
    alias_localpart: &str,
    user_id: Option<&str>,
) -> koushi_state::RoomAddressPreview {
    let user = user_id.and_then(|id| matrix_sdk::ruma::UserId::parse(id).ok());
    let server_name = user.as_ref().map(|user| user.server_name().to_string());
    resolve_room_address(alias_localpart.trim().to_owned(), server_name)
}

/// A fresh random suffix for a create session's default address (#1416): six
/// lowercase hex characters from a v4 UUID, which also works on wasm.
pub fn random_room_address_suffix() -> String {
    matrix_sdk::ruma::TransactionId::new()
        .as_str()
        .chars()
        .filter(char::is_ascii_hexdigit)
        .map(|character| character.to_ascii_lowercase())
        .take(6)
        .collect()
}

fn resolve_room_address(
    localpart: String,
    server_name: Option<String>,
) -> koushi_state::RoomAddressPreview {
    use koushi_state::{RoomAddressError, RoomAddressPreview};
    let error = if server_name.is_none() {
        Some(RoomAddressError::NotReady)
    } else if localpart.is_empty() {
        Some(RoomAddressError::Empty)
    } else if validate_alias_localpart(&localpart).is_err() {
        Some(RoomAddressError::Invalid)
    } else {
        None
    };
    let mut preview = RoomAddressPreview {
        localpart,
        full_alias: None,
        error,
        server_name,
    };
    if preview.error.is_none() {
        let alias = format!(
            "#{}:{}",
            preview.localpart,
            preview.server_name.as_deref().expect("validated server")
        );
        // The SDK enables Ruma's arbitrary-length compatibility feature; new
        // aliases still obey Matrix's 255-byte identifier limit.
        if alias.len() > 255 {
            preview.error = Some(RoomAddressError::Invalid);
            return preview;
        }
        match matrix_sdk::ruma::RoomAliasId::parse(alias) {
            Ok(alias) => preview.full_alias = Some(alias.to_string()),
            Err(_) => preview.error = Some(RoomAddressError::Invalid),
        }
    }
    preview
}

/// Outcome of one advisory alias lookup; never a reservation (#1006).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatrixRoomAliasAvailability {
    Available,
    InUse,
    Unknown,
}

/// Ask the homeserver whether a complete alias resolves, with the SDK's
/// `Client::is_room_alias_available` (a 404 `M_NOT_FOUND` means available).
/// Any other failure is `Unknown`, never reported as available.
pub async fn check_room_alias_availability(
    session: &MatrixClientSession,
    full_alias: &str,
) -> MatrixRoomAliasAvailability {
    let Ok(alias) = matrix_sdk::ruma::RoomAliasId::parse(full_alias) else {
        return MatrixRoomAliasAvailability::Unknown;
    };
    match session.client().is_room_alias_available(&alias).await {
        Ok(true) => MatrixRoomAliasAvailability::Available,
        Ok(false) => MatrixRoomAliasAvailability::InUse,
        Err(_) => MatrixRoomAliasAvailability::Unknown,
    }
}

fn validate_alias_localpart(alias_localpart: &str) -> Result<(), MatrixRoomOperationError> {
    if alias_localpart.starts_with('#')
        || alias_localpart.contains(':')
        || alias_localpart
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(MatrixRoomOperationError::InvalidRoomAlias);
    }
    Ok(())
}

pub async fn create_space(
    session: &MatrixClientSession,
    name: &str,
) -> Result<String, MatrixRoomOperationError> {
    let mut creation_content =
        matrix_sdk::ruma::api::client::room::create_room::v3::CreationContent::new();
    creation_content.room_type = Some(matrix_sdk::ruma::room::RoomType::Space);

    let mut request = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
    request.name = non_empty_name(name);
    request.creation_content = Some(
        matrix_sdk::ruma::serde::Raw::new(&creation_content)
            .map_err(|_| MatrixRoomOperationError::Sdk(MatrixRoomOperationFailureKind::Sdk))?,
    );

    let room = session
        .client()
        .create_room(request)
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)?;
    Ok(room.room_id().to_string())
}

pub async fn invite_user_to_room(
    session: &MatrixClientSession,
    room_id: &str,
    user_id: &str,
) -> Result<(), MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    let user_id = matrix_sdk::ruma::UserId::parse(user_id)
        .map_err(|_| MatrixRoomOperationError::InvalidUserId)?;
    room.invite_user_by_id(&user_id)
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)
}

pub async fn cancel_space_invite(
    session: &MatrixClientSession,
    space_id: &str,
    user_id: &str,
) -> Result<MatrixSpaceInviteCancellationOutcome, MatrixRoomOperationError> {
    let room = matrix_room(session, space_id)?;
    let user_id = matrix_sdk::ruma::UserId::parse(user_id)
        .map_err(|_| MatrixRoomOperationError::InvalidUserId)?;
    let invited_members = room
        .members_no_sync(matrix_sdk::RoomMemberships::INVITE)
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)?;
    if !invited_members
        .iter()
        .any(|member| member.user_id().as_str() == user_id.as_str())
    {
        return Ok(MatrixSpaceInviteCancellationOutcome::NotInvited);
    }
    room.kick_user(&user_id, None)
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)?;
    Ok(MatrixSpaceInviteCancellationOutcome::Cancelled)
}

pub async fn room_has_active_member_no_sync(
    session: &MatrixClientSession,
    room_id: &str,
    user_id: &str,
) -> Result<bool, MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    let user_id = matrix_sdk::ruma::UserId::parse(user_id)
        .map_err(|_| MatrixRoomOperationError::InvalidUserId)?;
    let members = room
        .members_no_sync(matrix_sdk::RoomMemberships::ACTIVE)
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)?;
    Ok(members
        .iter()
        .any(|member| member.user_id().as_str() == user_id.as_str()))
}

/// The reusable direct chat with `user_id`, exactly as `start_direct_message`
/// would reuse it, without creating one (#1494).
pub fn find_direct_message(
    session: &MatrixClientSession,
    user_id: &str,
) -> Result<Option<String>, MatrixRoomOperationError> {
    let user_id = matrix_sdk::ruma::UserId::parse(user_id)
        .map_err(|_| MatrixRoomOperationError::InvalidUserId)?;
    Ok(session
        .client()
        .get_dm_room(&user_id)
        .map(|room| room.room_id().to_string()))
}

pub async fn start_direct_message(
    session: &MatrixClientSession,
    user_id: &str,
) -> Result<String, MatrixRoomOperationError> {
    koushi_diagnostics::record_and_stderr(DiagnosticEvent::new(
        DiagnosticLevel::Info,
        "sdk.room_operation",
        "start_dm_started",
    ));
    let user_id = matrix_sdk::ruma::UserId::parse(user_id)
        .map_err(|_| MatrixRoomOperationError::InvalidUserId)?;
    // Get-or-create (#368): reuse the existing joined DM whose only direct
    // target is this user. Unconditional create_dm minted a duplicate DM room
    // on every repeated "Send message".
    if let Some(room) = session.client().get_dm_room(&user_id) {
        koushi_diagnostics::record_and_stderr(DiagnosticEvent::new(
            DiagnosticLevel::Info,
            "sdk.room_operation",
            "start_dm_reused",
        ));
        return Ok(room.room_id().to_string());
    }
    koushi_diagnostics::record_and_stderr(DiagnosticEvent::new(
        DiagnosticLevel::Info,
        "sdk.room_operation",
        "start_dm_create_started",
    ));
    let room = match session.client().create_dm(&user_id).await {
        Ok(room) => room,
        Err(error) => {
            koushi_diagnostics::record_and_stderr(DiagnosticEvent::new(
                DiagnosticLevel::Warn,
                "sdk.room_operation",
                "start_dm_create_failed",
            ));
            return Err(MatrixRoomOperationError::from_sdk_error(error));
        }
    };
    koushi_diagnostics::record_and_stderr(DiagnosticEvent::new(
        DiagnosticLevel::Info,
        "sdk.room_operation",
        "start_dm_create_completed",
    ));
    Ok(room.room_id().to_string())
}

#[cfg(test)]
mod start_direct_message_tests {
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk_test::JoinedRoomBuilder;
    use serde_json::json;

    use super::{MatrixClientSession, SessionInfo};

    async fn session_for(server: &MatrixMockServer) -> MatrixClientSession {
        let client = server.client_builder().build().await;
        let info = SessionInfo {
            homeserver: server.server().uri(),
            user_id: client
                .user_id()
                .expect("mock client has a user id")
                .to_string(),
            device_id: client
                .device_id()
                .expect("mock client has a device id")
                .to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        };
        MatrixClientSession {
            client,
            info,
            diagnostic_counters: koushi_diagnostics::DiagnosticCounterContext::registered(),
            search_index_directory: None,
            search_index_key: None,
            search_membership: std::sync::Arc::default(),
        }
    }

    #[tokio::test]
    async fn start_direct_message_reuses_the_existing_joined_dm_room() {
        let server = MatrixMockServer::new().await;
        let session = session_for(&server).await;
        let target = matrix_sdk::ruma::user_id!("@dm-target:example.test");
        let dm_room_id = matrix_sdk::ruma::room_id!("!existing-dm:example.test");

        // Seed a joined room marked as the DM with the target through
        // m.direct. No createRoom endpoint is mounted, so an accidental
        // create_dm would fail the call instead of silently passing.
        server
            .mock_sync()
            .ok_and_run(&session.client(), |builder| {
                builder.add_custom_global_account_data(json!({
                    "type": "m.direct",
                    "content": { target: [dm_room_id] }
                }));
                builder.add_joined_room(JoinedRoomBuilder::new(dm_room_id));
            })
            .await;

        let started = super::start_direct_message(&session, target.as_str())
            .await
            .expect("existing DM must be reused without a create call");
        assert_eq!(started, dm_room_id.to_string());
    }

    #[tokio::test]
    async fn find_direct_message_reports_the_reusable_dm_and_never_creates() {
        let server = MatrixMockServer::new().await;
        let session = session_for(&server).await;
        let target = matrix_sdk::ruma::user_id!("@dm-target:example.test");
        let dm_room_id = matrix_sdk::ruma::room_id!("!existing-dm:example.test");

        // No createRoom endpoint is mounted: a lookup must never create.
        assert_eq!(
            super::find_direct_message(&session, target.as_str()).expect("valid user id"),
            None
        );
        server
            .mock_sync()
            .ok_and_run(&session.client(), |builder| {
                builder.add_custom_global_account_data(json!({
                    "type": "m.direct",
                    "content": { target: [dm_room_id] }
                }));
                builder.add_joined_room(JoinedRoomBuilder::new(dm_room_id));
            })
            .await;
        assert_eq!(
            super::find_direct_message(&session, target.as_str()).expect("valid user id"),
            Some(dm_room_id.to_string())
        );
    }

    #[tokio::test]
    async fn start_direct_message_creates_a_room_only_when_no_dm_exists() {
        let server = MatrixMockServer::new().await;
        let session = session_for(&server).await;
        let target = matrix_sdk::ruma::user_id!("@fresh-target:example.org");

        server.mock_create_room().ok().mock_once().mount().await;

        let started = super::start_direct_message(&session, target.as_str())
            .await
            .expect("a missing DM must be created");
        // The prebuilt createRoom mock answers with this fixed room id.
        assert_eq!(started, "!room:example.org");
    }
}

pub async fn join_room_by_id(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<String, MatrixRoomOperationError> {
    koushi_diagnostics::record_and_stderr(DiagnosticEvent::new(
        DiagnosticLevel::Info,
        "sdk.room_operation",
        "join_started",
    ));
    let room_id = matrix_sdk::ruma::RoomId::parse(room_id)
        .map_err(|_| MatrixRoomOperationError::InvalidRoomId)?;
    let room = match session.client().join_room_by_id(&room_id).await {
        Ok(room) => room,
        Err(error) => {
            koushi_diagnostics::record_and_stderr(DiagnosticEvent::new(
                DiagnosticLevel::Warn,
                "sdk.room_operation",
                "join_failed",
            ));
            return Err(MatrixRoomOperationError::from_sdk_error(error));
        }
    };
    koushi_diagnostics::record_and_stderr(DiagnosticEvent::new(
        DiagnosticLevel::Info,
        "sdk.room_operation",
        "join_completed",
    ));
    Ok(room.room_id().to_string())
}

/// Accept an invitation for a room that is already known to the client.
///
/// Element X keeps invitation acceptance separate from joining an arbitrary
/// room: it joins the known room by id and then gives sync a short opportunity
/// to publish the joined membership. The Matrix SDK's `join_room_by_id` is the
/// underlying operation for both flows; this wrapper supplies the invitation
/// semantics and sync timing expected by the UI.
pub async fn accept_invited_room(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<String, MatrixRoomOperationError> {
    koushi_diagnostics::record_and_stderr(DiagnosticEvent::new(
        DiagnosticLevel::Info,
        "sdk.room_operation",
        "join_started",
    ));

    let room_id = matrix_sdk::ruma::RoomId::parse(room_id)
        .map_err(|_| MatrixRoomOperationError::InvalidRoomId)?;
    let client = session.client();
    let Some(room) = client.get_room(&room_id) else {
        koushi_diagnostics::record_and_stderr(DiagnosticEvent::new(
            DiagnosticLevel::Warn,
            "sdk.room_operation",
            "invite_join_room_unavailable",
        ));
        return Err(MatrixRoomOperationError::RoomUnavailable);
    };
    if room.state() != matrix_sdk::RoomState::Invited {
        koushi_diagnostics::record_and_stderr(DiagnosticEvent::new(
            DiagnosticLevel::Warn,
            "sdk.room_operation",
            "invite_join_wrong_room_state",
        ));
        return Err(MatrixRoomOperationError::Sdk(
            MatrixRoomOperationFailureKind::WrongRoomState,
        ));
    }

    let joined_room = match client.join_room_by_id(&room_id).await {
        Ok(room) => room,
        Err(error) => {
            let operation_error = MatrixRoomOperationError::from_invite_accept_error(error);
            let failure_kind = match &operation_error {
                MatrixRoomOperationError::InvalidInvite => "invalid_invite",
                MatrixRoomOperationError::Sdk(kind) => kind.token(),
                _ => "unknown",
            };
            koushi_diagnostics::record_and_stderr(
                DiagnosticEvent::new(DiagnosticLevel::Warn, "sdk.room_operation", "join_failed")
                    .field(DiagnosticField::token("failure_kind", failure_kind)),
            );
            return Err(operation_error);
        }
    };

    // `join_room_by_id` returns a locally joined Room immediately. As in
    // Element X, wait briefly for the membership to arrive through sync, but
    // do not turn a slow sync into a failed join—the homeserver request has
    // already succeeded.
    if tokio::time::timeout(
        Duration::from_secs(10),
        client.await_room_remote_echo(&room_id),
    )
    .await
    .is_err()
    {
        koushi_diagnostics::record_and_stderr(DiagnosticEvent::new(
            DiagnosticLevel::Warn,
            "sdk.room_operation",
            "join_sync_timeout",
        ));
    }

    koushi_diagnostics::record_and_stderr(DiagnosticEvent::new(
        DiagnosticLevel::Info,
        "sdk.room_operation",
        "join_completed",
    ));
    Ok(joined_room.room_id().to_string())
}

pub async fn query_public_room_directory(
    session: &MatrixClientSession,
    query: MatrixPublicRoomDirectoryQuery,
) -> Result<MatrixPublicRoomDirectoryResult, MatrixRoomOperationError> {
    let mut filter = matrix_sdk::ruma::directory::Filter::new();
    filter.generic_search_term = query.term;

    let mut request =
        matrix_sdk::ruma::api::client::directory::get_public_rooms_filtered::v3::Request::new();
    request.filter = filter;
    request.limit = query.limit.map(Into::into);
    request.since = query.since;
    request.server = query
        .server_name
        .map(matrix_sdk::ruma::OwnedServerName::try_from)
        .transpose()
        .map_err(|_| MatrixRoomOperationError::InvalidServerName)?;

    let response = session
        .client()
        .public_rooms_filtered(request)
        .await
        .map_err(|error| MatrixRoomOperationError::from_sdk_error(error.into()))?;

    Ok(MatrixPublicRoomDirectoryResult {
        rooms: response
            .chunk
            .into_iter()
            .map(matrix_public_room_from_chunk)
            .collect(),
        next_batch: response.next_batch,
    })
}

/// Coarse joinability of a previewed room, for deciding what to offer.
///
/// The exact join rule is server policy; the GUI only needs to know whether a
/// plain Join is expected to work, so restricted/knock variants collapse here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatrixPreviewJoinability {
    /// Anyone may join.
    Open,
    /// An invite (or a knock) is required first.
    InviteOnly,
    /// Joining depends on membership of another room.
    Restricted,
    /// The server did not report a join rule.
    Unknown,
}

/// Membership the current account already has in a previewed room.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatrixPreviewMembership {
    Joined,
    Invited,
    /// Not a member, or the room is unknown to this account.
    None,
}

/// A private-data-minimized preview of a room the user has not joined.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MatrixRoomPreview {
    pub room_id: String,
    pub canonical_alias: Option<String>,
    /// Matrix `room_type`, e.g. `m.space`. Absent for an ordinary room.
    pub room_type: Option<String>,
    /// Empty when the room has no name; the caller supplies the fallback.
    pub name: String,
    pub topic: Option<String>,
    pub joined_members: u64,
    pub joinability: MatrixPreviewJoinability,
    pub membership: MatrixPreviewMembership,
}

/// Project an SDK room preview into the private-data-minimized DTO.
pub(super) fn matrix_room_preview_from_sdk(
    preview: matrix_sdk::room_preview::RoomPreview,
) -> MatrixRoomPreview {
    use matrix_sdk::ruma::room::JoinRuleSummary;

    let joinability = match preview.join_rule {
        Some(JoinRuleSummary::Public) => MatrixPreviewJoinability::Open,
        Some(JoinRuleSummary::Invite | JoinRuleSummary::Knock | JoinRuleSummary::Private) => {
            MatrixPreviewJoinability::InviteOnly
        }
        Some(JoinRuleSummary::Restricted(_) | JoinRuleSummary::KnockRestricted(_)) => {
            MatrixPreviewJoinability::Restricted
        }
        _ => MatrixPreviewJoinability::Unknown,
    };
    let membership = match preview.state {
        Some(matrix_sdk::RoomState::Joined) => MatrixPreviewMembership::Joined,
        Some(matrix_sdk::RoomState::Invited) => MatrixPreviewMembership::Invited,
        _ => MatrixPreviewMembership::None,
    };
    MatrixRoomPreview {
        room_id: preview.room_id.to_string(),
        canonical_alias: preview.canonical_alias.map(|alias| alias.to_string()),
        room_type: preview.room_type.map(|room_type| room_type.to_string()),
        name: preview.name.unwrap_or_default(),
        topic: preview.topic,
        joined_members: preview.num_joined_members,
        joinability,
        membership,
    }
}

pub async fn preview_join_target(
    session: &MatrixClientSession,
    target: &MatrixJoinTarget,
) -> Result<MatrixRoomPreview, MatrixRoomOperationError> {
    let (room_or_alias, via) = resolve_join_target(target)?;
    let preview = session
        .client()
        .get_room_preview(room_or_alias.as_ref(), via)
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)?;
    Ok(matrix_room_preview_from_sdk(preview))
}

/// A room to join, as named by a directory result or a `matrix.to` link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatrixJoinTarget {
    /// `#alias:server` or `!id:server`.
    pub room_id_or_alias: String,
    /// Servers to try when the homeserver does not already know the room.
    pub via_servers: Vec<String>,
}

/// Resolve a join target into the ids the SDK join call needs.
///
/// A room id is a legitimate join target, not a malformed alias: links carry
/// ids far more often than aliases. Every `via` server is kept, because for an
/// id target they are the only way the homeserver can locate a room it has
/// never seen - dropping all but the first silently breaks federated joins.
pub(super) fn resolve_join_target(
    target: &MatrixJoinTarget,
) -> Result<
    (
        matrix_sdk::ruma::OwnedRoomOrAliasId,
        Vec<matrix_sdk::ruma::OwnedServerName>,
    ),
    MatrixRoomOperationError,
> {
    let room_or_alias = matrix_sdk::ruma::RoomOrAliasId::parse(&target.room_id_or_alias)
        .map_err(|_| MatrixRoomOperationError::InvalidRoomAlias)?;
    let via = target
        .via_servers
        .iter()
        .map(|server| {
            matrix_sdk::ruma::OwnedServerName::try_from(server.as_str())
                .map_err(|_| MatrixRoomOperationError::InvalidServerName)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((room_or_alias, via))
}

pub async fn join_room_target(
    session: &MatrixClientSession,
    target: &MatrixJoinTarget,
) -> Result<String, MatrixRoomOperationError> {
    let (room_or_alias, via) = resolve_join_target(target)?;
    let room = session
        .client()
        .join_room_by_id_or_alias(room_or_alias.as_ref(), &via)
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)?;
    Ok(room.room_id().to_string())
}

pub async fn leave_room(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<String, MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    let room_id = room.room_id().to_string();
    room.leave()
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)?;
    Ok(room_id)
}

pub async fn forget_room(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<String, MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    let room_id = room.room_id().to_string();
    room.forget()
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)?;
    Ok(room_id)
}

pub async fn set_room_tag(
    session: &MatrixClientSession,
    room_id: &str,
    tag: MatrixRoomTagKind,
    order: Option<f64>,
) -> Result<(), MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    match tag {
        MatrixRoomTagKind::Favourite => room.set_is_favourite(true, order).await,
        MatrixRoomTagKind::LowPriority => room.set_is_low_priority(true, order).await,
    }
    .map_err(MatrixRoomOperationError::from_sdk_error)
}

pub async fn remove_room_tag(
    session: &MatrixClientSession,
    room_id: &str,
    tag: MatrixRoomTagKind,
) -> Result<(), MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    match tag {
        MatrixRoomTagKind::Favourite => room.set_is_favourite(false, None).await,
        MatrixRoomTagKind::LowPriority => room.set_is_low_priority(false, None).await,
    }
    .map_err(MatrixRoomOperationError::from_sdk_error)
}

/// Whether a pin or unpin command actually sent an updated
/// `m.room.pinned_events` state event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatrixPinnedEventOutcome {
    /// The server accepted a new `m.room.pinned_events` state event.
    Written,
    /// The server's pinned list already matched the request; nothing was sent.
    Unchanged,
}

/// Load the room's pinned event ids from the homeserver's current state.
///
/// `Room::load_pinned_events` treats every HTTP 404 as "no pinned state", but
/// only a Matrix `M_NOT_FOUND` means that; any other failed read must stay an
/// error so pin/unpin never writes an empty list over the server's state.
async fn load_server_pinned_events(
    room: &matrix_sdk::Room,
) -> Result<Vec<matrix_sdk::ruma::OwnedEventId>, MatrixRoomOperationError> {
    use matrix_sdk::ruma::api::client::state::get_state_event_for_key;
    use matrix_sdk::ruma::api::error::ErrorKind;
    use matrix_sdk::ruma::events::StateEventType;
    use matrix_sdk::ruma::events::room::pinned_events::RoomPinnedEventsEventContent;

    let response = room
        .client()
        .send(get_state_event_for_key::v3::Request::new(
            room.room_id().to_owned(),
            StateEventType::RoomPinnedEvents,
            String::new(),
        ))
        .await;
    match response {
        Ok(response) => response
            .into_content()
            .deserialize_as_unchecked::<RoomPinnedEventsEventContent>()
            .map(|content| content.pinned)
            .map_err(|error| {
                MatrixRoomOperationError::from_sdk_error(matrix_sdk::Error::SerdeJson(error))
            }),
        Err(http_error) => {
            let missing_state = http_error
                .as_client_api_error()
                .is_some_and(|error| error.status_code.as_u16() == 404)
                && matches!(
                    http_error.client_api_error_kind(),
                    Some(ErrorKind::NotFound)
                );
            if missing_state {
                Ok(Vec::new())
            } else {
                Err(MatrixRoomOperationError::from_sdk_error(
                    matrix_sdk::Error::Http(Box::new(http_error)),
                ))
            }
        }
    }
}

/// Build the new pinned list from the homeserver's current state, not the
/// SDK's cached room state. A stale cache can contain the target (skipping the
/// write) or miss another client's pins (dropping them) (#2829).
///
/// Known limit: Matrix has no conditional state write. `pin_event` and
/// `unpin_event` read the list, modify it locally and write the whole list
/// back; the last writer wins, so a pin of the other client can be lost when
/// two clients pin at the same time. Follow-up issue #2840 tracks noticing and
/// repairing a lost pin.
pub async fn pin_event(
    session: &MatrixClientSession,
    room_id: &str,
    event_id: &str,
) -> Result<MatrixPinnedEventOutcome, MatrixRoomOperationError> {
    use matrix_sdk::ruma::events::room::pinned_events::RoomPinnedEventsEventContent;

    let room = matrix_room(session, room_id)?;
    let event_id = matrix_sdk::ruma::EventId::parse(event_id)
        .map_err(|_| MatrixRoomOperationError::InvalidEventId)?;
    let mut pinned = load_server_pinned_events(&room).await?;
    if pinned.contains(&event_id) {
        return Ok(MatrixPinnedEventOutcome::Unchanged);
    }
    pinned.push(event_id);
    let content = RoomPinnedEventsEventContent::new(pinned);
    room.send_state_event(content)
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)?;
    Ok(MatrixPinnedEventOutcome::Written)
}

/// Remove an event id from the homeserver's pinned list.
///
/// Known limit: Matrix has no conditional state write. `pin_event` and
/// `unpin_event` read the list, modify it locally and write the whole list
/// back; the last writer wins, so a pin of the other client can be lost when
/// two clients pin at the same time. Follow-up issue #2840 tracks noticing and
/// repairing a lost pin.
pub async fn unpin_event(
    session: &MatrixClientSession,
    room_id: &str,
    event_id: &str,
) -> Result<MatrixPinnedEventOutcome, MatrixRoomOperationError> {
    use matrix_sdk::ruma::events::room::pinned_events::RoomPinnedEventsEventContent;

    let room = matrix_room(session, room_id)?;
    let event_id = matrix_sdk::ruma::EventId::parse(event_id)
        .map_err(|_| MatrixRoomOperationError::InvalidEventId)?;
    let mut pinned = load_server_pinned_events(&room).await?;
    let before = pinned.len();
    pinned.retain(|pinned_id| pinned_id != &event_id);
    if pinned.len() == before {
        return Ok(MatrixPinnedEventOutcome::Unchanged);
    }
    let content = RoomPinnedEventsEventContent::new(pinned);
    room.send_state_event(content)
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)?;
    Ok(MatrixPinnedEventOutcome::Written)
}

pub async fn mark_room_as_read(
    session: &MatrixClientSession,
    room_id: &str,
    event_id: &str,
) -> Result<(), MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    let event_id = matrix_sdk::ruma::EventId::parse(event_id)
        .map_err(|_| MatrixRoomOperationError::InvalidEventId)?;
    let receipts = matrix_sdk::room::Receipts::new()
        .fully_read_marker(event_id.clone())
        .private_read_receipt(event_id);
    room.send_multiple_receipts(receipts)
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)
}

/// What the room-wide read command actually wrote.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MatrixRoomMarkAllAsReadOutcome {
    /// A remote event was available and received the fully-read marker plus a
    /// private unthreaded receipt.
    ReceiptsSent { event_id: String },
    /// The room had no remote event, so only the server-side manual unread
    /// flag could be cleared.
    ClearedUnreadFlag,
}

impl MatrixRoomMarkAllAsReadOutcome {
    pub fn event_id(&self) -> Option<&str> {
        match self {
            Self::ReceiptsSent { event_id } => Some(event_id),
            Self::ClearedUnreadFlag => None,
        }
    }
}

/// Mark the whole conversation read, including threads the user never opened.
///
/// Issue #2216: the room's latest remote event is the right boundary even when
/// it is itself a thread reply. The receipt is deliberately unthreaded: per
/// the Matrix spec it covers earlier events in the main timeline and in every
/// thread, which is the only way to read a thread that has no local cache. The
/// privacy policy stays the same as `mark_room_as_read`: a fully-read marker
/// and a private receipt, never a public one.
pub async fn mark_room_and_threads_as_read(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<MatrixRoomMarkAllAsReadOutcome, MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    match room.latest_event() {
        matrix_sdk::latest_events::LatestEventValue::Remote(timeline_event) => {
            let Some(event_id) = timeline_event.event_id() else {
                room.set_unread_flag(false)
                    .await
                    .map_err(MatrixRoomOperationError::from_sdk_error)?;
                return Ok(MatrixRoomMarkAllAsReadOutcome::ClearedUnreadFlag);
            };
            let event_id = event_id.to_string();
            mark_room_as_read(session, room_id, &event_id).await?;
            Ok(MatrixRoomMarkAllAsReadOutcome::ReceiptsSent { event_id })
        }
        matrix_sdk::latest_events::LatestEventValue::None
        | matrix_sdk::latest_events::LatestEventValue::RemoteInvite { .. }
        | matrix_sdk::latest_events::LatestEventValue::LocalIsSending(_)
        | matrix_sdk::latest_events::LatestEventValue::LocalHasBeenSent { .. }
        | matrix_sdk::latest_events::LatestEventValue::LocalCannotBeSent(_) => {
            room.set_unread_flag(false)
                .await
                .map_err(MatrixRoomOperationError::from_sdk_error)?;
            Ok(MatrixRoomMarkAllAsReadOutcome::ClearedUnreadFlag)
        }
    }
}

pub async fn mark_room_as_unread(
    session: &MatrixClientSession,
    room_id: &str,
    unread: bool,
) -> Result<(), MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    room.set_unread_flag(unread)
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)
}

/// Writes a Space's `m.space_order` room account data (MSC3230), the order
/// Element and Koushi sort top-level Spaces by.
pub async fn set_space_order(
    session: &MatrixClientSession,
    space_id: &str,
    order: &str,
) -> Result<(), MatrixRoomOperationError> {
    use matrix_sdk::ruma::{SpaceChildOrder, events::space_order::SpaceOrderEventContent};
    let order =
        SpaceChildOrder::parse(order).map_err(|_| MatrixRoomOperationError::InvalidRoomSetting)?;
    let room = matrix_room(session, space_id)?;
    room.set_account_data(SpaceOrderEventContent::new(order))
        .await
        .map(|_| ())
        .map_err(MatrixRoomOperationError::from_sdk_error)
}

/// Discards the current outbound Megolm key so the next ordinary send rotates
/// through the SDK's standard create-and-share path.
pub async fn discard_outbound_room_key(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<(), MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    if !room
        .latest_encryption_state()
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)?
        .is_encrypted()
    {
        return Err(MatrixRoomOperationError::Sdk(
            MatrixRoomOperationFailureKind::WrongRoomState,
        ));
    }
    room.discard_room_key()
        .await
        .map_err(MatrixRoomOperationError::from_sdk_error)
}

const ROOM_NOTIFICATION_RULE_ID_PREFIX: &str = "org.matrix.desktop.notify.room.";

fn room_notification_rule_id(room_id: &matrix_sdk::ruma::RoomId) -> String {
    format!("{ROOM_NOTIFICATION_RULE_ID_PREFIX}{room_id}")
}

/// Sets the per-room notification mode by manipulating app-owned push rules.
///
/// - `All`: removes any app-owned override/underride rule for the room.
/// - `Mentions`: adds an underride rule with empty actions so generic message
///   rules are suppressed but mention/highlight rules still fire.
/// - `Mute`: adds an override rule with empty actions so all notifications for
///   the room are suppressed.
pub async fn set_room_notification_mode(
    session: &MatrixClientSession,
    room_id: &str,
    mode: koushi_state::RoomNotificationMode,
) -> Result<(), MatrixRoomOperationError> {
    use matrix_sdk::ruma::{
        RoomId,
        api::client::push::{delete_pushrule, set_pushrule},
        push::{
            EventMatchConditionData, NewConditionalPushRule, NewPushRule, PushCondition, RuleKind,
        },
    };

    let room_id = RoomId::parse(room_id).map_err(|_| MatrixRoomOperationError::InvalidRoomId)?;
    let rule_id = room_notification_rule_id(&room_id);
    let client = session.client();

    // Remove any previous app-owned rule for this room. Missing-rule errors are
    // ignored so the operation is idempotent.
    for kind in [RuleKind::Override, RuleKind::Underride] {
        let delete_request = delete_pushrule::v3::Request::new(kind, rule_id.clone());
        let _ = client.send(delete_request).await;
    }

    if mode != koushi_state::RoomNotificationMode::All {
        let actions = Vec::new();
        let conditions = vec![PushCondition::EventMatch(EventMatchConditionData::new(
            "room_id".to_owned(),
            room_id.to_string(),
        ))];
        let new_rule = NewConditionalPushRule::new(rule_id, conditions, actions);
        let new_push_rule = match mode {
            koushi_state::RoomNotificationMode::Mentions => NewPushRule::Underride(new_rule),
            koushi_state::RoomNotificationMode::Mute => NewPushRule::Override(new_rule),
            koushi_state::RoomNotificationMode::All => unreachable!(),
        };
        let set_request = set_pushrule::v3::Request::new(new_push_rule);
        client.send(set_request).await.map_err(|error| {
            MatrixRoomOperationError::from_sdk_error(matrix_sdk::Error::Http(Box::new(error)))
        })?;
    }

    Ok(())
}

/// Read settled policy directly from the homeserver, independent of sync cache latency.
pub async fn fetch_room_notification_mode(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<koushi_state::RoomNotificationMode, MatrixRoomOperationError> {
    use koushi_state::RoomNotificationMode as Mode;
    use matrix_sdk::ruma::{
        api::client::push::get_pushrules_all,
        push::{PushCondition, RuleKind},
    };
    let rules = session
        .client()
        .send(get_pushrules_all::v3::Request::new())
        .await
        .map_err(|error| {
            MatrixRoomOperationError::from_sdk_error(matrix_sdk::Error::Http(Box::new(error)))
        })?
        .global;
    if rules.override_.iter().any(|rule| rule.enabled && rule.conditions.iter().any(|condition| matches!(condition, PushCondition::EventMatch(data) if data.key == "room_id" && data.pattern == room_id)) && !rule.actions.iter().any(|action| action.should_notify())) { return Ok(Mode::Mute); }
    if let Some(rule) = rules.get(RuleKind::Room, room_id) {
        return Ok(if rule.triggers_notification() {
            Mode::All
        } else {
            Mode::Mentions
        });
    }
    let legacy_id = format!("org.matrix.desktop.notify.room.{room_id}");
    Ok(
        if rules.underride.iter().any(|rule| {
            rule.rule_id == legacy_id
                && rule.enabled
                && !rule.actions.iter().any(|a| a.should_notify())
        }) {
            Mode::Mentions
        } else {
            Mode::All
        },
    )
}

pub async fn load_pinned_event_ids(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<Vec<String>, MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    let pinned = load_server_pinned_events(&room).await?;
    Ok(pinned
        .into_iter()
        .map(|event_id| event_id.to_string())
        .collect())
}

/// Whether the room's current membership is joined (issue #538: the actor
/// re-checks this when settling a manual encryption-debug completion, so a
/// completion that lands after the user left the room fails closed).
pub async fn room_is_joined(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<bool, MatrixRoomOperationError> {
    let room = matrix_room(session, room_id)?;
    Ok(room.state() == matrix_sdk_base::RoomState::Joined)
}

mod space_child;
pub(crate) use space_child::space_child_events_permitted;
pub use space_child::{
    MatrixSpaceChildLinkOutcome, MatrixSpaceParentLinkOutcome, set_space_child,
    set_space_child_suggested,
};

#[cfg(test)]
mod address_tests;

#[cfg(test)]
mod space_child_tests;

#[cfg(test)]
mod alias_availability_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod space_member_role_convergence_tests {
    use super::{
        MatrixClientSession, MatrixSpaceMemberRoleFailureKind, SpaceRoleConvergenceDecision,
        classify_space_role_observation, rederive_space_role_outcome, send_space_power_levels,
    };
    use matrix_sdk::{
        ruma::{
            event_id,
            events::{StateEventType, room::power_levels::RoomPowerLevelsEventContent},
            room_id,
            room_version_rules::AuthorizationRules,
        },
        test_utils::mocks::MatrixMockServer,
    };
    async fn session_for(server: &MatrixMockServer) -> MatrixClientSession {
        let client = server.client_builder().build().await;
        let info = koushi_state::SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().expect("mock user").to_string(),
            device_id: client.device_id().expect("mock device").to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        };
        MatrixClientSession {
            client,
            info,
            diagnostic_counters: koushi_diagnostics::DiagnosticCounterContext::registered(),
            search_index_directory: None,
            search_index_key: None,
            search_membership: std::sync::Arc::default(),
        }
    }

    #[test]
    fn convergence_classifier_covers_expected_sent_unrelated_and_unknown_revisions() {
        let waiting = SpaceRoleConvergenceDecision::Waiting;
        let stale = SpaceRoleConvergenceDecision::Failed(MatrixSpaceMemberRoleFailureKind::Stale);
        assert_eq!(
            classify_space_role_observation(
                Some("$expected"),
                Some("$expected"),
                "$sent",
                false,
                false
            ),
            waiting
        );
        assert_eq!(
            classify_space_role_observation(Some("$sent"), Some("$expected"), "$sent", true, true),
            SpaceRoleConvergenceDecision::Succeeded
        );
        assert_eq!(
            classify_space_role_observation(Some("$sent"), Some("$expected"), "$sent", true, false),
            stale
        );
        assert_eq!(
            classify_space_role_observation(Some("$sent"), Some("$expected"), "$sent", false, true),
            stale
        );
        assert_eq!(
            classify_space_role_observation(Some("$other"), Some("$expected"), "$sent", true, true),
            stale
        );
        assert_eq!(
            classify_space_role_observation(None, Some("$expected"), "$sent", false, false),
            waiting
        );
    }

    #[test]
    fn final_fetch_rederivation_covers_success_upgrade_and_closed_failures() {
        let stale = MatrixSpaceMemberRoleFailureKind::Stale;
        let network = MatrixSpaceMemberRoleFailureKind::Network;
        assert_eq!(
            rederive_space_role_outcome(
                true,
                stale,
                Some("$later"),
                Some("$expected"),
                "$sent",
                true
            ),
            SpaceRoleConvergenceDecision::Succeeded
        );
        assert_eq!(
            rederive_space_role_outcome(
                false,
                network,
                Some("$sent"),
                Some("$expected"),
                "$sent",
                true
            ),
            SpaceRoleConvergenceDecision::Succeeded
        );
        assert_eq!(
            rederive_space_role_outcome(
                false,
                network,
                Some("$later"),
                Some("$expected"),
                "$sent",
                true
            ),
            SpaceRoleConvergenceDecision::Succeeded
        );
        assert_eq!(
            rederive_space_role_outcome(
                false,
                network,
                Some("$expected"),
                Some("$expected"),
                "$sent",
                true
            ),
            SpaceRoleConvergenceDecision::Failed(network)
        );
        assert_eq!(
            rederive_space_role_outcome(
                false,
                network,
                Some("$sent"),
                Some("$expected"),
                "$sent",
                false
            ),
            SpaceRoleConvergenceDecision::Failed(stale)
        );
        assert_eq!(
            rederive_space_role_outcome(
                false,
                MatrixSpaceMemberRoleFailureKind::Timeout,
                None,
                Some("$expected"),
                "$sent",
                true
            ),
            SpaceRoleConvergenceDecision::Failed(MatrixSpaceMemberRoleFailureKind::Timeout)
        );
    }

    #[tokio::test]
    async fn send_space_power_levels_returns_the_mocked_event_id() {
        let server = MatrixMockServer::new().await;
        let session = session_for(&server).await;
        let room_id = room_id!("!role-send:example.org");
        let room = server.sync_joined_room(&session.client(), room_id).await;
        let event_id = event_id!("$role-send:example.org");
        server
            .mock_room_send_state()
            .for_type(StateEventType::RoomPowerLevels)
            .ok(event_id)
            .expect(1)
            .mount()
            .await;

        let mut content = RoomPowerLevelsEventContent::new(&AuthorizationRules::V1);
        content.events_default = 7.into();
        let sent = send_space_power_levels(&room, content)
            .await
            .expect("mocked state event send");
        assert_eq!(sent, event_id.to_string());
    }
}

#[cfg(test)]
mod topic_commit_tests;

mod topic_commit;

#[cfg(test)]
mod mark_all_as_read_tests {
    use matrix_sdk::{
        ruma::{
            event_id, events::RoomAccountDataEventContent,
            events::marked_unread::MarkedUnreadEventContent, room_id, user_id,
        },
        test_utils::mocks::MatrixMockServer,
    };
    use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

    use super::{MatrixClientSession, MatrixRoomMarkAllAsReadOutcome, SessionInfo};

    async fn session_for(server: &MatrixMockServer) -> MatrixClientSession {
        let client = server.client_builder().build().await;
        let info = SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().expect("mock user").to_string(),
            device_id: client.device_id().expect("mock device").to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        };
        MatrixClientSession {
            client,
            info,
            diagnostic_counters: koushi_diagnostics::DiagnosticCounterContext::registered(),
            search_index_directory: None,
            search_index_key: None,
            search_membership: std::sync::Arc::default(),
        }
    }

    /// #2216: a thread reply is the newest remote event. The unthreaded receipt
    /// must target it, which is what covers the thread and the main timeline.
    #[tokio::test]
    async fn mark_all_as_read_sends_one_unthreaded_private_receipt_at_the_thread_reply() {
        let server = MatrixMockServer::new().await;
        let session = session_for(&server).await;
        let room_id = room_id!("!room:example.test");
        let root_id = event_id!("$root:example.test");
        let reply_id = event_id!("$reply:example.test");
        let factory = EventFactory::new()
            .room(room_id)
            .sender(user_id!("@alice:example.test"));
        let root = factory
            .text_msg("thread root")
            .event_id(root_id)
            .in_thread(root_id, root_id);
        let reply = factory
            .text_msg("thread reply")
            .event_id(reply_id)
            .in_thread(root_id, reply_id);
        server
            .sync_room(
                &session.client(),
                JoinedRoomBuilder::new(room_id)
                    .add_timeline_event(root)
                    .add_timeline_event(reply),
            )
            .await;
        server.mock_send_read_markers().ok().expect(1).mount().await;

        let outcome = super::mark_room_and_threads_as_read(&session, room_id.as_str())
            .await
            .expect("room-wide read succeeds");

        assert_eq!(
            outcome,
            MatrixRoomMarkAllAsReadOutcome::ReceiptsSent {
                event_id: reply_id.to_string()
            }
        );
        let requests = server.received_requests().await.expect("captured requests");
        let read_marker_requests = requests
            .iter()
            .filter(|request| request.url.path().ends_with("/read_markers"))
            .collect::<Vec<_>>();
        assert_eq!(read_marker_requests.len(), 1);
        let body: serde_json::Value =
            serde_json::from_slice(&read_marker_requests[0].body).expect("read markers JSON body");
        assert_eq!(body["m.fully_read"], reply_id.as_str());
        assert_eq!(body["m.read.private"], reply_id.as_str());
        assert!(
            body.get("m.read").is_none(),
            "the room-wide read keeps the private receipt policy"
        );
        server.verify().await;
    }

    /// #2216: without a remote event to target, the read path still clears the
    /// room's manual unread flag instead of failing.
    #[tokio::test]
    async fn mark_all_as_read_clears_the_manual_unread_flag_without_a_remote_event() {
        let server = MatrixMockServer::new().await;
        let session = session_for(&server).await;
        let room_id = room_id!("!room:example.test");
        let factory = EventFactory::new()
            .room(room_id)
            .sender(user_id!("@alice:example.test"));
        server
            .sync_room(
                &session.client(),
                JoinedRoomBuilder::new(room_id).add_account_data(factory.marked_unread(true)),
            )
            .await;
        let room = session.client().get_room(room_id).expect("joined room");
        assert!(room.is_marked_unread());
        server
            .mock_set_room_account_data(MarkedUnreadEventContent::new(false).event_type())
            .ok()
            .expect(1)
            .mount()
            .await;

        let outcome = super::mark_room_and_threads_as_read(&session, room_id.as_str())
            .await
            .expect("room-wide read clears the flag");

        assert_eq!(outcome, MatrixRoomMarkAllAsReadOutcome::ClearedUnreadFlag);
        let requests = server.received_requests().await.expect("captured requests");
        let account_data_requests = requests
            .iter()
            .filter(|request| {
                request
                    .url
                    .path()
                    .ends_with("/account_data/m.marked_unread")
            })
            .count();
        assert_eq!(account_data_requests, 1);
        server.verify().await;
    }
}
