//! Data-transfer objects: Rust → TypeScript serialization contract.
//!
//! `FrontendDesktopSnapshot` is built from `AppStateSnapshot` (the core state
//! projection). Timeline items and thread messages are REMOVED from the
//! snapshot in Phase 7; they flow as `CoreEvent::Timeline` diffs over
//! `koushi-desktop://event`. The TS types.ts contract keeps `timeline` and
//! `thread` fields for backward compat; the adapter now always sends `[]` /
//! `null` and the React timeline store populates them from events.
//!
//! References: overview.md "Async rule 4" — timeline items never in AppState.

use std::collections::BTreeMap;
use std::fmt;

use koushi_protocol::{
    CoreCommandAdmission, RequestId, RoomLiveSignalMetadata, ScopedReceiptSummaryChanges,
    StateDelta, VersionedAppStateSnapshot,
};
use koushi_state::{
    AccountManagementCapabilities, AccountManagementState, AccountManagementUrl, ActivityState,
    AppError, AppState, AuthDiscoveryState, BasicOperationState, CjkTextPolicyState, ComposerState,
    ConversationAccess, CurrentSessionStatusState, DeviceCleanupState, DirectoryState,
    DisplayPlatform, E2eeTrustState, FilesViewState, FocusedContextState, IgnoredUserUpdateState,
    InvitePreview, InviteWorkflowState, LinkPreviewSettingsState, LiveEventReceiptSummary,
    LiveSignalsState, LocalEncryptionState, LocalUserAliasUpdateState, LocaleDisplayProfile,
    MentionCandidatesState, NativeAttentionCapabilities, NativeAttentionState, NavigationState,
    OwnProfile, PresenceKind, ProfileState, ProfileUpdateState, ProvisionalPhase, QrLoginState,
    QuickReactionsProfile, RoomInteractionState, RoomListProjection, RoomLiveSignals,
    RoomManagementState, RoomNotificationSettings, RoomPreferencesState, RoomSummary,
    ScheduledSendsListState, SearchCrawlerLastActive, SearchCrawlerRoomState, SearchCrawlerState,
    SearchMatchField, SearchMatchKind, SearchResult, SearchScope, SearchState,
    SecureBackupGateState, SessionLockReason, SessionState, SettingsState, SidebarModel,
    SoftLogoutReauthState, SpaceChildrenState, SpaceMembersState, SpaceSummary, StagedUploadItem,
    SyncState, ThreadAttentionState, ThreadPaneState, ThreadsListState, TimelinePaneState,
    TypographyDisplayProfile, UserProfile, VerificationGateRejectReason, VerificationGateState,
    VerificationMethod, native_attention_capabilities_for_platform, resolve_locale_display_profile,
    resolve_quick_reactions_profile, resolve_typography_display_profile,
};
use serde::{Deserialize, Serialize};

/// The snapshot returned only by initial, settlement-resync, and gap-resync reads.
///
/// `timeline` and `thread` are always empty / `None` in Phase 7; timeline
/// items flow as `TimelineEvent` diffs over `koushi-desktop://event`.
#[derive(Clone, Debug, Serialize)]
pub struct FrontendDesktopSnapshot {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_tab_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_generation: Option<u64>,
    pub state: FrontendAppState,
    pub sidebar: SidebarModel,
    /// Always empty in Phase 7; timeline items flow as diffs.
    pub timeline: Vec<()>,
    /// Always None in Phase 7; thread flow as events.
    pub thread: Option<()>,
}

impl From<AppState> for FrontendDesktopSnapshot {
    fn from(state: AppState) -> Self {
        // Use the same account facts the delta path uses
        // (`koushi_core::state_delta`). Composing from rooms and spaces alone
        // silently dropped mute filtering and the invite count, so a full
        // snapshot and a delta reported different Home badge values for the
        // same state.
        let sidebar = koushi_state::compose_sidebar_for_state(&state);
        Self {
            account_tab_id: None,
            state_generation: None,
            state: state.into(),
            sidebar,
            timeline: Vec::new(),
            thread: None,
        }
    }
}

impl FrontendDesktopSnapshot {
    pub fn from_versioned(state: AppState, generation: u64) -> Self {
        let mut snapshot = Self::from(state);
        snapshot.state_generation = Some(generation);
        snapshot
    }

    pub fn from_versioned_for_account(
        state: AppState,
        generation: u64,
        account_tab_id: String,
    ) -> Self {
        let mut snapshot = Self::from_versioned(state, generation);
        snapshot.account_tab_id = Some(account_tab_id);
        snapshot
    }
}

pub const STATE_UPDATE_PROTOCOL_VERSION: u8 = 1;

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontendCommandAdmission {
    protocol_version: u8,
    admitted_generation: u64,
    /// #2541: command request id for the renderer to correlate its own
    /// `OperationFailed` event (only set by commands whose refusal needs it).
    #[serde(skip_serializing_if = "Option::is_none")]
    request_id: Option<RequestId>,
}

impl FrontendCommandAdmission {
    pub(crate) fn from_core(admission: CoreCommandAdmission) -> Self {
        Self {
            protocol_version: STATE_UPDATE_PROTOCOL_VERSION,
            admitted_generation: admission.admitted_generation,
            request_id: None,
        }
    }

    pub(crate) fn with_request_id(mut self, request_id: RequestId) -> Self {
        self.request_id = Some(request_id);
        self
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontendCommandSettlement {
    protocol_version: u8,
    published_generation: u64,
}

impl FrontendCommandSettlement {
    pub(crate) fn from_published_generation(published_generation: u64) -> Self {
        Self {
            protocol_version: STATE_UPDATE_PROTOCOL_VERSION,
            published_generation,
        }
    }
}

/// Room creation settles as created even when its parent-Space linking step
/// failed (#1007); that failure is reported here so the renderer can offer
/// the Add existing room recovery path without inferring it.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontendCreateRoomSettlement {
    #[serde(flatten)]
    pub settlement: FrontendCommandSettlement,
    pub space_link_failure: Option<koushi_state::OperationFailureKind>,
}

/// #1494/#1702: whether a direct-message start opened a direct chat or, when
/// asked not to create one, found none.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FrontendDirectMessageStatus {
    Opened,
    Missing,
}

/// #1702: `start_direct_message` settlement. `missing` means Core found no
/// direct chat and created nothing.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontendDirectMessageSettlement {
    #[serde(flatten)]
    pub settlement: FrontendCommandSettlement,
    pub status: FrontendDirectMessageStatus,
}

/// #1494: whether the opened direct chat's draft is the advisory text or the
/// user's existing draft, which a seed never replaces.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FrontendAdvisoryDraft {
    Seeded,
    KeptExisting,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontendAdvisoryDirectMessageSettlement {
    #[serde(flatten)]
    pub settlement: FrontendCommandSettlement,
    pub status: FrontendDirectMessageStatus,
    pub draft: Option<FrontendAdvisoryDraft>,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StateUpdateSnapshotReason {
    // Protocol v1 wire vocabulary, mirrored by `StateUpdateSnapshotReason` in
    // coreEvents.ts and emitted by the browser harness fakes. The Rust
    // forwarder produces only `Lag` today; retiring the others is a two-sided
    // protocol change, not dead-code cleanup (#1035 audit).
    #[expect(dead_code, reason = "v1 wire vocabulary; no Rust producer yet")]
    Initial,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "v1 wire vocabulary; no Rust producer yet")
    )]
    Gap,
    Lag,
    #[expect(dead_code, reason = "v1 wire vocabulary; no Rust producer yet")]
    Settlement,
}

#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum FrontendStateUpdateEnvelope {
    Delta {
        protocol_version: u8,
        generation: u64,
        changed: Box<FrontendDesktopSnapshotChangedSlices>,
    },
    Snapshot {
        protocol_version: u8,
        generation: u64,
        snapshot: Box<FrontendDesktopSnapshot>,
        reason: StateUpdateSnapshotReason,
    },
}

impl FrontendStateUpdateEnvelope {
    pub(crate) fn delta(delta: FrontendDesktopSnapshotDelta) -> Self {
        Self::Delta {
            protocol_version: STATE_UPDATE_PROTOCOL_VERSION,
            generation: delta.generation,
            changed: Box::new(delta.changed),
        }
    }

    pub(crate) fn snapshot(
        snapshot: VersionedAppStateSnapshot,
        reason: StateUpdateSnapshotReason,
    ) -> Self {
        Self::Snapshot {
            protocol_version: STATE_UPDATE_PROTOCOL_VERSION,
            generation: snapshot.generation,
            snapshot: Box::new(FrontendDesktopSnapshot::from_versioned(
                snapshot.state,
                snapshot.generation,
            )),
            reason,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct FrontendDesktopSnapshotDelta {
    pub generation: u64,
    pub changed: FrontendDesktopSnapshotChangedSlices,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct FrontendDesktopSnapshotChangedSlices {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<FrontendAppStateChangedSlices>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar: Option<SidebarModel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeline: Option<Vec<()>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread: Option<Option<()>>,
}

#[derive(Clone, Debug, Serialize)]
pub struct FrontendAppStateChangedSlices {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<FrontendDomainStateChangedSlices>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui: Option<FrontendUiStateChangedSlices>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct FrontendDomainStateChangedSlices {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<FrontendSessionState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_epoch: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_lock_reason: Option<Option<SessionLockReason>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secure_backup_gate: Option<SecureBackupGateState>,
    /// #1748: the derived read/send admission the shell renders.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation_access: Option<ConversationAccess>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_session_status: Option<CurrentSessionStatusState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_cleanup: Option<DeviceCleanupState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth: Option<AuthDiscoveryState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_management_url: Option<Option<AccountManagementUrl>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_management: Option<AccountManagementState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_management_capabilities: Option<AccountManagementCapabilities>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_notifications: Option<koushi_state::AccountNotificationsState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_messages: Option<koushi_state::SavedMessagesState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_packs: Option<FrontendImagePacksState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gif_picker: Option<koushi_state::GifPickerState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contact_security: Option<koushi_state::ContactSecurityState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_device_advisories: Option<koushi_state::SenderDeviceAdvisoriesState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub soft_logout_reauth: Option<SoftLogoutReauthState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qr_login: Option<QrLoginState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<SettingsState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_preview_settings: Option<LinkPreviewSettingsState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room_preferences: Option<RoomPreferencesState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale_profile: Option<LocaleDisplayProfile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub typography_profile: Option<TypographyDisplayProfile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quick_reactions_profile: Option<QuickReactionsProfile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<ProfileState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_own: Option<OwnProfile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_users_by_id: Option<BTreeMap<String, Option<UserProfile>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_local_aliases_by_id: Option<BTreeMap<String, Option<String>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_ignored_user_ids_by_id: Option<BTreeMap<String, bool>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_local_alias_update: Option<LocalUserAliasUpdateState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_ignored_user_update: Option<IgnoredUserUpdateState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_update: Option<ProfileUpdateState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_room_users_by_room:
        Option<koushi_protocol::state_update::RoomProfileReplacementsDelta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_children: Option<SpaceChildrenState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_members: Option<SpaceMembersState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync: Option<FrontendSyncState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spaces: Option<Vec<SpaceSummary>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spaces_by_id: Option<BTreeMap<String, Option<SpaceSummary>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rooms: Option<Vec<RoomSummary>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rooms_by_id: Option<BTreeMap<String, Option<RoomSummary>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invites: Option<Vec<InvitePreview>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invites_by_id: Option<BTreeMap<String, Option<InvitePreview>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invite_workflow: Option<InviteWorkflowState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room_notification_settings:
        Option<std::collections::HashMap<String, RoomNotificationSettings>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room_notification_settings_by_id:
        Option<BTreeMap<String, Option<RoomNotificationSettings>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room_interactions: Option<BTreeMap<String, RoomInteractionState>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room_interactions_by_id: Option<BTreeMap<String, Option<RoomInteractionState>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory: Option<DirectoryState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room_management: Option<RoomManagementState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mention_candidates: Option<MentionCandidatesState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<ActivityState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_attention: Option<ThreadAttentionState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search: Option<FrontendSearchState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search_crawler: Option<SearchCrawlerState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search_crawler_rooms_by_id: Option<BTreeMap<String, Option<SearchCrawlerRoomState>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search_crawler_last_active: Option<Option<SearchCrawlerLastActive>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_signals: Option<LiveSignalsState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_signals_rooms: Option<BTreeMap<String, Option<RoomLiveSignals>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_signals_receipts_by_room_event:
        Option<BTreeMap<String, BTreeMap<String, Option<LiveEventReceiptSummary>>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_signals_focused_receipts_by_room_event: Option<ScopedReceiptSummaryChanges>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_signals_thread_receipts_by_room_event: Option<ScopedReceiptSummaryChanges>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_signals_room_metadata_by_id: Option<BTreeMap<String, Option<RoomLiveSignalMetadata>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_signals_presence_by_user: Option<BTreeMap<String, Option<PresenceKind>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub e2ee_trust: Option<E2eeTrustState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_encryption: Option<LocalEncryptionState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_attention: Option<NativeAttentionState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notification_delivery: Option<koushi_state::NotificationDeliveryState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cjk_text_policy: Option<CjkTextPolicyState>,
}

impl FrontendDomainStateChangedSlices {
    fn is_empty(&self) -> bool {
        self.session.is_none()
            && self.session_epoch.is_none()
            && self.session_lock_reason.is_none()
            && self.secure_backup_gate.is_none()
            && self.conversation_access.is_none()
            && self.current_session_status.is_none()
            && self.device_cleanup.is_none()
            && self.auth.is_none()
            && self.account_management_url.is_none()
            && self.account_management.is_none()
            && self.account_management_capabilities.is_none()
            && self.account_notifications.is_none()
            && self.saved_messages.is_none()
            && self.image_packs.is_none()
            && self.gif_picker.is_none()
            && self.contact_security.is_none()
            && self.sender_device_advisories.is_none()
            && self.soft_logout_reauth.is_none()
            && self.qr_login.is_none()
            && self.settings.is_none()
            && self.link_preview_settings.is_none()
            && self.room_preferences.is_none()
            && self.locale_profile.is_none()
            && self.typography_profile.is_none()
            && self.quick_reactions_profile.is_none()
            && self.profile.is_none()
            && self.profile_own.is_none()
            && self.profile_users_by_id.is_none()
            && self.profile_room_users_by_room.is_none()
            && self.profile_local_aliases_by_id.is_none()
            && self.profile_ignored_user_ids_by_id.is_none()
            && self.profile_local_alias_update.is_none()
            && self.profile_ignored_user_update.is_none()
            && self.profile_update.is_none()
            && self.space_children.is_none()
            && self.space_members.is_none()
            && self.sync.is_none()
            && self.spaces.is_none()
            && self.spaces_by_id.is_none()
            && self.rooms.is_none()
            && self.rooms_by_id.is_none()
            && self.invites.is_none()
            && self.invites_by_id.is_none()
            && self.invite_workflow.is_none()
            && self.room_notification_settings.is_none()
            && self.room_notification_settings_by_id.is_none()
            && self.room_interactions.is_none()
            && self.room_interactions_by_id.is_none()
            && self.directory.is_none()
            && self.room_management.is_none()
            && self.mention_candidates.is_none()
            && self.activity.is_none()
            && self.thread_attention.is_none()
            && self.search.is_none()
            && self.search_crawler.is_none()
            && self.search_crawler_rooms_by_id.is_none()
            && self.search_crawler_last_active.is_none()
            && self.live_signals.is_none()
            && self.live_signals_rooms.is_none()
            && self.live_signals_receipts_by_room_event.is_none()
            && self.live_signals_focused_receipts_by_room_event.is_none()
            && self.live_signals_thread_receipts_by_room_event.is_none()
            && self.live_signals_room_metadata_by_id.is_none()
            && self.live_signals_presence_by_user.is_none()
            && self.e2ee_trust.is_none()
            && self.local_encryption.is_none()
            && self.native_attention.is_none()
            && self.notification_delivery.is_none()
            && self.cjk_text_policy.is_none()
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct FrontendUiStateChangedSlices {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub navigation: Option<NavigationState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room_list: Option<RoomListProjection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeline: Option<TimelinePaneState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread: Option<FrontendThreadPaneState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focused_context: Option<FocusedContextState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files_view: Option<FilesViewState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history_export: Option<koushi_state::HistoryExportState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threads_list: Option<ThreadsListState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheduled_sends_list: Option<ScheduledSendsListState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub basic_operation: Option<BasicOperationState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room_address_availability: Option<koushi_state::RoomAddressAvailabilityState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub errors: Option<Vec<AppError>>,
}

impl FrontendUiStateChangedSlices {
    fn is_empty(&self) -> bool {
        self.navigation.is_none()
            && self.room_list.is_none()
            && self.timeline.is_none()
            && self.thread.is_none()
            && self.focused_context.is_none()
            && self.files_view.is_none()
            && self.history_export.is_none()
            && self.threads_list.is_none()
            && self.scheduled_sends_list.is_none()
            && self.basic_operation.is_none()
            && self.room_address_availability.is_none()
            && self.errors.is_none()
    }
}

impl From<StateDelta> for FrontendDesktopSnapshotDelta {
    fn from(delta: StateDelta) -> Self {
        let platform = frontend_display_platform();
        let changed = delta.changed;
        let mut domain = FrontendDomainStateChangedSlices::default();
        let mut ui = FrontendUiStateChangedSlices::default();

        domain.session = changed.session.map(Into::into);
        domain.session_epoch = changed.session_disclosure_epoch;
        domain.session_lock_reason = changed.session_lock_reason;
        domain.secure_backup_gate = changed.secure_backup_gate;
        domain.conversation_access = changed.conversation_access;
        domain.current_session_status = changed.current_session_status;
        domain.device_cleanup = changed.device_cleanup;
        domain.auth = changed.auth;
        domain.account_management_url = changed.account_management_url;
        domain.account_management = changed.account_management;
        domain.account_management_capabilities = changed.account_management_capabilities;
        domain.account_notifications = changed.account_notifications;
        domain.saved_messages = changed.saved_messages;
        domain.image_packs = changed.image_packs.map(FrontendImagePacksState::from);
        domain.gif_picker = changed.gif_picker;
        domain.contact_security = changed.contact_security;
        domain.sender_device_advisories = changed.sender_device_advisories;
        domain.soft_logout_reauth = changed.soft_logout_reauth;
        domain.qr_login = changed.qr_login;
        if let Some(settings) = changed.settings {
            domain.locale_profile = Some(resolve_locale_display_profile(
                &settings.values.locale,
                platform,
            ));
            domain.typography_profile = Some(resolve_typography_display_profile(
                &settings.values.typography,
                platform,
            ));
            domain.quick_reactions_profile =
                Some(resolve_quick_reactions_profile(&settings.values));
            domain.settings = Some(settings);
        }
        domain.link_preview_settings = changed.link_preview_settings;
        domain.room_preferences = changed.room_preferences;
        domain.profile = changed.profile;
        domain.profile_own = changed.profile_own;
        domain.profile_users_by_id = changed.profile_users_by_id;
        domain.profile_room_users_by_room = changed.profile_room_users_by_room;
        domain.profile_local_aliases_by_id = changed.profile_local_aliases_by_id;
        domain.profile_ignored_user_ids_by_id = changed.profile_ignored_user_ids_by_id;
        domain.profile_local_alias_update = changed.profile_local_alias_update;
        domain.profile_ignored_user_update = changed.profile_ignored_user_update;
        domain.profile_update = changed.profile_update;
        domain.space_children = changed.space_children;
        domain.space_members = changed.space_members;
        domain.sync = changed.sync.map(Into::into);
        domain.spaces = changed.spaces;
        domain.spaces_by_id = changed.spaces_by_id;
        domain.rooms = changed.rooms;
        domain.rooms_by_id = changed.rooms_by_id;
        domain.invites = changed.invites;
        domain.invites_by_id = changed.invites_by_id;
        domain.invite_workflow = changed.invite_workflow;
        domain.room_notification_settings = changed.room_notification_settings;
        domain.room_notification_settings_by_id = changed.room_notification_settings_by_id;
        domain.room_interactions = changed.room_interactions;
        domain.room_interactions_by_id = changed.room_interactions_by_id;
        domain.directory = changed.directory;
        domain.room_management = changed.room_management;
        domain.mention_candidates = changed.mention_candidates;
        domain.activity = changed.activity;
        domain.thread_attention = changed.thread_attention;
        domain.search = changed.search.map(Into::into);
        domain.search_crawler = changed.search_crawler;
        domain.search_crawler_rooms_by_id = changed.search_crawler_rooms_by_id;
        domain.search_crawler_last_active = changed.search_crawler_last_active;
        domain.live_signals = changed.live_signals;
        domain.live_signals_rooms = changed.live_signals_rooms;
        domain.live_signals_receipts_by_room_event = changed.live_signals_receipts_by_room_event;
        domain.live_signals_focused_receipts_by_room_event =
            changed.live_signals_focused_receipts_by_room_event;
        domain.live_signals_thread_receipts_by_room_event =
            changed.live_signals_thread_receipts_by_room_event;
        domain.live_signals_room_metadata_by_id = changed.live_signals_room_metadata_by_id;
        domain.live_signals_presence_by_user = changed.live_signals_presence_by_user;
        domain.e2ee_trust = changed.e2ee_trust;
        domain.local_encryption = changed.local_encryption;
        if let Some(mut native_attention) = changed.native_attention {
            if native_attention.summary.capabilities == NativeAttentionCapabilities::default() {
                native_attention.summary.capabilities =
                    native_attention_capabilities_for_platform(platform)
                        .with_tray(crate::tray::observed_tray_capability());
            }
            domain.native_attention = Some(native_attention);
        }
        domain.notification_delivery = changed.notification_delivery;
        domain.cjk_text_policy = changed.cjk_text_policy;

        ui.navigation = changed.navigation;
        ui.room_list = changed.room_list;
        ui.timeline = changed.timeline;
        ui.thread = changed.thread.map(Into::into);
        ui.focused_context = changed.focused_context;
        ui.files_view = changed.files_view;
        ui.history_export = changed.history_export;
        ui.threads_list = changed.threads_list;
        ui.scheduled_sends_list = changed.scheduled_sends_list;
        ui.basic_operation = changed.basic_operation;
        ui.room_address_availability = changed.room_address_availability;
        ui.errors = changed.errors;

        let state = if domain.is_empty() && ui.is_empty() {
            None
        } else {
            Some(FrontendAppStateChangedSlices {
                schema_version: Some(SNAPSHOT_SCHEMA_VERSION),
                domain: (!domain.is_empty()).then_some(domain),
                ui: (!ui.is_empty()).then_some(ui),
            })
        };

        Self {
            generation: delta.generation,
            changed: FrontendDesktopSnapshotChangedSlices {
                state,
                sidebar: changed.sidebar,
                timeline: None,
                thread: None,
            },
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct FrontendAppState {
    /// IPC snapshot contract version. v6 carries opaque renderable-thumbnail
    /// references instead of Core-minted Tauri URLs. The renderer asserts this so a stale snapshot or
    /// a mismatched Rust/TS build fails loudly instead of reading `undefined`.
    pub schema_version: u32,
    pub domain: FrontendDomainState,
    pub ui: FrontendUiState,
}

/// Matrix/product state — Rust-owned, reusable by a future mobile shell.
#[derive(Clone, Debug, Serialize)]
pub struct FrontendDomainState {
    pub session: FrontendSessionState,
    pub session_epoch: u64,
    pub session_lock_reason: Option<SessionLockReason>,
    pub secure_backup_gate: SecureBackupGateState,
    /// #1748: Rust-owned read/send admission for the shell. React renders it and
    /// never projects it from the session, list readiness, or backup gate.
    pub conversation_access: ConversationAccess,
    pub current_session_status: CurrentSessionStatusState,
    pub device_cleanup: DeviceCleanupState,
    pub auth: AuthDiscoveryState,
    pub account_management_url: Option<AccountManagementUrl>,
    pub account_management: AccountManagementState,
    pub account_management_capabilities: AccountManagementCapabilities,
    pub account_notifications: koushi_state::AccountNotificationsState,
    /// Personal saved messages / bookmarks (#60).
    pub saved_messages: koushi_state::SavedMessagesState,
    /// Custom emoji and sticker image packs (`im.ponies.user_emotes` / `m.image_pack`, #52).
    pub image_packs: FrontendImagePacksState,
    /// Opt-in GIF picker runtime state and cached remote GIF refs (#2202).
    pub gif_picker: koushi_state::GifPickerState,
    /// Security details of the contact whose User info is open (#1024).
    pub contact_security: koushi_state::ContactSecurityState,
    /// Senders with devices they never confirmed, per open room (#1494).
    pub sender_device_advisories: koushi_state::SenderDeviceAdvisoriesState,
    pub soft_logout_reauth: SoftLogoutReauthState,
    pub qr_login: QrLoginState,
    pub settings: SettingsState,
    pub link_preview_settings: LinkPreviewSettingsState,
    pub room_preferences: RoomPreferencesState,
    pub locale_profile: LocaleDisplayProfile,
    pub typography_profile: TypographyDisplayProfile,
    pub quick_reactions_profile: QuickReactionsProfile,
    pub profile: ProfileState,
    pub space_children: SpaceChildrenState,
    pub space_members: SpaceMembersState,
    pub sync: FrontendSyncState,
    pub spaces: Vec<SpaceSummary>,
    pub rooms: Vec<RoomSummary>,
    pub invites: Vec<InvitePreview>,
    pub invite_workflow: InviteWorkflowState,
    pub room_notification_settings:
        koushi_state::Shared<std::collections::HashMap<String, RoomNotificationSettings>>,
    pub room_interactions: koushi_state::SharedMap<String, RoomInteractionState>,
    pub directory: DirectoryState,
    pub room_management: RoomManagementState,
    pub mention_candidates: MentionCandidatesState,
    pub activity: ActivityState,
    pub thread_attention: ThreadAttentionState,
    pub search: FrontendSearchState,
    pub search_crawler: SearchCrawlerState,
    pub live_signals: LiveSignalsState,
    pub e2ee_trust: E2eeTrustState,
    pub local_encryption: LocalEncryptionState,
    pub native_attention: NativeAttentionState,
    /// #1427: which device-local delivery sinks hold a credential and how their last send
    /// ended. App scope, never persisted, and never a secret value.
    pub notification_delivery: koushi_state::NotificationDeliveryState,
    pub cjk_text_policy: CjkTextPolicyState,
}

/// Desktop presentation / view / navigation state.
#[derive(Clone, Debug, Serialize)]
pub struct FrontendUiState {
    pub navigation: NavigationState,
    pub room_list: RoomListProjection,
    pub timeline: TimelinePaneState,
    pub thread: FrontendThreadPaneState,
    pub focused_context: FocusedContextState,
    pub files_view: FilesViewState,
    pub history_export: koushi_state::HistoryExportState,
    pub threads_list: ThreadsListState,
    pub scheduled_sends_list: ScheduledSendsListState,
    pub basic_operation: BasicOperationState,
    pub room_address_availability: koushi_state::RoomAddressAvailabilityState,
    pub errors: Vec<AppError>,
}

impl From<AppState> for FrontendAppState {
    fn from(state: AppState) -> Self {
        frontend_app_state_for_platform(state, frontend_display_platform())
    }
}

fn frontend_app_state_for_platform(state: AppState, platform: DisplayPlatform) -> FrontendAppState {
    let locale_profile = resolve_locale_display_profile(&state.settings.values.locale, platform);
    let typography_profile =
        resolve_typography_display_profile(&state.settings.values.typography, platform);
    let quick_reactions_profile = resolve_quick_reactions_profile(&state.settings.values);
    let conversation_access = state.conversation_access();
    let mut native_attention = state.native_attention;
    if native_attention.summary.capabilities == NativeAttentionCapabilities::default() {
        native_attention.summary.capabilities =
            native_attention_capabilities_for_platform(platform)
                .with_tray(crate::tray::observed_tray_capability());
    }
    FrontendAppState {
        schema_version: SNAPSHOT_SCHEMA_VERSION,
        domain: FrontendDomainState {
            session: state.session.into(),
            session_epoch: state.session_disclosure_epoch,
            session_lock_reason: state.session_lock_reason,
            secure_backup_gate: state.secure_backup_gate,
            conversation_access,
            current_session_status: state.current_session_status,
            device_cleanup: state.device_cleanup,
            auth: state.auth,
            account_management_url: state.account_management_url,
            account_management: state.account_management,
            account_management_capabilities: state.account_management_capabilities,
            account_notifications: state.account_notifications,
            saved_messages: state.saved_messages,
            image_packs: FrontendImagePacksState::from(state.image_packs),
            gif_picker: state.gif_picker,
            contact_security: state.contact_security,
            sender_device_advisories: state.sender_device_advisories,
            soft_logout_reauth: state.soft_logout_reauth,
            qr_login: state.qr_login,
            settings: state.settings,
            link_preview_settings: state.link_preview_settings,
            room_preferences: state.room_preferences,
            locale_profile,
            typography_profile,
            quick_reactions_profile,
            profile: state.profile,
            space_children: state.space_children,
            space_members: state.space_members,
            sync: state.sync.into(),
            spaces: state.spaces,
            rooms: state.rooms.to_vec(),
            invites: state.invites,
            invite_workflow: state.invite_workflow,
            room_notification_settings: state.room_notification_settings,
            room_interactions: state.room_interactions,
            directory: state.directory,
            room_management: state.room_management,
            mention_candidates: state.mention_candidates,
            activity: state.activity,
            thread_attention: state.thread_attention,
            search: state.search.into(),
            search_crawler: state.search_crawler,
            live_signals: state.live_signals,
            e2ee_trust: state.e2ee_trust,
            local_encryption: state.local_encryption,
            native_attention,
            notification_delivery: state.notification_delivery,
            cjk_text_policy: state.cjk_text_policy,
        },
        ui: FrontendUiState {
            navigation: state.navigation,
            room_list: state.room_list,
            timeline: state.timeline,
            thread: state.thread.into(),
            focused_context: state.focused_context,
            files_view: state.files_view,
            history_export: state.history_export,
            threads_list: state.threads_list,
            scheduled_sends_list: state.scheduled_sends_list,
            basic_operation: state.basic_operation,
            room_address_availability: state.room_address_availability,
            errors: state.errors,
        },
    }
}

/// IPC snapshot contract version. Version 10 adds the device-local notification
/// delivery projection (`NotificationDeliveryState`), which carries only whether
/// each sink holds a credential and how its last send ended. Version 11 adds the
/// keyword-rule projection (`AccountNotificationsSnapshot.keywords`), which
/// carries the account's own `content` rules and their server-owned enabled flag.
/// Version 13 adds `domain.conversation_access`, the Rust-owned read/send
/// admission the shell renders (#1748). Version 14 replaces
/// `section_bounds.*.expanded_by_active_room` with `pinned_row_index`, so a fold
/// lands even while the open conversation sits past the bound (#1939).
/// Version 15 adds `domain.saved_messages`, the Rust-owned personal saved
/// messages slice (#60). Version 16 adds `domain.image_packs`, the Rust-owned
/// custom emoji and sticker image-packs slice (#52). Version 17 adds
/// `domain.gif_picker` and `settings.values.gif_picker` for the opt-in GIF
/// picker and provider-allowlisted remote GIF rendering (#2202).
pub const SNAPSHOT_SCHEMA_VERSION: u32 = 17;

pub(crate) fn frontend_display_platform() -> DisplayPlatform {
    #[cfg(target_os = "macos")]
    {
        DisplayPlatform::Macos
    }
    #[cfg(target_os = "windows")]
    {
        DisplayPlatform::Windows
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        DisplayPlatform::Linux
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FrontendSessionState {
    SignedOut,
    Restoring,
    SwitchingAccount {
        homeserver: String,
        user_id: String,
        device_id: String,
    },
    Authenticating {
        homeserver: String,
        attempt_id: FrontendLoginAttemptId,
    },
    Provisional {
        homeserver: String,
        user_id: String,
        device_id: String,
        phase: ProvisionalPhase,
    },
    AwaitingVerification {
        homeserver: String,
        user_id: String,
        device_id: String,
        gate: VerificationGateState,
    },
    Verifying {
        homeserver: String,
        user_id: String,
        device_id: String,
        gate: VerificationGateState,
        method: VerificationMethod,
        flow_id: u64,
        sas_emojis: Vec<koushi_state::SasEmoji>,
    },
    AwaitingBootstrapConfirmation {
        homeserver: String,
        user_id: String,
        device_id: String,
        gate: VerificationGateState,
        flow_id: u64,
    },
    Rejecting {
        homeserver: String,
        user_id: String,
        device_id: String,
        reason: VerificationGateRejectReason,
    },
    Ready {
        homeserver: String,
        user_id: String,
        device_id: String,
    },
    Locked {
        homeserver: String,
        user_id: String,
        device_id: String,
    },
    CapabilityBlocked {
        homeserver: String,
        user_id: String,
        device_id: String,
        failure: koushi_state::SlidingSyncCapabilityFailureKind,
    },
    LoggingOut,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct FrontendLoginAttemptId {
    pub connection_id: u64,
    pub sequence: u64,
}

impl From<SessionState> for FrontendSessionState {
    fn from(session: SessionState) -> Self {
        match session {
            SessionState::SignedOut => Self::SignedOut,
            SessionState::Restoring => Self::Restoring,
            SessionState::SwitchingAccount { info } => Self::SwitchingAccount {
                homeserver: info.homeserver,
                user_id: info.user_id,
                device_id: info.device_id,
            },
            SessionState::Authenticating {
                homeserver,
                attempt_id,
            } => Self::Authenticating {
                homeserver,
                attempt_id: FrontendLoginAttemptId {
                    connection_id: attempt_id.connection_id(),
                    sequence: attempt_id.sequence(),
                },
            },
            SessionState::Provisional { info, phase } => Self::Provisional {
                homeserver: info.homeserver,
                user_id: info.user_id,
                device_id: info.device_id,
                phase,
            },
            SessionState::AwaitingVerification { info, gate } => Self::AwaitingVerification {
                homeserver: info.homeserver,
                user_id: info.user_id,
                device_id: info.device_id,
                gate,
            },
            SessionState::Verifying {
                info,
                gate,
                method,
                flow_id,
                sas_emojis,
            } => Self::Verifying {
                homeserver: info.homeserver,
                user_id: info.user_id,
                device_id: info.device_id,
                gate,
                method,
                flow_id,
                sas_emojis,
            },
            SessionState::AwaitingBootstrapConfirmation {
                info,
                gate,
                flow_id,
            } => Self::AwaitingBootstrapConfirmation {
                homeserver: info.homeserver,
                user_id: info.user_id,
                device_id: info.device_id,
                gate,
                flow_id,
            },
            SessionState::Rejecting { info, reason } => Self::Rejecting {
                homeserver: info.homeserver,
                user_id: info.user_id,
                device_id: info.device_id,
                reason,
            },
            SessionState::Ready(info) => Self::Ready {
                homeserver: info.homeserver,
                user_id: info.user_id,
                device_id: info.device_id,
            },
            SessionState::Locked(info) => Self::Locked {
                homeserver: info.homeserver,
                user_id: info.user_id,
                device_id: info.device_id,
            },
            SessionState::CapabilityBlocked { info, failure } => Self::CapabilityBlocked {
                homeserver: info.homeserver,
                user_id: info.user_id,
                device_id: info.device_id,
                failure,
            },
            SessionState::LoggingOut => Self::LoggingOut,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum FrontendSyncState {
    Name(&'static str),
    Failed { failed: String },
    Reconnecting { reconnecting: String },
}

impl From<SyncState> for FrontendSyncState {
    fn from(sync: SyncState) -> Self {
        match sync {
            SyncState::Stopped => Self::Name("stopped"),
            SyncState::Starting => Self::Name("starting"),
            SyncState::Running => Self::Name("running"),
            SyncState::Failed { reason } => Self::Failed { failed: reason },
            SyncState::Reconnecting { reason } => Self::Reconnecting {
                reconnecting: reason,
            },
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[expect(
    clippy::large_enum_variant,
    reason = "pane state is held once and cloned rarely; a few hundred bytes does not justify boxing"
)]
pub enum FrontendThreadPaneState {
    Closed,
    Opening {
        room_id: String,
        root_event_id: String,
        intent: koushi_state::ThreadOpenIntent,
    },
    Open {
        room_id: String,
        root_event_id: String,
        intent: koushi_state::ThreadOpenIntent,
        is_subscribed: bool,
        composer: ComposerState,
        staged_uploads: Vec<StagedUploadItem>,
    },
    Failed {
        room_id: String,
        root_event_id: String,
        intent: koushi_state::ThreadOpenIntent,
        failure_kind: koushi_state::OperationFailureKind,
    },
}

impl From<ThreadPaneState> for FrontendThreadPaneState {
    fn from(thread: ThreadPaneState) -> Self {
        match thread {
            ThreadPaneState::Closed => Self::Closed,
            ThreadPaneState::Opening {
                room_id,
                root_event_id,
                intent,
            } => Self::Opening {
                room_id,
                root_event_id,
                intent,
            },
            ThreadPaneState::Open {
                room_id,
                root_event_id,
                intent,
                is_subscribed,
                composer,
                staged_uploads,
            } => Self::Open {
                room_id,
                root_event_id,
                intent,
                is_subscribed,
                composer,
                staged_uploads,
            },
            ThreadPaneState::Failed {
                room_id,
                root_event_id,
                intent,
                failure_kind,
            } => Self::Failed {
                room_id,
                root_event_id,
                intent,
                failure_kind,
            },
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FrontendSearchState {
    Closed,
    Editing {
        query: String,
        scope: SearchScopeKind,
    },
    TooShort {
        request_id: u64,
        query: String,
        scope: SearchScopeKind,
        min_chars: u8,
    },
    Searching {
        request_id: u64,
        query: String,
        scope: SearchScopeKind,
    },
    Results {
        request_id: u64,
        query: String,
        scope: SearchScopeKind,
        results: Vec<FrontendSearchResult>,
    },
    Failed {
        request_id: u64,
        query: String,
        scope: SearchScopeKind,
        message: String,
    },
}

impl From<SearchState> for FrontendSearchState {
    fn from(search: SearchState) -> Self {
        match search {
            SearchState::Closed => Self::Closed,
            SearchState::Editing { query, scope } => Self::Editing {
                query,
                scope: scope.into(),
            },
            SearchState::TooShort {
                request_id,
                query,
                scope,
                min_chars,
            } => Self::TooShort {
                request_id,
                query,
                scope: scope.into(),
                min_chars,
            },
            SearchState::Searching {
                request_id,
                query,
                scope,
            } => Self::Searching {
                request_id,
                query,
                scope: scope.into(),
            },
            SearchState::Results {
                request_id,
                query,
                scope,
                results,
            } => Self::Results {
                request_id,
                query,
                scope: scope.into(),
                results: results.into_iter().map(Into::into).collect(),
            },
            SearchState::Failed {
                request_id,
                query,
                scope,
                message,
            } => Self::Failed {
                request_id,
                query,
                scope: scope.into(),
                message,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SearchScopeKind {
    CurrentRoom,
    CurrentSpace,
    AllRooms,
}

impl SearchScopeKind {
    #[allow(dead_code)]
    pub fn resolve(self, state: &AppState) -> SearchScope {
        match self {
            Self::CurrentRoom => state
                .navigation
                .active_room_id
                .as_ref()
                .map(|room_id| SearchScope::CurrentRoom {
                    room_id: room_id.clone(),
                })
                .unwrap_or_else(|| SearchScope::CurrentRoom {
                    room_id: String::new(),
                }),
            Self::CurrentSpace => state
                .navigation
                .active_space_id
                .as_ref()
                .map(|space_id| SearchScope::CurrentSpace {
                    space_id: space_id.clone(),
                })
                .unwrap_or_else(|| SearchScope::CurrentSpace {
                    space_id: String::new(),
                }),
            Self::AllRooms => SearchScope::AllRooms,
        }
    }
}

impl From<SearchScope> for SearchScopeKind {
    fn from(scope: SearchScope) -> Self {
        match scope {
            SearchScope::CurrentRoom { .. } => Self::CurrentRoom,
            SearchScope::CurrentSpace { .. } => Self::CurrentSpace,
            SearchScope::AllRooms => Self::AllRooms,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct FrontendSearchResult {
    pub room_id: String,
    pub event_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_label: Option<String>,
    pub sender: String,
    pub timestamp_ms: u64,
    pub score_millis: u32,
    pub snippet: String,
    pub match_field: FrontendSearchMatchField,
    pub highlights: Vec<koushi_state::TextRange>,
    pub match_kind: FrontendSearchMatchKind,
}

impl From<SearchResult> for FrontendSearchResult {
    fn from(result: SearchResult) -> Self {
        Self {
            room_id: result.room_id,
            event_id: result.event_id,
            context_label: result.context_label,
            sender: result.sender,
            timestamp_ms: result.timestamp_ms,
            score_millis: result.score_millis,
            snippet: result.snippet,
            match_field: result.match_field.into(),
            highlights: result.highlights,
            match_kind: result.match_kind.into(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FrontendSearchMatchField {
    MessageBody,
    AttachmentFileName,
}

impl From<SearchMatchField> for FrontendSearchMatchField {
    fn from(field: SearchMatchField) -> Self {
        match field {
            SearchMatchField::MessageBody => Self::MessageBody,
            SearchMatchField::AttachmentFileName => Self::AttachmentFileName,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FrontendSearchMatchKind {
    Exact,
}

impl From<SearchMatchKind> for FrontendSearchMatchKind {
    fn from(kind: SearchMatchKind) -> Self {
        match kind {
            SearchMatchKind::Exact => Self::Exact,
        }
    }
}

/// Frontend projection of `koushi_state::ImagePacksState` carrying the
/// Rust-resolved picker sections (`effective_image_usage`) and `mxc://` lookup
/// maps so React never re-implements MSC2545 defaults or precedence (#52).
#[derive(Clone, Serialize)]
pub struct FrontendImagePacksState {
    pub load: koushi_state::ImagePacksLoadState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_pack: Option<koushi_state::ImagePack>,
    pub room_packs: BTreeMap<String, Vec<koushi_state::ImagePack>>,
    pub thumbnails: BTreeMap<String, koushi_state::AvatarThumbnailState>,
    pub operation: koushi_state::ImagePacksOperationState,
    pub pending_mutations: Vec<koushi_state::ImagePacksPendingMutation>,
    pub resolved: koushi_state::ImagePacksResolvedView,
}

impl fmt::Debug for FrontendImagePacksState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let room_pack_count: usize = self.room_packs.values().map(Vec::len).sum();
        formatter
            .debug_struct("FrontendImagePacksState")
            .field("load", &self.load)
            .field("has_account_pack", &self.account_pack.is_some())
            .field("room_count", &self.room_packs.len())
            .field("room_pack_count", &room_pack_count)
            .field("thumbnail_count", &self.thumbnails.len())
            .field("operation", &self.operation)
            .field("pending_mutation_count", &self.pending_mutations.len())
            .field("resolved", &self.resolved)
            .finish()
    }
}

impl From<koushi_state::ImagePacksState> for FrontendImagePacksState {
    fn from(state: koushi_state::ImagePacksState) -> Self {
        let resolved = koushi_state::resolve_image_packs_view(&state);
        Self {
            load: state.load,
            account_pack: state.account_pack,
            room_packs: state.room_packs,
            thumbnails: state.thumbnails,
            operation: state.operation,
            pending_mutations: state.pending_mutations,
            resolved,
        }
    }
}

#[cfg(test)]
mod tests;
