use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

use serde::{Deserialize, Serialize};

use super::shared::SharedMap;

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct AvatarImage {
    pub mxc_uri: String,
    pub thumbnail: AvatarThumbnailState,
}

impl fmt::Debug for AvatarImage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AvatarImage")
            .field("has_mxc_uri", &!self.mxc_uri.is_empty())
            .field("thumbnail", &self.thumbnail)
            .finish()
    }
}

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AvatarThumbnailState {
    #[default]
    NotRequested,
    Loading {
        request_id: u64,
    },
    Ready {
        source_ref: String,
        width: Option<u64>,
        height: Option<u64>,
        mime_type: Option<String>,
    },
    Failed {
        request_id: u64,
        #[serde(rename = "failureKind")]
        kind: AvatarThumbnailFailureKind,
    },
}

impl fmt::Debug for AvatarThumbnailState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRequested => formatter.debug_struct("NotRequested").finish(),
            Self::Loading { request_id } => formatter
                .debug_struct("Loading")
                .field("request_id", request_id)
                .finish(),
            Self::Ready {
                width,
                height,
                mime_type,
                ..
            } => formatter
                .debug_struct("Ready")
                .field("has_source_ref", &true)
                .field("width", width)
                .field("height", height)
                .field("mime_type", mime_type)
                .finish(),
            Self::Failed { request_id, kind } => formatter
                .debug_struct("Failed")
                .field("request_id", request_id)
                .field("kind", kind)
                .finish(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AvatarThumbnailFailureKind {
    Network,
    Forbidden,
    Unsupported,
    TooLarge,
    Sdk,
    Capacity,
}

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProfileState {
    pub own: OwnProfile,
    pub users: SharedMap<String, UserProfile>,
    /// Local-only member observations keyed by relevant room, used for
    /// people-facing receipt/Seen labels before the account-wide cache.
    #[serde(default)]
    pub room_users: SharedMap<String, SharedMap<String, UserProfile>>,
    #[serde(default)]
    pub local_aliases: BTreeMap<String, String>,
    #[serde(default)]
    pub local_alias_update: LocalUserAliasUpdateState,
    #[serde(default)]
    pub ignored_user_ids: BTreeSet<String>,
    #[serde(default)]
    pub ignored_user_update: IgnoredUserUpdateState,
    pub update: ProfileUpdateState,
}

impl fmt::Debug for ProfileState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProfileState")
            .field("has_own_display_name", &self.own.display_name.is_some())
            .field("has_own_avatar", &self.own.avatar.is_some())
            .field("user_count", &self.users.len())
            .field("room_profile_room_count", &self.room_users.len())
            .field(
                "room_profile_observation_count",
                &self.room_users.values().map(SharedMap::len).sum::<usize>(),
            )
            .field("local_alias_count", &self.local_aliases.len())
            .field("local_alias_update", &self.local_alias_update)
            .field("ignored_user_count", &self.ignored_user_ids.len())
            .field("ignored_user_update", &self.ignored_user_update)
            .field("update", &self.update)
            .finish()
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct OwnProfile {
    pub display_name: Option<String>,
    pub avatar: Option<AvatarImage>,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct UserProfile {
    pub user_id: String,
    pub display_name: Option<String>,
    #[serde(default)]
    pub display_label: String,
    #[serde(default)]
    pub original_display_label: String,
    #[serde(default)]
    pub mention_search_terms: Vec<String>,
    pub avatar: Option<AvatarImage>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileResolutionSource {
    LocalAlias,
    RelevantRoom,
    SpaceRoom,
    Payload,
    GlobalCache,
    LocalHomeserver,
    AccountName,
    Unresolved,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct ProfileResolutionInput<'a> {
    pub user_id: Option<&'a str>,
    pub local_alias: Option<&'a str>,
    pub relevant_room_label: Option<&'a str>,
    pub space_room_label: Option<&'a str>,
    pub payload_label: Option<&'a str>,
    pub cached_label: Option<&'a str>,
    pub local_homeserver_label: Option<&'a str>,
}

impl fmt::Debug for ProfileResolutionInput<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProfileResolutionInput")
            .field("has_user_id", &self.user_id.is_some())
            .field("has_local_alias", &self.local_alias.is_some())
            .field(
                "has_relevant_room_label",
                &self.relevant_room_label.is_some(),
            )
            .field("has_space_room_label", &self.space_room_label.is_some())
            .field("has_payload_label", &self.payload_label.is_some())
            .field("has_cached_label", &self.cached_label.is_some())
            .field(
                "has_local_homeserver_label",
                &self.local_homeserver_label.is_some(),
            )
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct ProfileResolution {
    pub label: String,
    pub source: ProfileResolutionSource,
}

impl fmt::Debug for ProfileResolution {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProfileResolution")
            .field("has_label", &!self.label.is_empty())
            .field("source", &self.source)
            .finish()
    }
}

/// Resolve a people-facing label in the same order for Space members and
/// receipt/Seen fallbacks. Room observations are deliberately ahead of the
/// account cache; aliases always win. A person without any display name falls
/// back to their Matrix account name (#2347), and only an id without a usable
/// account name gets the stable localized-surface fallback token.
pub fn resolve_people_label(input: ProfileResolutionInput<'_>) -> ProfileResolution {
    [
        (ProfileResolutionSource::LocalAlias, input.local_alias),
        (
            ProfileResolutionSource::RelevantRoom,
            input.relevant_room_label,
        ),
        (ProfileResolutionSource::SpaceRoom, input.space_room_label),
        (ProfileResolutionSource::Payload, input.payload_label),
        (ProfileResolutionSource::GlobalCache, input.cached_label),
        (
            ProfileResolutionSource::LocalHomeserver,
            input.local_homeserver_label,
        ),
        (
            ProfileResolutionSource::AccountName,
            input.user_id.and_then(matrix_account_name),
        ),
    ]
    .into_iter()
    .find_map(|(source, label)| {
        label
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(|label| ProfileResolution {
                label: label.to_owned(),
                source,
            })
    })
    .unwrap_or(ProfileResolution {
        label: "Unknown user".to_owned(),
        source: ProfileResolutionSource::Unresolved,
    })
}

impl fmt::Debug for UserProfile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UserProfile")
            .field("user_id", &"UserId(..)")
            .field(
                "display_name",
                &self.display_name.as_ref().map(|_| "DisplayName(..)"),
            )
            .field("display_label", &"DisplayLabel(..)")
            .field("original_display_label", &"OriginalDisplayLabel(..)")
            .field("mention_search_terms", &self.mention_search_terms.len())
            .field("has_avatar", &self.avatar.is_some())
            .finish()
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LocalUserAliasUpdateState {
    #[default]
    Idle,
    Saving {
        request_id: u64,
    },
}

impl LocalUserAliasUpdateState {
    pub fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    pub fn request_id(&self) -> Option<u64> {
        match self {
            Self::Idle => None,
            Self::Saving { request_id } => Some(*request_id),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum IgnoredUserUpdateState {
    #[default]
    Idle,
    Saving {
        request_id: u64,
    },
}

impl IgnoredUserUpdateState {
    pub fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    pub fn request_id(&self) -> Option<u64> {
        match self {
            Self::Idle => None,
            Self::Saving { request_id } => Some(*request_id),
        }
    }
}

pub fn normalize_local_user_alias(alias: Option<String>) -> Option<String> {
    alias.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    })
}

pub fn is_ignored_user(profile: &ProfileState, user_id: Option<&str>) -> bool {
    user_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .is_some_and(|id| profile.ignored_user_ids.contains(id))
}

pub fn resolve_user_display_name(
    profiles: &ProfileState,
    user_id: &str,
    upstream_display_name: Option<&str>,
    own_user_id: Option<&str>,
) -> String {
    let upstream_display_name = upstream_display_name
        .map(str::trim)
        .filter(|display_name| !display_name.is_empty());
    let display_name = upstream_display_name.or_else(|| {
        profiles
            .users
            .get(user_id)
            .and_then(|profile| profile.display_name.as_deref())
    });
    resolve_user_display_name_from_parts(
        &profiles.local_aliases,
        profiles.own.display_name.as_deref(),
        user_id,
        display_name,
        own_user_id,
    )
}

/// Resolve a people-facing label without ever synthesizing the Matrix user ID
/// as display text. Identity/detail surfaces can keep using
/// [`resolve_user_display_name`]; ordinary labels should use this helper and
/// render their localized unknown-user fallback when it returns `None`.
pub fn resolve_optional_user_display_name(
    profiles: &ProfileState,
    user_id: &str,
    upstream_display_name: Option<&str>,
    own_user_id: Option<&str>,
) -> Option<String> {
    resolve_optional_user_display_name_with_room(
        profiles,
        None,
        user_id,
        upstream_display_name,
        own_user_id,
    )
}

/// Room-aware variant of [`resolve_optional_user_display_name`] (#2246).
///
/// A room observation is a person's name in this room, so it sits ahead of the
/// account-wide cache just as it does for receipt/Seen labels. Callers that
/// know the room must use this instead of relying on the receipt path to have
/// copied the person into `profiles.users`.
pub fn resolve_optional_user_display_name_in_room(
    profiles: &ProfileState,
    room_id: &str,
    user_id: &str,
    upstream_display_name: Option<&str>,
    own_user_id: Option<&str>,
) -> Option<String> {
    let room_display_name = profiles
        .room_users
        .get(room_id)
        .and_then(|users| users.get(user_id))
        .and_then(|profile| profile.display_name.as_deref());
    resolve_optional_user_display_name_with_room(
        profiles,
        room_display_name,
        user_id,
        upstream_display_name,
        own_user_id,
    )
}

fn resolve_optional_user_display_name_with_room(
    profiles: &ProfileState,
    room_display_name: Option<&str>,
    user_id: &str,
    upstream_display_name: Option<&str>,
    own_user_id: Option<&str>,
) -> Option<String> {
    resolve_optional_user_display_name_with_room_ref(
        profiles,
        room_display_name,
        user_id,
        upstream_display_name,
        own_user_id,
    )
    .map(str::to_owned)
}

fn resolve_optional_user_display_name_with_room_ref<'a>(
    profiles: &'a ProfileState,
    room_display_name: Option<&'a str>,
    user_id: &str,
    upstream_display_name: Option<&'a str>,
    own_user_id: Option<&str>,
) -> Option<&'a str> {
    profiles
        .local_aliases
        .get(user_id)
        .map(String::as_str)
        .map(str::trim)
        .filter(|alias| !alias.is_empty())
        .or_else(|| {
            upstream_display_name
                .map(str::trim)
                .filter(|display_name| !display_name.is_empty())
        })
        .or_else(|| {
            room_display_name
                .map(str::trim)
                .filter(|display_name| !display_name.is_empty())
        })
        .or_else(|| {
            profiles
                .users
                .get(user_id)
                .and_then(|profile| profile.display_name.as_deref())
                .map(str::trim)
                .filter(|display_name| !display_name.is_empty())
        })
        .or_else(|| {
            own_user_id
                .is_some_and(|own| own == user_id)
                .then_some(profiles.own.display_name.as_deref())
                .flatten()
                .map(str::trim)
                .filter(|display_name| !display_name.is_empty())
        })
}

/// The single producer of the timeline sender label (#2215).
///
/// This is [`resolve_optional_user_display_name`] with the Matrix account-name
/// fallback: a known sender whose alias and display names are all empty is
/// labelled with the user-id localpart, never the generic unknown-user
/// placeholder. A missing or empty user id, or a value without a usable Matrix
/// localpart, still returns `None`, so the renderer keeps its localized
/// placeholder.
pub fn resolve_timeline_user_display_label(
    profiles: &ProfileState,
    user_id: &str,
    upstream_display_name: Option<&str>,
    own_user_id: Option<&str>,
) -> Option<String> {
    let user_id = user_id.trim();
    if user_id.is_empty() {
        return None;
    }
    resolve_optional_user_display_name(profiles, user_id, upstream_display_name, own_user_id)
        .or_else(|| matrix_account_name(user_id).map(str::to_owned))
}

/// Room-aware variant of [`resolve_timeline_user_display_label`] (#2246).
///
/// This is the same single producer with the room's observed member name as the
/// fallback between the payload hint and the account-wide cache. The timeline
/// projection uses it for reaction senders, whose names the compact receipt
/// path did not necessarily copy into `profiles.users`.
pub fn resolve_timeline_user_display_label_in_room(
    profiles: &ProfileState,
    room_id: &str,
    user_id: &str,
    upstream_display_name: Option<&str>,
    own_user_id: Option<&str>,
) -> Option<String> {
    let user_id = user_id.trim();
    if user_id.is_empty() {
        return None;
    }
    resolve_optional_user_display_name_in_room(
        profiles,
        room_id,
        user_id,
        upstream_display_name,
        own_user_id,
    )
    .or_else(|| matrix_account_name(user_id).map(str::to_owned))
}

/// The genuine upstream display-name hint a producer supplied for a sender, or
/// `None` when it had none (#2367).
///
/// Some producers (local-echo latest events, pending sends) place the sender's
/// own Matrix ID in their name field. That is a placeholder, not a name: passed
/// to the resolver as an upstream hint it would outrank the room member's real
/// name. An empty, whitespace-only, or id-equal value is therefore no hint.
pub fn genuine_sender_name_hint<'a>(user_id: &str, hint: Option<&'a str>) -> Option<&'a str> {
    let user_id = user_id.trim();
    hint.map(str::trim)
        .filter(|hint| !hint.is_empty() && *hint != user_id)
}

/// The single sender-label policy for already-published timeline-derived rows
/// (#2367): Activity Recent rows and the timeline's profile-change patches.
///
/// `hint` is the producer's raw upstream display-name hint; a missing hint is
/// `None`, never a synthesized id. The label then resolves through
/// [`resolve_timeline_user_display_label_in_room`] (local alias, genuine hint,
/// room member name, account-wide name, own profile, account-name fallback).
/// Without a sender id, only a genuine hint can label the row.
pub fn resolve_sender_label(
    profiles: &ProfileState,
    room_id: Option<&str>,
    sender_id: Option<&str>,
    hint: Option<&str>,
    own_user_id: Option<&str>,
) -> Option<String> {
    resolve_sender_label_ref(profiles, room_id, sender_id, hint, own_user_id).map(str::to_owned)
}

/// Borrowing form of [`resolve_sender_label`], for callers that only compare
/// a published label with the policy's current answer.
pub fn resolve_sender_label_ref<'a>(
    profiles: &'a ProfileState,
    room_id: Option<&str>,
    sender_id: Option<&'a str>,
    hint: Option<&'a str>,
    own_user_id: Option<&str>,
) -> Option<&'a str> {
    let Some(sender_id) = sender_id.map(str::trim).filter(|id| !id.is_empty()) else {
        return hint.map(str::trim).filter(|hint| !hint.is_empty());
    };
    let hint = genuine_sender_name_hint(sender_id, hint);
    let room_display_name = room_id
        .and_then(|room_id| profiles.room_users.get(room_id))
        .and_then(|users| users.get(sender_id))
        .and_then(|profile| profile.display_name.as_deref());
    resolve_optional_user_display_name_with_room_ref(
        profiles,
        room_display_name,
        sender_id,
        hint,
        own_user_id,
    )
    .or_else(|| matrix_account_name(sender_id))
}

/// The Matrix account name for a user id: its localpart.
///
/// Timeline labels use this after the alias/upstream/own-profile resolution
/// fails, so a sender without a display name is still shown as the person's
/// account name rather than a generic unknown-user label (#2215). A value
/// without both a localpart and a server name has no usable identity and
/// returns `None`, so callers keep their localized placeholder.
pub fn matrix_account_name(user_id: &str) -> Option<&str> {
    let (localpart, server_name) = user_id.trim().strip_prefix('@')?.split_once(':')?;
    (!localpart.is_empty() && !server_name.is_empty()).then_some(localpart)
}

pub fn original_user_display_name(
    profiles: &ProfileState,
    user_id: &str,
    upstream_display_name: Option<&str>,
    own_user_id: Option<&str>,
) -> String {
    let upstream_display_name = upstream_display_name
        .map(str::trim)
        .filter(|display_name| !display_name.is_empty());
    let display_name = upstream_display_name.or_else(|| {
        profiles
            .users
            .get(user_id)
            .and_then(|profile| profile.display_name.as_deref())
    });
    original_user_display_name_from_parts(
        profiles.own.display_name.as_deref(),
        user_id,
        display_name,
        own_user_id,
    )
}

pub fn refresh_profile_user_display_projection(
    profiles: &mut ProfileState,
    own_user_id: Option<&str>,
) {
    let local_aliases = &profiles.local_aliases;
    let own_display_name = profiles.own.display_name.as_deref();
    let mut refreshed = Vec::new();
    for (user_id, profile) in &profiles.users {
        let original_display_label = original_user_display_name_from_parts(
            own_display_name,
            user_id,
            profile.display_name.as_deref(),
            own_user_id,
        );
        let display_label = resolve_user_display_name_from_parts(
            local_aliases,
            own_display_name,
            user_id,
            profile.display_name.as_deref(),
            own_user_id,
        );
        let mention_search_terms = user_mention_search_terms(
            display_label.clone(),
            original_display_label.clone(),
            user_id,
        );
        if profile.mention_search_terms != mention_search_terms
            || profile.original_display_label != original_display_label
            || profile.display_label != display_label
        {
            refreshed.push((
                user_id.clone(),
                display_label,
                original_display_label,
                mention_search_terms,
            ));
        }
    }
    for (user_id, display_label, original_display_label, mention_search_terms) in refreshed {
        if let Some(profile) = profiles.users.get_mut(&user_id) {
            profile.display_label = display_label;
            profile.original_display_label = original_display_label;
            profile.mention_search_terms = mention_search_terms;
        }
    }
}

pub fn refresh_room_settings_member_display_projection(
    settings: &mut super::room_management::RoomSettingsSnapshot,
    profiles: &ProfileState,
    own_user_id: Option<&str>,
) -> bool {
    let mut changed = false;
    for member in &mut settings.members {
        let display_label = resolve_user_display_name(
            profiles,
            &member.user_id,
            member.display_name.as_deref(),
            own_user_id,
        );
        let original_display_label = original_user_display_name(
            profiles,
            &member.user_id,
            member.display_name.as_deref(),
            own_user_id,
        );
        if member.display_label != display_label
            || member.original_display_label != original_display_label
        {
            member.display_label = display_label;
            member.original_display_label = original_display_label;
            changed = true;
        }
    }
    changed
}

pub fn refresh_room_summary_display_projection(
    rooms: &mut [super::room::RoomSummary],
    profiles: &ProfileState,
    own_user_id: Option<&str>,
) -> bool {
    let mut changed = false;
    for room in rooms {
        let (display_label, original_display_label, display_label_placeholder) =
            projected_room_summary_display_labels(room, profiles, own_user_id);
        let avatar = projected_room_summary_avatar(room, profiles);
        if room.display_label != display_label
            || room.original_display_label != original_display_label
            || room.display_label_placeholder != display_label_placeholder
            || room.avatar != avatar
        {
            room.display_label = display_label;
            room.original_display_label = original_display_label;
            room.display_label_placeholder = display_label_placeholder;
            room.avatar = avatar;
            changed = true;
        }
    }
    changed
}

pub fn refresh_room_summary_display_projection_shared(
    rooms: &mut crate::state::SharedVec<super::room::RoomSummary>,
    profiles: &ProfileState,
    own_user_id: Option<&str>,
) -> bool {
    let mut changed = false;
    for index in 0..rooms.len() {
        let Some(current) = rooms.get(index) else {
            continue;
        };
        let (display_label, original_display_label, display_label_placeholder) =
            projected_room_summary_display_labels(current, profiles, own_user_id);
        let avatar = projected_room_summary_avatar(current, profiles);
        if current.display_label != display_label
            || current.original_display_label != original_display_label
            || current.display_label_placeholder != display_label_placeholder
            || current.avatar != avatar
        {
            let Some(room) = rooms.get_mut(index) else {
                continue;
            };
            room.display_label = display_label;
            room.original_display_label = original_display_label;
            room.display_label_placeholder = display_label_placeholder;
            room.avatar = avatar;
            changed = true;
        }
    }
    changed
}

fn projected_room_summary_display_labels(
    room: &super::room::RoomSummary,
    profiles: &ProfileState,
    own_user_id: Option<&str>,
) -> (String, String, Option<super::room::RoomNamePlaceholder>) {
    if room.is_dm
        && room.dm_user_ids.len() == 1
        && let Some(user_id) = room.dm_user_ids.first()
    {
        // #1050: the SDK's English empty-room name is not a member name; let
        // the member's profile (room-scoped first, then account-wide) or
        // identity fallback label the DM instead.
        let upstream = room
            .display_name_placeholder
            .is_none()
            .then_some(room.display_name.as_str())
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .or_else(|| {
                profiles
                    .room_users
                    .get(&room.room_id)
                    .and_then(|users| users.get(user_id))
                    .and_then(|profile| profile.display_name.as_deref())
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
            });
        return (
            resolve_user_display_name(profiles, user_id, upstream, own_user_id),
            original_user_display_name(profiles, user_id, upstream, own_user_id),
            None,
        );
    }

    let display_label = if room.display_name.trim().is_empty() {
        room.room_id.clone()
    } else {
        room.display_name.trim().to_owned()
    };
    (
        display_label.clone(),
        display_label,
        room.display_name_placeholder.clone(),
    )
}

fn projected_room_summary_avatar(
    room: &super::room::RoomSummary,
    profiles: &ProfileState,
) -> Option<AvatarImage> {
    if room.is_dm
        && room.dm_user_ids.len() == 1
        && let Some(user_id) = room.dm_user_ids.first()
        && let Some(profile) = profiles.users.get(user_id)
    {
        return profile.avatar.clone().or_else(|| room.avatar.clone());
    }

    room.avatar.clone()
}

pub(crate) fn resolve_user_display_name_from_parts(
    local_aliases: &BTreeMap<String, String>,
    own_display_name: Option<&str>,
    user_id: &str,
    upstream_display_name: Option<&str>,
    own_user_id: Option<&str>,
) -> String {
    local_aliases
        .get(user_id)
        .filter(|alias| !alias.trim().is_empty())
        .cloned()
        .or_else(|| {
            upstream_display_name
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        })
        .or_else(|| {
            own_user_id
                .filter(|own| *own == user_id)
                .and(own_display_name)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| user_id.to_owned())
}

pub(crate) fn original_user_display_name_from_parts(
    own_display_name: Option<&str>,
    user_id: &str,
    upstream_display_name: Option<&str>,
    own_user_id: Option<&str>,
) -> String {
    upstream_display_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            own_user_id
                .filter(|own| *own == user_id)
                .and(own_display_name)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| user_id.to_owned())
}

fn user_mention_search_terms(
    display_label: String,
    original_display_label: String,
    user_id: &str,
) -> Vec<String> {
    let mut terms = Vec::new();
    push_unique_search_term(&mut terms, display_label);
    push_unique_search_term(&mut terms, original_display_label);
    push_unique_search_term(&mut terms, user_id.to_owned());
    terms
}

fn push_unique_search_term(terms: &mut Vec<String>, term: String) {
    if !terms.iter().any(|existing| existing == &term) {
        terms.push(term);
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ProfileUpdateState {
    #[default]
    Idle,
    SettingDisplayName {
        request_id: u64,
        display_name: Option<String>,
    },
    SettingAvatar {
        request_id: u64,
        mime_type: String,
        byte_count: u64,
    },
}

impl ProfileUpdateState {
    pub fn request_id(&self) -> Option<u64> {
        match self {
            Self::Idle => None,
            Self::SettingDisplayName { request_id, .. }
            | Self::SettingAvatar { request_id, .. } => Some(*request_id),
        }
    }

    pub fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ProfileUpdateRequest {
    SetDisplayName { display_name: Option<String> },
    SetAvatar { mime_type: String, byte_count: u64 },
}

#[cfg(test)]
mod tests {
    use super::{ProfileState, matrix_account_name, resolve_timeline_user_display_label};

    #[test]
    fn matrix_account_name_uses_the_localpart_only_for_a_usable_id() {
        assert_eq!(matrix_account_name("@alice:example.invalid"), Some("alice"));
        assert_eq!(matrix_account_name(" @bob:example.invalid "), Some("bob"));
        // Values that cannot supply a localpart and a server name have no
        // usable identity, so the renderer keeps its localized placeholder.
        assert_eq!(matrix_account_name("not-a-user-id"), None);
        assert_eq!(matrix_account_name("@nohomeserver"), None);
        assert_eq!(matrix_account_name("@:example.invalid"), None);
        assert_eq!(matrix_account_name("@alice:"), None);
    }

    #[test]
    fn timeline_display_label_is_the_single_account_name_fallback() {
        let mut profiles = ProfileState::default();
        profiles
            .local_aliases
            .insert("@aliased:example.invalid".to_owned(), "Alias".to_owned());

        // An alias or display name still wins.
        assert_eq!(
            resolve_timeline_user_display_label(
                &profiles,
                "@aliased:example.invalid",
                Some("Upstream"),
                None,
            )
            .as_deref(),
            Some("Alias")
        );
        assert_eq!(
            resolve_timeline_user_display_label(
                &profiles,
                "@upstream:example.invalid",
                Some("Upstream"),
                None,
            )
            .as_deref(),
            Some("Upstream")
        );

        // No usable name: the account name (localpart) is the fallback.
        assert_eq!(
            resolve_timeline_user_display_label(
                &profiles,
                "@builder-bot:example.invalid",
                None,
                None,
            )
            .as_deref(),
            Some("builder-bot")
        );

        // No usable identity at all: keep the localized placeholder.
        assert_eq!(
            resolve_timeline_user_display_label(&profiles, "   ", None, None),
            None
        );
    }
}
