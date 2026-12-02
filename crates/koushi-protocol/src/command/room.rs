use std::fmt;

use serde::{Deserialize, Serialize};

use crate::ids::{AccountKey, RequestId};
use koushi_state::{
    CreateRoomAccessSeed, DirectoryQuery, InviteScopeSelection, RoomAccessDraftScope,
    RoomAccessPolicy, RoomHistoryVisibility, RoomJoinRule, RoomModerationAction, RoomSettingChange,
    RoomTagKind,
};

/// A typed mutation of the Rust-owned access/history draft (#1177).
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RoomAccessDraftCommand {
    Rule {
        scope: RoomAccessDraftScope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rule: Option<RoomJoinRule>,
    },
    AllowTargets {
        scope: RoomAccessDraftScope,
        #[serde(default)]
        allow_targets: Vec<String>,
    },
    /// Apply one target edit against the draft's current target set (#1177).
    ToggleAllowTarget {
        scope: RoomAccessDraftScope,
        target: String,
        selected: bool,
    },
    History {
        scope: RoomAccessDraftScope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        history: Option<RoomHistoryVisibility>,
    },
    Reset {
        scope: RoomAccessDraftScope,
    },
    /// Admit a new editor lifetime for `scope` (#1177). The create variant seeds
    /// the effective selection from the legacy preset before target editing.
    Open {
        scope: RoomAccessDraftScope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        create: Option<CreateRoomAccessSeed>,
    },
}

impl fmt::Debug for RoomAccessDraftCommand {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rule { scope, rule } => formatter
                .debug_struct("Rule")
                .field("scope", scope)
                .field("rule", rule)
                .finish(),
            Self::AllowTargets {
                scope,
                allow_targets,
                ..
            } => formatter
                .debug_struct("AllowTargets")
                .field("scope", scope)
                .field("allow_target_count", &allow_targets.len())
                .finish(),
            Self::ToggleAllowTarget {
                scope, selected, ..
            } => formatter
                .debug_struct("ToggleAllowTarget")
                .field("scope", scope)
                .field("selected", selected)
                .finish(),
            Self::History { scope, history } => formatter
                .debug_struct("History")
                .field("scope", scope)
                .field("history", history)
                .finish(),
            Self::Reset { scope } => formatter
                .debug_struct("Reset")
                .field("scope", scope)
                .finish(),
            Self::Open { scope, create } => formatter
                .debug_struct("Open")
                .field("scope", scope)
                .field("create", &create.is_some())
                .finish(),
        }
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateRoomOptions {
    pub name: String,
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub alias_localpart: Option<String>,
    #[serde(default)]
    pub encrypted: bool,
    #[serde(default)]
    pub invited_only: bool,
    #[serde(default)]
    pub visibility: CreateRoomVisibility,
    #[serde(default)]
    pub parent_space: Option<CreateRoomParentSpace>,
    /// An explicit access policy (#1177): the join rule and the selected
    /// membership allow Spaces. `None` keeps the legacy visibility/invite-only
    /// presets. An explicitly selected allow Space need not be the attachment
    /// Space and never writes an `m.space.child`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_policy: Option<RoomAccessPolicy>,
    /// An explicit history visibility (#1177). `None` keeps the legacy
    /// private-in-Space `invited` default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<RoomHistoryVisibility>,
}

impl fmt::Debug for CreateRoomOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CreateRoomOptions")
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
            .field("parent_space", &self.parent_space)
            .field("access_policy", &self.access_policy)
            .field("history", &self.history)
            .finish()
    }
}

/// Owned by `koushi-state`, whose create-room defaults (#1023) use it.
pub use koushi_state::CreateRoomVisibility;

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
/// The Space a new room is created in. Core derives the routing for both
/// relationship events from the SDK (#1007); room version 12 Space IDs carry
/// no server name for a renderer to extract.
pub struct CreateRoomParentSpace {
    pub space_id: String,
}

impl fmt::Debug for CreateRoomParentSpace {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CreateRoomParentSpace")
            .field("space_id", &"RoomId(..)")
            .finish()
    }
}

/// What `StartDirectMessage` does when the user has no reusable direct chat
/// with the target (#1494).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DirectMessageMissingPolicy {
    /// Create one (the SDK's get-or-create).
    #[default]
    Create,
    /// Create nothing and report `RoomEvent::DirectMessageMissing`.
    Report,
}

pub enum RoomCommand {
    RequestHistoryKeys {
        request_id: RequestId,
        room_id: String,
        force_all: bool,
    },
    CreateRoom {
        request_id: RequestId,
        options: CreateRoomOptions,
    },
    CreatePublicDirectoryRoom {
        request_id: RequestId,
        name: String,
        alias_localpart: String,
    },
    CreateSpace {
        request_id: RequestId,
        name: String,
    },
    /// Start an advisory availability check of a create-room address local
    /// part on the account's server (#1006). It replaces any earlier check;
    /// the result is `AppState.room_address_availability`, never a
    /// reservation.
    CheckRoomAddressAvailability {
        request_id: RequestId,
        alias_localpart: String,
    },
    /// Cancel the advisory check (the create dialog closed or the address
    /// no longer needs one).
    ClearRoomAddressAvailability {
        request_id: RequestId,
    },
    /// Link a joined room under a joined Space. Core derives the `via`
    /// routing from the SDK (room version 12 IDs carry no server name).
    SetSpaceChild {
        request_id: RequestId,
        space_id: String,
        child_room_id: String,
    },
    /// Issue #1410: set the `suggested` flag of a Space's `m.space.child`,
    /// keeping every other field of the event.
    SetSpaceChildSuggested {
        request_id: RequestId,
        space_id: String,
        child_room_id: String,
        suggested: bool,
    },
    /// Issue #1410: accept the one-time suggested-rooms offer. Core replaces
    /// `room_ids` with the offer it holds, so a caller cannot widen it.
    JoinSuggestedSpaceRooms {
        request_id: RequestId,
        space_id: String,
        room_ids: Vec<String>,
    },
    /// Issue #1410: skip the suggested-rooms offer, or close its results.
    DismissSuggestedSpaceRooms {
        request_id: RequestId,
        space_id: String,
    },
    InviteUser {
        request_id: RequestId,
        room_id: String,
        user_id: String,
    },
    LoadSpaceMembers {
        request_id: RequestId,
        space_id: String,
        generation: u64,
    },
    /// Issue #961: fetch every child room the Space advertises, with the
    /// account's membership in each.
    LoadSpaceChildren {
        request_id: RequestId,
        space_id: String,
        generation: u64,
    },
    InviteUserToSpace {
        request_id: RequestId,
        space_id: String,
        user_id: String,
        generation: u64,
    },
    CancelSpaceInvite {
        request_id: RequestId,
        space_id: String,
        user_id: String,
        generation: u64,
    },
    InviteTargets {
        request_id: RequestId,
        room_id: String,
        user_ids: Vec<String>,
        scope: InviteScopeSelection,
    },
    AcceptInvite {
        request_id: RequestId,
        room_id: String,
    },
    DeclineInvite {
        request_id: RequestId,
        room_id: String,
    },
    StartDirectMessage {
        request_id: RequestId,
        user_id: String,
        missing: DirectMessageMissingPolicy,
    },
    JoinRoom {
        request_id: RequestId,
        room_id: String,
    },
    LeaveRoom {
        request_id: RequestId,
        room_id: String,
    },
    /// Leave a Space, first leaving the chosen joined child rooms. Core admits
    /// only `child_room_ids` that are current leave candidates of the Space.
    LeaveSpace {
        request_id: RequestId,
        space_id: String,
        child_room_ids: Vec<String>,
    },
    ForgetRoom {
        request_id: RequestId,
        room_id: String,
    },
    SetTag {
        request_id: RequestId,
        room_id: String,
        tag: RoomTagKind,
        order: Option<f64>,
    },
    RemoveTag {
        request_id: RequestId,
        room_id: String,
        tag: RoomTagKind,
    },
    PinEvent {
        request_id: RequestId,
        room_id: String,
        event_id: String,
    },
    UnpinEvent {
        request_id: RequestId,
        room_id: String,
        event_id: String,
    },
    QueryDirectory {
        request_id: RequestId,
        query: DirectoryQuery,
    },
    PreviewJoinTarget {
        request_id: RequestId,
        /// `#alias:server` or `!id:server`.
        room_id_or_alias: String,
        /// Servers to try when the homeserver does not already know the room.
        via_servers: Vec<String>,
    },
    DismissDirectoryPreview {
        request_id: RequestId,
    },
    JoinDirectoryRoom {
        request_id: RequestId,
        /// `#alias:server` or `!id:server`.
        room_id_or_alias: String,
        /// Servers to try when the homeserver does not already know the room.
        via_servers: Vec<String>,
    },
    LoadRoomSettings {
        request_id: RequestId,
        room_id: String,
    },
    /// Mutate the Rust-owned access/history draft (#1177). The reducer applies
    /// the mutation only for the currently loaded scope; there is no result
    /// event beyond the updated snapshot.
    SetRoomAccessDraft {
        request_id: RequestId,
        command: RoomAccessDraftCommand,
    },
    QueryMentionCandidates {
        request_id: RequestId,
        account_key: AccountKey,
        room_id: String,
        surface: koushi_state::MentionSurface,
        query: String,
    },
    UpdateRoomSetting {
        request_id: RequestId,
        room_id: String,
        change: RoomSettingChange,
    },
    ModerateRoomMember {
        request_id: RequestId,
        room_id: String,
        target_user_id: String,
        action: RoomModerationAction,
        reason: Option<String>,
    },
    UpdateRoomMemberRole {
        request_id: RequestId,
        room_id: String,
        target_user_id: String,
        power_level: i64,
    },
    UpdateSpaceMemberRole {
        request_id: RequestId,
        space_id: String,
        user_id: String,
        generation: u64,
        expected_power_levels_revision: Option<String>,
        expected_power_level: i64,
        power_level: i64,
        confirmed: bool,
    },
    SelectSpace {
        request_id: RequestId,
        space_id: Option<String>,
    },
    /// The complete visible Space rail order. Core writes it as the Spaces'
    /// `m.space_order` account data, shared with Element.
    ReorderSpaces {
        request_id: RequestId,
        space_ids: Vec<String>,
    },
    /// User-intent lane: room selection is request-id correlated and must be
    /// routed through the reliable command path, not a drop-on-full background
    /// queue.
    SelectRoom {
        request_id: RequestId,
        room_id: String,
    },
    MarkRoomAsRead {
        request_id: RequestId,
        room_id: String,
        event_id: String,
    },
    /// #2216: mark the whole conversation read, including threads this device
    /// never opened. Rust resolves the main and per-thread boundaries and sends
    /// private receipts, so the renderer supplies no event id.
    MarkRoomAndThreadsAsRead {
        request_id: RequestId,
        room_id: String,
    },
    MarkRoomAsUnread {
        request_id: RequestId,
        room_id: String,
        unread: bool,
    },
    /// Debug control: discard the current outbound Megolm key. The next
    /// ordinary encrypted send creates and shares the replacement.
    ForceRotateOutboundSession {
        request_id: RequestId,
        room_id: String,
    },
    SetRoomNotificationMode {
        request_id: RequestId,
        room_id: String,
        mode: koushi_state::RoomNotificationMode,
    },
    ReportContent {
        request_id: RequestId,
        room_id: String,
        event_id: String,
        reason: Option<String>,
    },
    ReportRoom {
        request_id: RequestId,
        room_id: String,
        reason: String,
    },
}

impl fmt::Debug for RoomCommand {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RequestHistoryKeys {
                request_id,
                force_all,
                ..
            } => formatter
                .debug_struct("RequestHistoryKeys")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("force_all", force_all)
                .finish(),
            Self::CreateRoom {
                request_id,
                options,
                ..
            } => formatter
                .debug_struct("CreateRoom")
                .field("request_id", request_id)
                .field("name", &"RoomName(..)")
                .field("encrypted", &options.encrypted)
                .field("visibility", &options.visibility)
                .field("has_topic", &options.topic.is_some())
                .field("has_alias_localpart", &options.alias_localpart.is_some())
                .field("has_parent_space", &options.parent_space.is_some())
                .finish(),
            Self::CreatePublicDirectoryRoom { request_id, .. } => formatter
                .debug_struct("CreatePublicDirectoryRoom")
                .field("request_id", request_id)
                .field("name", &"RoomName(..)")
                .field("alias_localpart", &"RoomAliasLocalpart(..)")
                .finish(),
            Self::CreateSpace { request_id, .. } => formatter
                .debug_struct("CreateSpace")
                .field("request_id", request_id)
                .field("name", &"RoomName(..)")
                .finish(),
            Self::CheckRoomAddressAvailability { request_id, .. } => formatter
                .debug_struct("CheckRoomAddressAvailability")
                .field("request_id", request_id)
                .field("alias_localpart", &"[redacted]")
                .finish(),
            Self::ClearRoomAddressAvailability { request_id } => formatter
                .debug_struct("ClearRoomAddressAvailability")
                .field("request_id", request_id)
                .finish(),
            Self::SetSpaceChild { request_id, .. } => formatter
                .debug_struct("SetSpaceChild")
                .field("request_id", request_id)
                .field("space_id", &"RoomId(..)")
                .field("child_room_id", &"RoomId(..)")
                .finish(),
            Self::SetSpaceChildSuggested {
                request_id,
                suggested,
                ..
            } => formatter
                .debug_struct("SetSpaceChildSuggested")
                .field("request_id", request_id)
                .field("space_id", &"RoomId(..)")
                .field("child_room_id", &"RoomId(..)")
                .field("suggested", suggested)
                .finish(),
            Self::JoinSuggestedSpaceRooms {
                request_id,
                room_ids,
                ..
            } => formatter
                .debug_struct("JoinSuggestedSpaceRooms")
                .field("request_id", request_id)
                .field("space_id", &"RoomId(..)")
                .field(
                    "room_ids",
                    &format_args!("[RoomId(..); {}]", room_ids.len()),
                )
                .finish(),
            Self::DismissSuggestedSpaceRooms { request_id, .. } => formatter
                .debug_struct("DismissSuggestedSpaceRooms")
                .field("request_id", request_id)
                .field("space_id", &"RoomId(..)")
                .finish(),
            Self::InviteUser { request_id, .. } => formatter
                .debug_struct("InviteUser")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("user_id", &"UserId(..)")
                .finish(),
            Self::LoadSpaceMembers {
                request_id,
                generation,
                ..
            } => formatter
                .debug_struct("LoadSpaceMembers")
                .field("request_id", request_id)
                .field("space_id", &"RoomId(..)")
                .field("generation", generation)
                .finish(),
            Self::LoadSpaceChildren {
                request_id,
                generation,
                ..
            } => formatter
                .debug_struct("LoadSpaceChildren")
                .field("request_id", request_id)
                .field("space_id", &"RoomId(..)")
                .field("generation", generation)
                .finish(),
            Self::InviteUserToSpace {
                request_id,
                generation,
                ..
            } => formatter
                .debug_struct("InviteUserToSpace")
                .field("request_id", request_id)
                .field("space_id", &"RoomId(..)")
                .field("user_id", &"UserId(..)")
                .field("generation", generation)
                .finish(),
            Self::CancelSpaceInvite {
                request_id,
                generation,
                ..
            } => formatter
                .debug_struct("CancelSpaceInvite")
                .field("request_id", request_id)
                .field("space_id", &"RoomId(..)")
                .field("user_id", &"UserId(..)")
                .field("generation", generation)
                .finish(),
            Self::InviteTargets {
                request_id,
                user_ids,
                scope,
                ..
            } => formatter
                .debug_struct("InviteTargets")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("user_count", &user_ids.len())
                .field("scope", scope)
                .finish(),
            Self::AcceptInvite { request_id, .. } => formatter
                .debug_struct("AcceptInvite")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .finish(),
            Self::DeclineInvite { request_id, .. } => formatter
                .debug_struct("DeclineInvite")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .finish(),
            Self::StartDirectMessage {
                request_id,
                missing,
                ..
            } => formatter
                .debug_struct("StartDirectMessage")
                .field("request_id", request_id)
                .field("user_id", &"UserId(..)")
                .field("missing", missing)
                .finish(),
            Self::JoinRoom { request_id, .. } => formatter
                .debug_struct("JoinRoom")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .finish(),
            Self::LeaveRoom { request_id, .. } => formatter
                .debug_struct("LeaveRoom")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .finish(),
            Self::LeaveSpace {
                request_id,
                child_room_ids,
                ..
            } => formatter
                .debug_struct("LeaveSpace")
                .field("request_id", request_id)
                .field("space_id", &"RoomId(..)")
                .field("child_room_count", &child_room_ids.len())
                .finish(),
            Self::ForgetRoom { request_id, .. } => formatter
                .debug_struct("ForgetRoom")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .finish(),
            Self::SetTag {
                request_id,
                tag,
                order,
                ..
            } => formatter
                .debug_struct("SetTag")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("tag", tag)
                .field("order", order)
                .finish(),
            Self::RemoveTag {
                request_id, tag, ..
            } => formatter
                .debug_struct("RemoveTag")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("tag", tag)
                .finish(),
            Self::PinEvent { request_id, .. } => formatter
                .debug_struct("PinEvent")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("event_id", &"EventId(..)")
                .finish(),
            Self::UnpinEvent { request_id, .. } => formatter
                .debug_struct("UnpinEvent")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("event_id", &"EventId(..)")
                .finish(),
            Self::QueryDirectory { request_id, query } => formatter
                .debug_struct("QueryDirectory")
                .field("request_id", request_id)
                .field("term", &query.term.as_ref().map(|_| "DirectoryQuery(..)"))
                .field(
                    "server_name",
                    &query.server_name.as_ref().map(|_| "ServerName(..)"),
                )
                .field("limit", &query.limit)
                .field("since", &query.since.as_ref().map(|_| "PageToken(..)"))
                .finish(),
            Self::PreviewJoinTarget {
                request_id,
                via_servers,
                ..
            } => formatter
                .debug_struct("PreviewJoinTarget")
                .field("request_id", request_id)
                .field("room_id_or_alias", &"RoomIdOrAlias(..)")
                .field("via_server_count", &via_servers.len())
                .finish(),
            Self::DismissDirectoryPreview { request_id } => formatter
                .debug_struct("DismissDirectoryPreview")
                .field("request_id", request_id)
                .finish(),
            Self::JoinDirectoryRoom { request_id, .. } => formatter
                .debug_struct("JoinDirectoryRoom")
                .field("request_id", request_id)
                .field("alias", &"RoomAlias(..)")
                .field("via_server", &"ServerName(..)")
                .finish(),
            Self::LoadRoomSettings { request_id, .. } => formatter
                .debug_struct("LoadRoomSettings")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .finish(),
            Self::SetRoomAccessDraft {
                request_id,
                command,
                ..
            } => formatter
                .debug_struct("SetRoomAccessDraft")
                .field("request_id", request_id)
                .field("command", command)
                .finish(),
            Self::QueryMentionCandidates {
                request_id,
                surface,
                ..
            } => formatter
                .debug_struct("QueryMentionCandidates")
                .field("request_id", request_id)
                .field("surface", surface)
                .finish(),
            Self::UpdateRoomSetting {
                request_id, change, ..
            } => formatter
                .debug_struct("UpdateRoomSetting")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("change", change)
                .finish(),
            Self::ModerateRoomMember {
                request_id, action, ..
            } => formatter
                .debug_struct("ModerateRoomMember")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("target_user_id", &"UserId(..)")
                .field("action", action)
                .field("reason", &"ModerationReason(..)")
                .finish(),
            Self::UpdateRoomMemberRole {
                request_id,
                power_level,
                ..
            } => formatter
                .debug_struct("UpdateRoomMemberRole")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("target_user_id", &"UserId(..)")
                .field("power_level", power_level)
                .finish(),
            Self::UpdateSpaceMemberRole {
                request_id,
                generation,
                expected_power_level,
                power_level,
                confirmed,
                ..
            } => formatter
                .debug_struct("UpdateSpaceMemberRole")
                .field("request_id", request_id)
                .field("space_id", &"RoomId(..)")
                .field("user_id", &"UserId(..)")
                .field("generation", generation)
                .field("expected_power_levels_revision", &"EventId(..)")
                .field("expected_power_level", expected_power_level)
                .field("power_level", power_level)
                .field("confirmed", confirmed)
                .finish(),
            Self::SelectSpace {
                request_id,
                space_id,
            } => formatter
                .debug_struct("SelectSpace")
                .field("request_id", request_id)
                .field("space_id", &space_id.as_ref().map(|_| "RoomId(..)"))
                .finish(),
            Self::ReorderSpaces { request_id, .. } => formatter
                .debug_struct("ReorderSpaces")
                .field("request_id", request_id)
                .field("space_ids", &"Vec<RoomId>(..)")
                .finish(),
            Self::SelectRoom { request_id, .. } => formatter
                .debug_struct("SelectRoom")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .finish(),
            Self::MarkRoomAsRead {
                request_id,
                room_id: _,
                ..
            } => formatter
                .debug_struct("MarkRoomAsRead")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("event_id", &"EventId(..)")
                .finish(),
            Self::MarkRoomAndThreadsAsRead {
                request_id,
                room_id: _,
            } => formatter
                .debug_struct("MarkRoomAndThreadsAsRead")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .finish(),
            Self::MarkRoomAsUnread {
                request_id,
                room_id: _,
                unread,
            } => formatter
                .debug_struct("MarkRoomAsUnread")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("unread", unread)
                .finish(),
            Self::ForceRotateOutboundSession { request_id, .. } => formatter
                .debug_struct("ForceRotateOutboundSession")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .finish(),
            Self::SetRoomNotificationMode {
                request_id,
                room_id: _,
                mode,
            } => formatter
                .debug_struct("SetRoomNotificationMode")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("mode", mode)
                .finish(),
            Self::ReportContent { request_id, .. } => formatter
                .debug_struct("ReportContent")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("event_id", &"EventId(..)")
                .field("reason", &"ReportReason(..)")
                .finish(),
            Self::ReportRoom { request_id, .. } => formatter
                .debug_struct("ReportRoom")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("reason", &"ReportReason(..)")
                .finish(),
        }
    }
}

#[cfg(test)]
mod tests;
