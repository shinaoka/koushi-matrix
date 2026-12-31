use std::collections::BTreeMap;
use std::fmt;

use crate::{
    ComposerDocument, ComposerDraftRevision, ComposerSubmissionTarget,
    ComposerSubmissionTerminalOutcome, SubmissionId,
};

use crate::state::{
    AccountManagementOperation, AccountSettingsValues, ActivityMarkReadTarget, ActivityRow,
    ActivityStream, ActivityTab, AppSettingsValues, AttachmentFilter, AttachmentResult,
    AttachmentScope, AttachmentSort, AuthFailureKind, AvatarThumbnailState, BasicOperationRequest,
    CrossSigningStatus, CurrentDeviceTrustState, CurrentSessionStatusDetails,
    CurrentSessionStatusFailureKind, DelegatedAuthLinks, DeviceCleanupAuthMode,
    DeviceCleanupFailureKind, DeviceCleanupRemoteOutcome, DeviceTrustSummary, DirectoryQuery,
    DirectoryRoomPreview, DirectoryRoomSummary, E2eeRecoveryState, EventNavigationFailureKind,
    EventNavigationSource, FilesViewScope, IdentityResetAuthType, InviteDestinationResult,
    InviteScopeSelection, JapaneseCatalogProfile, LiveEventReceiptSummaryUpdate, LiveEventReceipts,
    LocalEncryptionHealth, LoginAttemptId, LoginFlow, MediaGalleryPagination, MentionCandidate,
    MentionCandidatesCompleteness, MentionCandidatesFailureKind, MentionSurface,
    NativeAttentionDispatchId, NativeAttentionSoundOutcome, NativeAttentionState,
    NavigationPreferenceUpdate, NavigationState, OperationFailureKind, OwnProfile, PinnedEvent,
    PresenceKind, ProfileUpdateRequest, RecoveryMethod, RoomAccessDraftScope, RoomHistorySettings,
    RoomHistoryVisibility, RoomJoinRule, RoomListFailureKind, RoomListFilter, RoomListProjection,
    RoomListSource, RoomMentionPermission, RoomModerationAction, RoomPreferencesState,
    RoomSettingChange, RoomSettingsSnapshot, RoomSummary, RoomTagInfo, RoomTagKind, RoomTags,
    SasEmoji, ScheduledSendCapability, ScheduledSendHandle, ScheduledSendItem, SearchResult,
    SearchScope, SessionInfo, SessionStatusRefreshTrigger, SettingsPatch, SettingsValues,
    SpaceChildLinkOutcome, SpaceChildSummary, SpaceMemberInviteOutcome,
    SpaceMemberRoleUpdateOutcome, SpaceMembersProjection, SpaceNavigationSelection, SpaceSummary,
    StagedUploadCompressionChoice, StagedUploadItem, StagedUploadOutputSelection,
    SyncLifecycleStatus, TimelineContinuityInspection, TimelineGapRepairFailureKind,
    TimelineMediaDownloadState, TimelineMediaGalleryItem, TimelineScrollAnchor,
    TrustOperationFailureKind, UserProfile, VerificationCancelReason, VerificationGateFailureKind,
    VerificationGateState, VerificationMethod, VerificationTarget,
};
use crate::state::{
    HistoryExportFailureKind, HistoryExportRange, HistoryExportRoom, HistoryExportRoomCounts,
    HistoryExportRoomFailureKind, HistoryExportRoomPhase, HistoryExportScope,
};
use crate::state::{SlidingSyncAdmission, SlidingSyncCapabilityResult};

#[derive(Clone, Eq, PartialEq)]
pub enum AppAction {
    HistoryKeyRecoveryChanged {
        room_id: String,
        state: crate::HistoryKeyRecoveryState,
    },
    AppStarted,
    RestoreSessionRequested,
    RestoreSessionSucceeded(SessionInfo),
    RestoreSessionNotFound,
    RestoreSessionFailed {
        message: String,
    },
    SlidingSyncCapabilityCheckStarted {
        account_epoch: u64,
        request_id: u64,
        admission: SlidingSyncAdmission,
        positive_evidence: Option<crate::state::SlidingSyncPositiveEvidence>,
    },
    SlidingSyncCapabilityCheckCompleted {
        account_epoch: u64,
        request_id: u64,
        result: SlidingSyncCapabilityResult,
    },
    SlidingSyncCapabilityRetryAccepted {
        account_epoch: u64,
        blocked_request_id: u64,
        request_id: u64,
    },
    /// #1238 diagnostic (temporary): the measured boundary of unopened-thread
    /// delivery for one room.
    ThreadDeliveryDiagnosticRecorded {
        diagnostic: crate::state::ThreadDeliveryDiagnostic,
    },
    /// #1259/#1238: the SDK thread cache's attention for one thread root: `unread` is
    /// the same dot the room timeline chip shows, and `highlight` is its unread
    /// mention count. The reducer mirrors both into the Threads list and sums them
    /// into the room's thread badge fields under the proven event-cache
    /// decomposition; neither is ever added to the main-only `unread_count`.
    ThreadUnreadObserved {
        room_id: String,
        root_event_id: String,
        unread: u32,
        highlight: u32,
    },
    SlidingSyncCapabilityRevalidationStarted {
        account_epoch: u64,
        request_id: u64,
    },
    SlidingSyncCapabilityRevalidationCompleted {
        account_epoch: u64,
        request_id: u64,
        result: SlidingSyncCapabilityResult,
    },
    SwitchAccountRequested {
        info: SessionInfo,
    },
    LoginDiscoveryRequested {
        homeserver: String,
    },
    LoginDiscoverySucceeded {
        homeserver: String,
        flows: Vec<LoginFlow>,
        delegated: DelegatedAuthLinks,
    },
    LoginDiscoveryFailed {
        homeserver: String,
        kind: AuthFailureKind,
    },
    ActiveSessionAccountManagementUrlResolved {
        info: SessionInfo,
        url: Option<crate::state::AccountManagementUrl>,
    },
    /// #2304 / #2307: whether and how the exact active session may sign out
    /// its other sessions in Koushi when the server settled as offering no
    /// account-management destination.
    OtherSessionsSignOutAvailabilityResolved {
        info: SessionInfo,
        auth: Option<crate::state::OtherSessionsSignOutAuth>,
    },
    AccountManagementRequested {
        request_id: u64,
        operation: AccountManagementOperation,
    },
    AccountManagementUiaRequired {
        request_id: u64,
        flow_id: u64,
        operation: AccountManagementOperation,
    },
    AccountManagementSucceeded {
        request_id: u64,
        operation: AccountManagementOperation,
    },
    AccountManagementFailed {
        request_id: u64,
        operation: AccountManagementOperation,
        kind: AuthFailureKind,
    },
    AccountManagementAuthSubmitted {
        request_id: u64,
        flow_id: u64,
    },
    AccountManagementCapabilitiesLoadRequested,
    /// Account notification settings (#981): read-only server load.
    AccountNotificationsLoadRequested {
        request_id: u64,
    },
    /// Personal saved messages (#60): session-start account_data hydration.
    SavedMessagesHydrated {
        items: Vec<crate::state::SavedMessageItem>,
    },
    SavedMessagesLoadRequested {
        request_id: u64,
    },
    SavedMessagesLoaded {
        request_id: u64,
        items: Vec<crate::state::SavedMessageItem>,
    },
    SavedMessagesLoadFailed {
        request_id: u64,
        failure_kind: crate::state::SavedMessagesFailureKind,
    },
    SavedMessageSaveRequested {
        request_id: u64,
        room_id: String,
        event_id: String,
    },
    SavedMessageUnsaveRequested {
        request_id: u64,
        room_id: String,
        event_id: String,
    },
    SavedMessageOperationSucceeded {
        request_id: u64,
        operation: crate::state::SavedMessagesOperation,
        items: Vec<crate::state::SavedMessageItem>,
    },
    SavedMessageOperationFailed {
        request_id: u64,
        operation: crate::state::SavedMessagesOperation,
        failure_kind: crate::state::SavedMessagesFailureKind,
        items: Option<Vec<crate::state::SavedMessageItem>>,
    },
    /// Custom emoji and sticker image packs (#52).
    ImagePacksHydrated {
        account_pack: Option<crate::state::ImagePack>,
        room_packs: std::collections::BTreeMap<String, Vec<crate::state::ImagePack>>,
    },
    ImagePacksLoadRequested {
        request_id: u64,
    },
    ImagePacksLoaded {
        request_id: u64,
        account_pack: Option<crate::state::ImagePack>,
        room_packs: std::collections::BTreeMap<String, Vec<crate::state::ImagePack>>,
    },
    ImagePacksLoadFailed {
        request_id: u64,
        failure_kind: crate::state::ImagePacksFailureKind,
    },
    ImagePackRoomUpdated {
        room_id: String,
        packs: Vec<crate::state::ImagePack>,
    },
    ImagePackMutationRequested {
        request_id: u64,
        operation: crate::state::ImagePacksOperation,
    },
    ImagePackMutationSucceeded {
        request_id: u64,
        operation: crate::state::ImagePacksOperation,
        scope: crate::state::ImagePackScope,
        pack: Option<crate::state::ImagePack>,
    },
    ImagePackMutationFailed {
        request_id: u64,
        operation: crate::state::ImagePacksOperation,
        failure_kind: crate::state::ImagePacksFailureKind,
        reconciled: Option<(
            crate::state::ImagePackScope,
            Option<crate::state::ImagePack>,
        )>,
    },
    ImagePackThumbnailRequested {
        request_id: u64,
        mxc_uri: String,
    },
    ImagePackThumbnailUpdated {
        mxc_uri: String,
        thumbnail: crate::state::AvatarThumbnailState,
    },
    GifPickerApiKeyHydrated {
        configured: bool,
    },
    GifPickerApiKeyMutationRequested {
        request_id: u64,
        saving: bool,
    },
    GifPickerApiKeyMutationSucceeded {
        request_id: u64,
        configured: bool,
    },
    GifPickerApiKeyMutationFailed {
        request_id: u64,
        failure_kind: crate::state::GifPickerFailureKind,
    },
    GifPickerQueryRequested {
        request_id: u64,
        query_kind: crate::state::GifQueryKind,
        offset: u32,
    },
    GifPickerQuerySucceeded {
        request_id: u64,
        query_kind: crate::state::GifQueryKind,
        results: Vec<crate::state::GifSearchResult>,
        has_more: bool,
        next_offset: u32,
    },
    GifPickerQueryFailed {
        request_id: u64,
        query_kind: crate::state::GifQueryKind,
        failure_kind: crate::state::GifPickerFailureKind,
    },
    GifPickerSearchReset,
    GifRemoteMediaRequested {
        url: String,
    },
    GifRemoteMediaUpdated {
        url: String,
        media_state: crate::state::GifRemoteMediaState,
    },
    AccountNotificationsLoaded {
        request_id: u64,
        snapshot: crate::state::AccountNotificationsSnapshot,
    },
    AccountNotificationsLoadFailed {
        request_id: u64,
        failure_kind: crate::state::AccountNotificationsFailureKind,
    },
    AccountNotificationsOperationRequested {
        request_id: u64,
        operation: crate::state::AccountNotificationsOperation,
    },
    /// The homeserver accepted a verification-email request (first send or
    /// resend). The client secret and session id stay in the account actor.
    AccountNotificationsEmailTokenSent {
        request_id: u64,
        operation: crate::state::AccountNotificationsOperation,
        address: String,
        resend_count: u32,
    },
    AccountNotificationsUiaRequired {
        request_id: u64,
        flow_id: u64,
        operation: crate::state::AccountNotificationsOperation,
    },
    AccountNotificationsUiaSubmitted {
        request_id: u64,
        flow_id: u64,
    },
    /// A mutating operation finished. `snapshot` is the authoritative re-read
    /// taken after the write; `None` only when that re-read itself failed.
    AccountNotificationsOperationSucceeded {
        request_id: u64,
        operation: crate::state::AccountNotificationsOperation,
        snapshot: Option<crate::state::AccountNotificationsSnapshot>,
    },
    AccountNotificationsOperationFailed {
        request_id: u64,
        operation: crate::state::AccountNotificationsOperation,
        failure_kind: crate::state::AccountNotificationsFailureKind,
        snapshot: Option<crate::state::AccountNotificationsSnapshot>,
    },
    AccountNotificationsPendingEmailCancelled,
    /// The account actor bound the pending address (`/3pid/add` succeeded)
    /// and dropped its secret continuation. Sent before any follow-up target
    /// change so the reducer never shows a pending address the actor no
    /// longer holds.
    AccountNotificationsPendingEmailVerified,
    /// Contact security details (#1024): a fresh read-only retrieval for the
    /// contact whose User info opened. Replaces any previous contact.
    ContactSecurityLoadRequested {
        request_id: u64,
        user_id: String,
    },
    ContactSecurityLoaded {
        request_id: u64,
        user_id: String,
        summary: crate::state::ContactSecuritySummary,
    },
    ContactSecurityLoadFailed {
        request_id: u64,
        user_id: String,
        failure_kind: crate::state::ContactSecurityFailureKind,
    },
    /// The SDK's local key store changed (device added/removed/re-signed, or
    /// an identity or its verification changed); re-read without network.
    ContactSecurityRefreshed {
        user_id: String,
        summary: crate::state::ContactSecuritySummary,
    },
    /// User info closed; stop showing and refreshing the contact's details.
    ContactSecurityClosed,
    /// The Room timeline actor re-classified its window's senders from the
    /// crypto store (#1494). An empty set removes the room's entry.
    SenderDeviceAdvisoriesUpdated {
        room_id: String,
        user_ids: std::collections::BTreeSet<String>,
    },
    /// The Room timeline actor stopped observing this room.
    SenderDeviceAdvisoriesCleared {
        room_id: String,
    },
    AccountManagementCapabilitiesLoaded {
        change_password: bool,
        deactivate_account: bool,
    },
    AccountManagementCapabilitiesLoadFailed,
    CurrentSessionStatusRefreshRequested {
        request_id: u64,
        trigger: SessionStatusRefreshTrigger,
        /// Core-supplied wall clock, so the freshness/backoff gate stays in the
        /// portable reducer instead of reaching for a platform clock (#982).
        now_ms: u64,
    },
    /// #1009: the Core timer for the armed due time fired. `token` fences
    /// notifications of superseded arms and of previous sessions.
    CurrentSessionStatusCheckDue {
        token: u64,
        now_ms: u64,
    },
    CurrentSessionStatusRefreshed {
        request_id: u64,
        details: CurrentSessionStatusDetails,
    },
    CurrentSessionStatusRefreshFailed {
        request_id: u64,
        kind: CurrentSessionStatusFailureKind,
        checked_at_ms: u64,
    },
    SoftLogoutReauthRequested {
        request_id: u64,
    },
    SoftLogoutReauthSucceeded {
        request_id: u64,
    },
    SoftLogoutReauthSessionInstalled {
        request_id: u64,
        info: SessionInfo,
    },
    SoftLogoutReauthFailed {
        request_id: u64,
        kind: AuthFailureKind,
    },
    SettingsLoaded {
        values: SettingsValues,
    },
    AccountSettingsLoaded {
        values: AccountSettingsValues,
    },
    AppSettingsSynchronized {
        values: AppSettingsValues,
    },
    SettingsLoadFailed {
        message: String,
    },
    SettingsUpdateRequested {
        request_id: u64,
        patch: SettingsPatch,
    },
    SettingsPersisted {
        request_id: u64,
    },
    SettingsPersistFailed {
        request_id: u64,
        message: String,
    },
    /// #2615: the app-wide room-history limit is committed-only; the snapshot
    /// adopts it after its settings write succeeds.
    RoomHistoryCommitted {
        room_history: RoomHistorySettings,
    },
    /// #1427: the core re-observed the device-local delivery channel - which sinks
    /// hold a credential, and how each sink's last send ended - and hands the whole
    /// app-scoped projection to the reducer. Carries no secret: the credential store
    /// is read only inside a send, and only its presence is projected.
    NotificationDeliveryObserved {
        delivery: crate::state::NotificationDeliveryState,
    },
    RoomUrlPreviewOverrideSet {
        request_id: u64,
        room_id: String,
        enabled: bool,
    },
    /// #2780: set or clear the local message-indexing override for a room,
    /// DM, or Space (`None` clears/inherits).
    RoomIndexingOverrideSet {
        request_id: u64,
        room_id: String,
        preference: Option<crate::state::LocalIndexingOverride>,
    },
    /// Cached server push rules for rooms in a generation-fenced projection.
    RoomNotificationModesObserved {
        generation: u64,
        source: RoomListSource,
        modes: std::collections::BTreeMap<String, crate::RoomNotificationMode>,
    },
    RoomNotificationPolicySynced {
        generation: u64,
    },
    RoomNotificationModeConfirmed {
        request_id: u64,
        room_id: String,
        mode: crate::RoomNotificationMode,
    },
    RoomPreferencesLoaded {
        preferences: RoomPreferencesState,
    },
    /// #1364: the persisted per-room conversation-activity cache finished
    /// loading. Merged into the installed rooms before the next projection.
    RoomActivityLoaded {
        activity: crate::RoomActivityState,
    },
    OwnProfileUpdated {
        profile: OwnProfile,
    },
    UserProfilesUpdated {
        profiles: Vec<UserProfile>,
    },
    /// Issue #961: a Space's advertised children are being fetched.
    SpaceChildrenLoadRequested {
        space_id: String,
        generation: u64,
    },
    SpaceChildrenLoaded {
        space_id: String,
        generation: u64,
        children: Vec<SpaceChildSummary>,
        /// Issue #1410: whether this account may send `m.space.child` here.
        can_edit_suggested: bool,
    },
    SpaceChildrenLoadFailed {
        space_id: String,
        generation: u64,
        failure: OperationFailureKind,
    },
    /// Issue #1410: mark or unmark a loaded child of the selected Space as
    /// suggested.
    SpaceChildSuggestedUpdateRequested {
        request_id: u64,
        space_id: String,
        child_room_id: String,
        suggested: bool,
    },
    SpaceChildSuggestedUpdateSettled {
        request_id: u64,
        space_id: String,
        child_room_id: String,
        suggested: bool,
        failure: Option<OperationFailureKind>,
    },
    /// Issue #1410: the user chose to join the offered suggested rooms.
    SuggestedRoomsJoinRequested {
        request_id: u64,
        space_id: String,
    },
    /// Issue #1410: every offered room settled; one outcome per room.
    SuggestedRoomsJoinSettled {
        request_id: u64,
        space_id: String,
        outcomes: Vec<crate::state::SuggestedRoomJoinOutcome>,
    },
    /// Issue #1410: Skip, or Close after a partial failure.
    SuggestedRoomsOfferDismissed {
        space_id: String,
    },
    SpaceMembersLoadRequested {
        request_id: u64,
        space_id: String,
        generation: u64,
    },
    SpaceMembersLoaded {
        request_id: u64,
        projection: SpaceMembersProjection,
    },
    SpaceMembersLoadFailed {
        request_id: u64,
        space_id: String,
        generation: u64,
        kind: OperationFailureKind,
    },
    SpaceMembersProfilesObserved {
        request_id: u64,
        profiles: Vec<UserProfile>,
    },
    SpaceMembersProjectionReconciled {
        request_id: u64,
        projection: SpaceMembersProjection,
        profiles: Vec<UserProfile>,
    },
    /// A sync-driven local projection refresh. Unlike the initial load path,
    /// this is accepted while the projection is idle or an invite is pending,
    /// but only for the selected Space and its current generation.
    SpaceMembersBackgroundProjectionReconciled {
        request_id: u64,
        space_id: String,
        generation: u64,
        projection: SpaceMembersProjection,
        profiles: Vec<UserProfile>,
    },
    SpaceMemberRoleUpdateRequested {
        request_id: u64,
        space_id: String,
        user_id: String,
        generation: u64,
        #[allow(dead_code)]
        expected_power_levels_revision: Option<String>,
        expected_power_level: i64,
        power_level: i64,
        confirmed: bool,
    },
    SpaceMemberRoleUpdateSettled {
        request_id: u64,
        space_id: String,
        user_id: String,
        generation: u64,
        outcome: SpaceMemberRoleUpdateOutcome,
        #[allow(dead_code)]
        sent_revision: Option<String>,
        projection: Option<SpaceMembersProjection>,
    },
    SpaceMemberInviteRequested {
        request_id: u64,
        space_id: String,
        user_id: String,
        generation: u64,
    },
    SpaceMemberInviteSettled {
        request_id: u64,
        space_id: String,
        user_id: String,
        generation: u64,
        outcome: SpaceMemberInviteOutcome,
    },
    SpaceMemberInviteCancellationRequested {
        request_id: u64,
        space_id: String,
        user_id: String,
        generation: u64,
    },
    SpaceMemberInviteCancellationSettled {
        request_id: u64,
        space_id: String,
        user_id: String,
        generation: u64,
        outcome: SpaceMemberInviteOutcome,
    },
    MentionCandidatesDemanded {
        request_id: u64,
        generation: u64,
        room_id: String,
        surface: MentionSurface,
        query: String,
    },
    MentionCandidatesProjected {
        request_id: u64,
        generation: u64,
        room_id: String,
        surface: MentionSurface,
        query: String,
        completeness: MentionCandidatesCompleteness,
        candidates: Vec<MentionCandidate>,
        room_mention_allowed: RoomMentionPermission,
    },
    MentionCandidatesFailed {
        request_id: u64,
        generation: u64,
        room_id: String,
        surface: MentionSurface,
        query: String,
        kind: MentionCandidatesFailureKind,
    },
    LocalUserAliasesLoaded {
        aliases: std::collections::BTreeMap<String, String>,
    },
    RoomNotificationModeSet {
        request_id: u64,
        room_id: String,
        mode: crate::state::RoomNotificationMode,
    },
    RoomNotificationModeCompleted {
        request_id: u64,
        room_id: String,
    },
    RoomNotificationModeFailed {
        request_id: u64,
        room_id: String,
        kind: OperationFailureKind,
    },
    LocalUserAliasUpdateRequested {
        request_id: u64,
        user_id: String,
        alias: Option<String>,
    },
    LocalUserAliasUpdateSucceeded {
        request_id: u64,
    },
    LocalUserAliasUpdateFailed {
        request_id: u64,
        message: String,
    },
    IgnoredUsersLoaded {
        user_ids: std::collections::BTreeSet<String>,
    },
    IgnoredUserUpdateRequested {
        request_id: u64,
        user_id: String,
        ignored: bool,
    },
    IgnoredUserUpdateSucceeded {
        request_id: u64,
    },
    IgnoredUserUpdateFailed {
        request_id: u64,
        user_id: String,
        ignored: bool,
        message: String,
    },
    ProfileUpdateRequested {
        request_id: u64,
        request: ProfileUpdateRequest,
    },
    ProfileUpdateSucceeded {
        request_id: u64,
        profile: OwnProfile,
    },
    ProfileUpdateFailed {
        request_id: u64,
        message: String,
    },
    AvatarThumbnailUpdated {
        mxc_uri: String,
        thumbnail: AvatarThumbnailState,
    },
    LoginSubmitted {
        attempt_id: LoginAttemptId,
        request: LoginRequest,
    },
    AuthenticationStarted {
        attempt_id: LoginAttemptId,
        homeserver: String,
    },
    LoginSucceeded {
        attempt_id: LoginAttemptId,
        info: SessionInfo,
    },
    CurrentDeviceTrustChanged(CurrentDeviceTrustState),
    SecureBackupGateChanged(crate::state::SecureBackupGateState),
    AuthoritativeDeviceTrustChanged {
        generation: u64,
        transition_id: u64,
        trust: CurrentDeviceTrustState,
    },
    VerificationMethodsDiscovered(VerificationGateState),
    VerificationMethodDiscoveryFailed {
        generation: u64,
        kind: VerificationGateFailureKind,
    },
    VerificationMethodDiscoveryRetryStarted {
        generation: u64,
    },
    VerificationMethodSubmitted {
        method: VerificationMethod,
        flow_id: u64,
    },
    GateSasPresented {
        flow_id: u64,
        emojis: Vec<SasEmoji>,
    },
    VerificationGateAttemptFailed {
        flow_id: u64,
        kind: crate::state::VerificationGateFailureKind,
    },
    /// #1780: the server rejected this device's one-time-key upload because the
    /// identifier already exists. Payload-free on purpose; the SDK message
    /// carries public key material that must not enter product state.
    DuplicateOneTimeKeyUpload,
    DeviceCleanupStartRequested {
        request_id: u64,
    },
    DeviceCleanupRemoteStarted {
        request_id: u64,
        auth_mode: DeviceCleanupAuthMode,
    },
    DeviceCleanupUiaRequired {
        request_id: u64,
        flow_id: u64,
    },
    DeviceCleanupUiaSubmitted {
        request_id: u64,
        flow_id: u64,
    },
    DeviceCleanupRemoteSettled {
        request_id: u64,
        outcome: DeviceCleanupRemoteOutcome,
    },
    DeviceCleanupRemoteFailed {
        request_id: u64,
        auth_mode: DeviceCleanupAuthMode,
        kind: DeviceCleanupFailureKind,
    },
    DeviceCleanupEraseLocalAnywayRequested {
        request_id: u64,
    },
    DeviceCleanupLocalResetFailed {
        request_id: u64,
        kind: DeviceCleanupFailureKind,
    },
    DeviceCleanupCompleted {
        request_id: u64,
    },
    VerificationSessionRejected {
        reason: crate::state::VerificationGateRejectReason,
    },
    /// The identity bootstrap created a recovery key for on-screen reveal
    /// (#1049). `Debug` falls back to the redacted `AppAction(..)`.
    BootstrapRecoveryKeyReady {
        flow_id: u64,
        recovery_key: crate::state::RecoveryKeyMaterial,
    },
    BootstrapRecoveryKeyDeliveryFailed {
        flow_id: u64,
        kind: crate::state::VerificationGateFailureKind,
    },
    BootstrapRecoverySavedConfirmed {
        flow_id: u64,
    },
    /// The saved confirmation could not clear the persisted delivery marker;
    /// the reveal stays and asks the user to confirm again.
    BootstrapRecoverySavedConfirmFailed {
        flow_id: u64,
    },
    ProvisionalSessionDiscarded,
    E2eeRecoveryRequired {
        info: SessionInfo,
        methods: Vec<RecoveryMethod>,
    },
    E2eeRecoverySubmitted {
        flow_id: u64,
        request: RecoveryRequest,
    },
    E2eeRecoverySucceeded,
    RecoveryKeyQuestionChanged {
        user_id: String,
        due: Option<u8>,
    },
    KeptRecoveryKeyChanged {
        user_id: String,
        state: crate::state::KeptRecoveryKeyState,
    },
    E2eeRecoveryFailed {
        message: String,
    },
    E2eeRecoveryStateChanged {
        state: E2eeRecoveryState,
        methods: Vec<RecoveryMethod>,
    },
    VerificationRequested {
        request_id: u64,
        target: VerificationTarget,
    },
    /// We sent a verification request (device request or **Verify user**,
    /// #1024); it waits for the other side instead of offering Accept.
    VerificationRequestSent {
        request_id: u64,
        target: VerificationTarget,
    },
    VerificationAccepted {
        request_id: u64,
    },
    VerificationSasPresented {
        request_id: u64,
        emojis: Vec<SasEmoji>,
    },
    VerificationConfirmed {
        request_id: u64,
    },
    VerificationCancelled {
        request_id: u64,
        reason: VerificationCancelReason,
    },
    VerificationCompleted {
        request_id: u64,
    },
    VerificationFailed {
        request_id: u64,
        kind: TrustOperationFailureKind,
    },
    CrossSigningStatusChanged {
        status: CrossSigningStatus,
    },
    BootstrapCrossSigningRequested {
        request_id: u64,
    },
    BootstrapCrossSigningFailed {
        request_id: u64,
        kind: TrustOperationFailureKind,
    },
    EnableKeyBackupRequested {
        request_id: u64,
    },
    KeyBackupEnabled {
        request_id: u64,
        version: String,
    },
    KeyBackupFailed {
        request_id: u64,
        kind: TrustOperationFailureKind,
    },
    RestoreKeyBackupRequested {
        request_id: u64,
        version: Option<String>,
    },
    KeyBackupRestoreProgress {
        request_id: u64,
        restored_rooms: u64,
        total_rooms: Option<u64>,
    },
    KeyBackupRestored {
        request_id: u64,
        version: Option<String>,
    },
    ResetIdentityRequested {
        request_id: u64,
    },
    ResetIdentityAuthRequired {
        request_id: u64,
        auth_type: IdentityResetAuthType,
        approval_url: Option<String>,
    },
    ResetIdentityAuthSubmitted {
        request_id: u64,
    },
    ResetIdentityCancelled {
        request_id: u64,
    },
    ResetIdentityTimedOut {
        request_id: u64,
    },
    ResetIdentityCompleted {
        request_id: u64,
    },
    ResetIdentityFailed {
        request_id: u64,
        kind: TrustOperationFailureKind,
    },
    RoomKeyExportRequested {
        request_id: u64,
    },
    RoomKeyExported {
        request_id: u64,
        exported_sessions: Option<u64>,
    },
    RoomKeyExportFailed {
        request_id: u64,
        kind: TrustOperationFailureKind,
    },
    /// A history export was admitted by the runtime (see "History Export").
    HistoryExportRequested {
        request_id: u64,
        scope: HistoryExportScope,
        range: HistoryExportRange,
    },
    /// Resume a settled export's folder under a new request.
    HistoryExportRetryRequested {
        request_id: u64,
        target_request_id: u64,
    },
    /// Core resolved the folder and listed the rooms.
    HistoryExportPrepared {
        request_id: u64,
        rooms: Vec<HistoryExportRoom>,
    },
    HistoryExportRoomProgressed {
        request_id: u64,
        room_id: String,
        phase: HistoryExportRoomPhase,
        counts: HistoryExportRoomCounts,
    },
    HistoryExportRoomSettled {
        request_id: u64,
        room_id: String,
        phase: HistoryExportRoomPhase,
        counts: HistoryExportRoomCounts,
        failure_kind: Option<HistoryExportRoomFailureKind>,
    },
    HistoryExportStopRequested {
        request_id: u64,
    },
    HistoryExportCompleted {
        request_id: u64,
    },
    HistoryExportStopped {
        request_id: u64,
    },
    HistoryExportFailed {
        request_id: u64,
        kind: HistoryExportFailureKind,
    },
    RoomKeyImportRequested {
        request_id: u64,
    },
    RoomKeyImported {
        request_id: u64,
        imported_count: u64,
        total_count: u64,
    },
    RoomKeyImportFailed {
        request_id: u64,
        kind: TrustOperationFailureKind,
    },
    SecureBackupSetupRequested {
        request_id: u64,
        intent: crate::state::SecureBackupSetupIntent,
    },
    SecureBackupRecoveryKeyReady {
        request_id: u64,
        recovery_key: crate::state::RecoveryKeyMaterial,
    },
    SecureBackupSetupFailed {
        request_id: u64,
        kind: TrustOperationFailureKind,
    },
    SecureBackupPassphraseChangeRequested {
        request_id: u64,
    },
    SecureBackupPassphraseChanged {
        request_id: u64,
        recovery_key: crate::state::RecoveryKeyMaterial,
    },
    /// Settles the optional "Save to file" action for the revealed key whose
    /// setup/passphrase-change request id is `reveal_request_id`.
    SecureBackupRecoveryKeySaved {
        reveal_request_id: u64,
        written: bool,
    },
    /// The explicit "I saved the recovery key" confirmation. It is the only
    /// transition that leaves the reveal state and drops the key.
    SecureBackupRecoveryKeyConfirmed {
        reveal_request_id: u64,
    },
    /// AccountActor could not clear the persisted delivery marker after the
    /// confirmation, so it kept its copy and restores the setup reveal (and
    /// the blocking gate) instead of forcing a reset of the saved key.
    SecureBackupRecoveryKeyConfirmFailed {
        reveal_request_id: u64,
        recovery_key: crate::state::RecoveryKeyMaterial,
        delivery: crate::state::RecoveryKeyDeliveryState,
    },
    SecureBackupPassphraseChangeFailed {
        request_id: u64,
        kind: TrustOperationFailureKind,
    },
    QrLoginCapabilityCheckRequested {
        request_id: u64,
    },
    QrLoginUnavailable {
        request_id: u64,
    },
    QrLoginDisplayRequested {
        request_id: u64,
    },
    QrLoginScanStarted {
        request_id: u64,
    },
    QrLoginVerified {
        request_id: u64,
    },
    QrLoginFailed {
        request_id: u64,
        kind: AuthFailureKind,
    },
    LoginFailed {
        attempt_id: LoginAttemptId,
        message: String,
        /// Bounded Rust-classified reason for visible guidance (#1268).
        reason: Option<AuthFailureKind>,
    },
    SessionPersistenceFailed {
        message: String,
    },
    SessionLocked,
    SessionAuthenticationInvalidated {
        soft_logout: bool,
    },
    LogoutRequested,
    LogoutFinished,
    SyncStarted,
    SyncFailed {
        reason: String,
    },
    SyncReconnecting {
        reason: String,
    },
    SyncRecovered,
    SyncStopped,
    SyncStatusChanged {
        generation: u64,
        status: SyncLifecycleStatus,
    },
    RoomListUpdated {
        spaces: Vec<SpaceSummary>,
        rooms: Vec<RoomSummary>,
    },
    /// Remove a room from the joined-room projection immediately after a
    /// successful leave. The live room-list service may publish a provisional
    /// snapshot that still contains the room for a short time.
    RoomLeftLocally {
        room_id: String,
    },
    /// Clear the local leave tombstone after a successful rejoin.
    RoomJoinedLocally {
        room_id: String,
    },
    RoomListBootstrapStarted {
        generation: u64,
        source: RoomListSource,
    },
    RoomListSnapshotProvisional {
        generation: u64,
        source: RoomListSource,
        spaces: Vec<SpaceSummary>,
        rooms: Vec<RoomSummary>,
        invites: Vec<crate::state::InvitePreview>,
    },
    RoomListSnapshotAuthoritative {
        generation: u64,
        source: RoomListSource,
        spaces: Vec<SpaceSummary>,
        rooms: Vec<RoomSummary>,
        invites: Vec<crate::state::InvitePreview>,
    },
    RoomListBootstrapFailed {
        generation: u64,
        source: RoomListSource,
        kind: RoomListFailureKind,
    },
    RoomListFilterSelected {
        filter: RoomListFilter,
    },
    RoomListFilterApplied {
        projection: RoomListProjection,
    },
    RoomTagsUpdated {
        room_id: String,
        tags: RoomTags,
    },
    RoomTagSet {
        room_id: String,
        tag: RoomTagKind,
        info: RoomTagInfo,
    },
    RoomTagRemoved {
        room_id: String,
        tag: RoomTagKind,
    },
    RoomPinnedEventsUpdated {
        room_id: String,
        pinned: Vec<PinnedEvent>,
    },
    PinEventRequested {
        request_id: u64,
        room_id: String,
        event_id: String,
    },
    PinEventCompleted {
        request_id: u64,
        room_id: String,
    },
    PinEventFailed {
        request_id: u64,
        room_id: String,
        kind: OperationFailureKind,
    },
    UnpinEventRequested {
        request_id: u64,
        room_id: String,
        event_id: String,
    },
    UnpinEventCompleted {
        request_id: u64,
        room_id: String,
    },
    UnpinEventFailed {
        request_id: u64,
        room_id: String,
        kind: OperationFailureKind,
    },
    RoomMarkedAsReadRequested {
        request_id: u64,
        room_id: String,
        event_id: String,
    },
    RoomMarkedAsReadSucceeded {
        request_id: u64,
        room_id: String,
    },
    RoomMarkedAsReadFailed {
        request_id: u64,
        room_id: String,
        kind: OperationFailureKind,
    },
    RoomAndThreadsMarkedAsReadRequested {
        request_id: u64,
        room_id: String,
    },
    RoomAndThreadsMarkedAsReadSucceeded {
        request_id: u64,
        room_id: String,
        boundary_event_id: Option<String>,
    },
    RoomAndThreadsMarkedAsReadFailed {
        request_id: u64,
        room_id: String,
        kind: OperationFailureKind,
    },
    RoomMarkedAsUnreadRequested {
        request_id: u64,
        room_id: String,
        unread: bool,
    },
    RoomMarkedAsUnreadSucceeded {
        request_id: u64,
        room_id: String,
        unread: bool,
    },
    RoomMarkedAsUnreadFailed {
        request_id: u64,
        room_id: String,
        kind: OperationFailureKind,
    },
    DirectoryQueryRequested {
        request_id: u64,
        query: DirectoryQuery,
    },
    DirectoryQuerySucceeded {
        request_id: u64,
        query: DirectoryQuery,
        rooms: Vec<DirectoryRoomSummary>,
        next_batch: Option<String>,
    },
    DirectoryQueryFailed {
        request_id: u64,
        query: DirectoryQuery,
        kind: OperationFailureKind,
    },
    DirectoryPreviewRequested {
        request_id: u64,
        room_id_or_alias: String,
        via_servers: Vec<String>,
    },
    DirectoryPreviewLoaded {
        request_id: u64,
        room: DirectoryRoomPreview,
    },
    DirectoryPreviewFailed {
        request_id: u64,
        room_id_or_alias: String,
        via_servers: Vec<String>,
        kind: OperationFailureKind,
    },
    DirectoryPreviewDismissed,
    DirectoryJoinRequested {
        request_id: u64,
        room_id_or_alias: String,
        via_servers: Vec<String>,
    },
    DirectoryJoinSucceeded {
        request_id: u64,
        room_id: String,
    },
    DirectoryJoinFailed {
        request_id: u64,
        room_id_or_alias: String,
        via_servers: Vec<String>,
        kind: OperationFailureKind,
    },
    RoomTopicObserved {
        room_id: String,
        account_epoch: u64,
        topic: Option<String>,
        can_change_topic: bool,
    },
    RoomSettingsSnapshotLoaded {
        room_id: String,
        settings: RoomSettingsSnapshot,
    },
    RoomSettingUpdateRequested {
        request_id: u64,
        room_id: String,
        change: RoomSettingChange,
    },
    RoomSettingUpdateSucceeded {
        request_id: u64,
        room_id: String,
        change: RoomSettingChange,
        settings: RoomSettingsSnapshot,
    },
    RoomSettingUpdateFailed {
        request_id: u64,
        room_id: String,
        kind: OperationFailureKind,
    },
    /// #1177: set the Rust-owned draft rule for one scope.
    RoomAccessDraftRuleSet {
        scope: RoomAccessDraftScope,
        rule: Option<RoomJoinRule>,
    },
    RoomAccessDraftAllowTargetsSet {
        scope: RoomAccessDraftScope,
        allow_targets: Vec<String>,
    },
    /// #1177: apply one target edit against the draft's current set.
    RoomAccessDraftAllowTargetToggled {
        scope: RoomAccessDraftScope,
        target: String,
        selected: bool,
    },
    RoomAccessDraftHistorySet {
        scope: RoomAccessDraftScope,
        history: Option<RoomHistoryVisibility>,
    },
    RoomAccessDraftReset {
        scope: RoomAccessDraftScope,
    },
    /// Admit a new access/history editor lifetime (#1177). A mutation or reset
    /// from any other scope is rejected, so a retired editor's command can never
    /// recreate its draft. `create` seeds the effective creation selection.
    RoomAccessDraftOpened {
        scope: RoomAccessDraftScope,
        create: Option<crate::state::CreateRoomAccessSeed>,
    },
    RoomModerationRequested {
        request_id: u64,
        room_id: String,
        target_user_id: String,
        action: RoomModerationAction,
        reason: Option<String>,
    },
    RoomModerationSucceeded {
        request_id: u64,
        room_id: String,
        target_user_id: String,
        action: RoomModerationAction,
    },
    RoomModerationFailed {
        request_id: u64,
        room_id: String,
        target_user_id: String,
        action: RoomModerationAction,
        kind: OperationFailureKind,
    },
    RoomMemberRoleUpdateRequested {
        request_id: u64,
        room_id: String,
        target_user_id: String,
        power_level: i64,
    },
    RoomMemberRoleUpdateSucceeded {
        request_id: u64,
        room_id: String,
        target_user_id: String,
        power_level: i64,
    },
    RoomMemberRoleUpdateFailed {
        request_id: u64,
        room_id: String,
        target_user_id: String,
        kind: OperationFailureKind,
    },
    ActivityOpened {
        request_id: u64,
    },
    ActivityClosed,
    ActivitySnapshotLoaded {
        request_id: u64,
        active_tab: ActivityTab,
        recent: ActivityStream,
        unread: ActivityStream,
        excluded_room_ids: Vec<String>,
    },
    ActivityRowsObserved {
        rows: Vec<ActivityRow>,
    },
    /// Internal canonical replacement; never crosses the serialized app-state wire.
    CanonicalActivityWindowReconciled {
        room_id: String,
        rows: Vec<ActivityRow>,
        redacted_event_ids: Vec<String>,
        hidden_event_ids: Vec<String>,
    },
    /// Internal difference between two canonical windows of one room; never
    /// crosses the serialized app-state wire.
    CanonicalActivityWindowChanged {
        room_id: String,
        /// Rows that entered the window or changed inside it.
        rows: Vec<ActivityRow>,
        removed_event_ids: Vec<String>,
        redacted_event_ids: Vec<String>,
        hidden_event_ids: Vec<String>,
        unhidden_event_ids: Vec<String>,
    },
    /// Forget the window owned by a retired Room timeline.
    CanonicalActivityWindowReleased {
        room_id: String,
    },
    ActivityResolutionRowsObserved {
        generation: u64,
        rows: Vec<ActivityRow>,
    },
    ActivityRowsUpdated {
        recent: ActivityStream,
        unread: ActivityStream,
        excluded_room_ids: Vec<String>,
    },
    ActivityResolutionStarted {
        generation: u64,
        unresolved_room_count: u32,
    },
    ActivityResolutionSucceeded {
        generation: u64,
    },
    ActivityResolutionFailed {
        generation: u64,
        unresolved_room_count: u32,
        kind: OperationFailureKind,
    },
    ActivityTabSelected {
        tab: ActivityTab,
    },
    ActivityMarkReadRequested {
        request_id: u64,
        target: ActivityMarkReadTarget,
    },
    ActivityMarkReadSucceeded {
        request_id: u64,
        cleared_event_ids: Vec<String>,
    },
    ActivityMarkReadFailed {
        request_id: u64,
        target: ActivityMarkReadTarget,
        kind: OperationFailureKind,
    },
    LocalEncryptionProbeRequested {
        request_id: u64,
    },
    LocalEncryptionHealthChanged {
        request_id: u64,
        health: LocalEncryptionHealth,
    },
    ResetLocalDataRequested {
        request_id: u64,
    },
    ResetLocalDataCompleted {
        request_id: u64,
    },
    ResetLocalDataFailed {
        request_id: u64,
    },
    NativeAttentionUpdated {
        attention: NativeAttentionState,
    },
    NativeWindowFocusChanged {
        focused: bool,
        observation_generation: u64,
    },
    NativeAttentionDispatchStarted {
        dispatch_id: NativeAttentionDispatchId,
    },
    NativeAttentionDispatchSettled {
        dispatch_id: NativeAttentionDispatchId,
        outcome: NativeAttentionSoundOutcome,
    },
    JapaneseCatalogProfileChanged {
        profile: JapaneseCatalogProfile,
    },
    InviteListUpdated {
        invites: Vec<crate::state::InvitePreview>,
    },
    InviteWorkflowOpened {
        room_id: String,
    },
    InviteWorkflowClosed,
    InviteTargetQueryChanged {
        room_id: String,
        query: String,
    },
    InviteScopeSelected {
        room_id: String,
        scope: InviteScopeSelection,
    },
    InviteTargetSelected {
        room_id: String,
        user_id: String,
    },
    InviteTargetRemoved {
        user_id: String,
    },
    InviteBatchRequested {
        request_id: u64,
        room_id: String,
        user_ids: Vec<String>,
        scope: InviteScopeSelection,
    },
    InviteBatchCompleted {
        request_id: u64,
        room_id: String,
        results: Vec<InviteDestinationResult>,
    },
    InviteBatchFailed {
        request_id: u64,
        room_id: String,
        kind: OperationFailureKind,
    },
    NavigationLoaded {
        navigation: NavigationState,
    },
    NavigationPreferenceUpdated {
        update: NavigationPreferenceUpdate,
    },
    EventNavigationStarted {
        source: EventNavigationSource,
    },
    EventNavigationAnchored {
        generation: u64,
    },
    EventNavigationLiveFallback {
        generation: u64,
    },
    /// #1981: Core found the target already shown as a row of the live room
    /// timeline, so the navigation settles there without a focused timeline.
    EventNavigationInPlace {
        generation: u64,
        event_id: String,
    },
    EventNavigationFailed {
        generation: u64,
        kind: EventNavigationFailureKind,
    },
    EventNavigationCleared,
    /// User dismissed the navigation-failure banner. Only clears a `Failed`
    /// state, so a dismiss that races a restarted navigation is inert (#980).
    EventNavigationFailureDismissed,
    /// #1505: Core's own-session check settled. `devices` lists every
    /// session of the account, the current one included.
    OwnSessionsChecked {
        devices: Vec<DeviceTrustSummary>,
        current_session_verified: bool,
    },
    /// #1505: the user closed the unverified-own-sessions popup ("Later" or
    /// "Review sessions"). Nothing is snoozed: the next check is simply the
    /// next scheduled one.
    UnverifiedOwnSessionsAlertDismissed,
    TimelineScrollAnchorUpdated {
        room_id: String,
        anchor: TimelineScrollAnchor,
    },
    /// #161: main pane enters event-anchored mode (jump-to-date landed on an
    /// out-of-window event). Guarded: only applies to the active, known room.
    EnterAnchoredTimeline {
        room_id: String,
        event_id: String,
    },
    /// #161: main pane returns to the live timeline (live-edge control).
    ReturnMainTimelineToLive {
        room_id: String,
    },
    SelectSpace {
        space_id: Option<String>,
    },
    /// #1850: select a Space and open no room in it, in one transition. The
    /// cancel-restore path uses it to put back a prior Space-without-a-room
    /// selection, so the pending navigation's room is never published
    /// half-restored. `SelectSpace` instead opens the Space's preferred room.
    SelectSpaceWithoutRoom {
        space_id: String,
    },
    /// #1850/#1879: put back the room-list filter and per-Space selection
    /// memory displaced by a cancelled event navigation. Batched after the
    /// Space/room restore action so neither a switched filter nor the
    /// cancelled room's Space memory is ever published or persisted.
    RestorePriorNavigationSnapshot {
        active_filter: RoomListFilter,
        last_selection_by_space_id: BTreeMap<String, SpaceNavigationSelection>,
        last_room_by_space_id: BTreeMap<String, String>,
    },
    /// The complete visible Space order a drag produced; the reducer plans the
    /// `m.space_order` writes (state-machine canon, "Space rail order").
    ReorderSpaces {
        space_ids: Vec<String>,
    },
    /// One planned write failed; its echo ends if it still shows `order`.
    SpaceOrderWriteFailed {
        space_id: String,
        order: String,
    },
    SelectRoom {
        room_id: String,
    },
    TimelineSubscribed {
        room_id: String,
    },
    TimelineSubscriptionFailed {
        room_id: String,
        message: String,
    },
    TimelineContinuityInspectionStarted {
        room_id: String,
        generation: u64,
    },
    TimelineContinuityInspected {
        room_id: String,
        generation: u64,
        inspection: TimelineContinuityInspection,
    },
    TimelineGapRepairStarted {
        room_id: String,
        generation: u64,
        gap_count: u32,
    },
    TimelineGapRepairProgressed {
        room_id: String,
        generation: u64,
        gap_count: u32,
        batches_processed: u32,
        minimum_batch_id: Option<u64>,
    },
    TimelineGapRepairFailed {
        room_id: String,
        generation: u64,
        gap_count: u32,
        batches_processed: u32,
        kind: TimelineGapRepairFailureKind,
    },
    TimelineBackPaginationRequested {
        room_id: String,
    },
    TimelineBackPaginationFinished {
        room_id: String,
    },
    ScheduledSendCapabilityChanged {
        capability: ScheduledSendCapability,
    },
    /// Each joined room's authoritative access/history observation (#1166,
    /// #1177). Sent in the same batch as the room-list snapshot it describes
    /// and fenced by the same generation/source decision, so a rejected
    /// snapshot cannot overwrite it. An absent room means "not yet known".
    RoomAccessUpdated {
        generation: u64,
        source: RoomListSource,
        authoritative: bool,
        observations: std::collections::BTreeMap<String, crate::state::RoomAccessObservation>,
    },
    /// A confirmed room's directory publication, read with `get_room_visibility`
    /// (#1177). Only the open room's value is kept, and a join-rule write never
    /// changes it implicitly.
    RoomDirectoryVisibilityObserved {
        room_id: String,
        visibility: crate::RoomDirectoryVisibility,
    },
    ScheduledSendsLoaded {
        scheduled_sends: crate::state::ScheduledSendStore,
    },
    ScheduledSendCreated {
        item: ScheduledSendItem,
    },
    ScheduledSendCreatedAtRevision {
        item: ScheduledSendItem,
        draft_revision: ComposerDraftRevision,
    },
    ScheduledSendDispatchStarted {
        scheduled_id: String,
    },
    ScheduledSendDispatchFailed {
        scheduled_id: String,
        retry_at_ms: u64,
    },
    ScheduledSendRescheduled {
        scheduled_id: String,
        body: String,
        document: Option<ComposerDocument>,
        send_at_ms: u64,
        handle: ScheduledSendHandle,
    },
    ScheduledSendCancelled {
        scheduled_id: String,
        /// The server handle the cancellation targeted; `None` for a local
        /// item. A cancellation result for a handle a reschedule has since
        /// replaced must not remove the item.
        delay_id: Option<String>,
    },
    ScheduledSendDispatched {
        scheduled_id: String,
    },
    /// #1973: Core is asking the homeserver whether a server-handle item's
    /// delayed event is still scheduled. The handle is carried so a result for a
    /// replaced handle cannot touch the rescheduled item.
    ScheduledSendServerCheckStarted {
        scheduled_id: String,
        delay_id: String,
    },
    /// The homeserver still holds the delayed event as scheduled, or could not
    /// be asked; check again at `recheck_at_ms`.
    ScheduledSendServerCheckDeferred {
        scheduled_id: String,
        delay_id: String,
        recheck_at_ms: u64,
    },
    /// The homeserver finalised the delayed event as sent and its event id is
    /// visible in the room timeline, so the item leaves the queue.
    ScheduledSendServerDelivered {
        scheduled_id: String,
        delay_id: String,
    },
    /// The delayed event was cancelled from another device (#1975): the server
    /// finalised it with no event id and no error. Nothing was sent, so this is
    /// not a delivery; the item leaves the queue.
    ScheduledSendServerCancelledElsewhere {
        scheduled_id: String,
        delay_id: String,
    },
    /// The account's scheduled-send store could not be written locally (#1159).
    /// Acceptance and durable local persistence are different facts, so the
    /// reservation must not look saved on this device until a later save
    /// succeeds. `message` is a coarse, identifier-free description.
    ScheduledSendPersistenceFailed {
        message: String,
    },
    /// A scheduled-send store write succeeded, so an earlier local-persistence
    /// failure is no longer true (#1159).
    ScheduledSendPersisted,
    UploadStagingChanged {
        target: crate::ComposerTarget,
        items: Vec<StagedUploadItem>,
    },
    UploadStagingCaptionChanged {
        target: crate::ComposerTarget,
        staged_id: String,
        caption: Option<crate::ComposerDocument>,
    },
    UploadStagingCompressionChanged {
        target: crate::ComposerTarget,
        staged_id: String,
        compression_choice: StagedUploadCompressionChoice,
    },
    UploadStagingOutputSelected {
        target: crate::ComposerTarget,
        staged_id: String,
        selection: StagedUploadOutputSelection,
    },
    UploadStagingCleared {
        target: crate::ComposerTarget,
    },
    /// The room's whole gallery as the timeline actor last published it,
    /// with its media-browser pagination state.
    MediaGalleryUpdated {
        room_id: String,
        items: Vec<TimelineMediaGalleryItem>,
        pagination: MediaGalleryPagination,
    },
    DisplayMediaReplaced {
        room_id: String,
        entries: std::collections::BTreeMap<String, TimelineMediaDownloadState>,
    },
    MediaDownloadUpdated {
        room_id: String,
        event_id: String,
        state: TimelineMediaDownloadState,
    },
    ReplyQuoteThumbnailUpdated {
        room_id: String,
        quoted_event_id: String,
        state: TimelineMediaDownloadState,
    },
    ComposerDraftsLoaded {
        drafts: crate::state::ComposerDraftStore,
    },
    ComposerDraftChanged {
        room_id: String,
        document: crate::ComposerDocument,
    },
    ComposerDraftChangedAtRevision {
        room_id: String,
        document: crate::ComposerDocument,
        revision: ComposerDraftRevision,
    },
    /// The advisory direct message seeds its draft (#1494). Core chooses the
    /// revision; only an empty stored draft is written.
    ComposerDraftSeeded {
        room_id: String,
        document: crate::ComposerDocument,
    },
    /// #1644: an MCP assistant staged `document` into an empty target with
    /// `draft_message`, or, with #1905 `replace`, into a target that still
    /// holds only its own untouched draft. Core checked the target first; the
    /// reducer repeats the Ready, room, and draft guards, picks the successor
    /// revision, and records the assistant marker.
    AssistantDraftStaged {
        target: crate::ComposerTarget,
        document: crate::ComposerDocument,
        client_name: String,
        replace: bool,
        /// #1906: the event the staged draft replies to, already validated by
        /// Core against the target room and thread.
        reply_to_event_id: Option<String>,
    },
    /// #1644: the user dismissed the assistant marker of `target`. Content and
    /// revision stay.
    AssistantDraftMarkerDismissed {
        target: crate::ComposerTarget,
    },
    SendTextSubmitted {
        room_id: String,
        transaction_id: String,
        body: String,
    },
    SendTextSubmittedAtRevision {
        room_id: String,
        transaction_id: String,
        body: String,
        draft_revision: ComposerDraftRevision,
    },
    SendTextFinished {
        room_id: String,
        transaction_id: String,
    },
    SendTextFailed {
        room_id: String,
        transaction_id: String,
        message: String,
    },
    ComposerSubmissionAccepted {
        submission_id: SubmissionId,
        room_id: String,
        transaction_id: String,
        body: String,
    },
    ComposerSubmissionAcceptedAtRevision {
        submission_id: SubmissionId,
        room_id: String,
        transaction_id: String,
        body: String,
        draft_revision: ComposerDraftRevision,
    },
    ComposerSubmissionFinished {
        submission_id: SubmissionId,
        room_id: String,
        transaction_id: String,
    },
    ComposerSubmissionQueued {
        submission_id: SubmissionId,
        transaction_id: String,
        target: ComposerSubmissionTarget,
        draft_revision: ComposerDraftRevision,
    },
    ComposerSubmissionSettled {
        submission_id: SubmissionId,
        transaction_id: String,
        target: ComposerSubmissionTarget,
        outcome: ComposerSubmissionTerminalOutcome,
    },
    ThreadComposerDraftChanged {
        room_id: String,
        root_event_id: String,
        document: crate::ComposerDocument,
    },
    ThreadComposerDraftChangedAtRevision {
        room_id: String,
        root_event_id: String,
        document: crate::ComposerDocument,
        revision: ComposerDraftRevision,
    },
    ThreadReplySubmitted {
        room_id: String,
        root_event_id: String,
        transaction_id: String,
        body: String,
    },
    ThreadReplySubmittedAtRevision {
        room_id: String,
        root_event_id: String,
        transaction_id: String,
        body: String,
        draft_revision: ComposerDraftRevision,
    },
    ThreadSubmissionAccepted {
        submission_id: SubmissionId,
        room_id: String,
        root_event_id: String,
        transaction_id: String,
        body: String,
    },
    ThreadSubmissionAcceptedAtRevision {
        submission_id: SubmissionId,
        room_id: String,
        root_event_id: String,
        transaction_id: String,
        body: String,
        draft_revision: ComposerDraftRevision,
    },
    ComposerDraftAccepted {
        target: crate::ComposerTarget,
        submitted_revision: ComposerDraftRevision,
        /// #1130: see `AppCommand::AcceptComposerDraft`.
        consumes_draft: bool,
    },
    ThreadReplyFinished {
        room_id: String,
        root_event_id: String,
        transaction_id: String,
    },
    ThreadReplyFailed {
        room_id: String,
        root_event_id: String,
        transaction_id: String,
        message: String,
    },
    OpenThread {
        room_id: String,
        root_event_id: String,
        intent: crate::ThreadOpenIntent,
    },
    ThreadSubscribed {
        room_id: String,
        root_event_id: String,
    },
    ThreadSubscriptionFailed {
        room_id: String,
        root_event_id: String,
        message: String,
        /// #1473: classified cause, so the pane can say whether the server
        /// withholds the root (`Forbidden`/`NotFound`) or the load failed.
        failure_kind: crate::OperationFailureKind,
    },
    /// Core observed a matching event-backed thread reply. Vector mutation
    /// shape alone must not dispatch this action.
    ThreadActivityObserved {
        room_id: String,
        root_event_id: String,
    },
    ThreadAttentionUpdated {
        room_id: String,
        root_event_id: String,
        notification_count: u64,
        highlight_count: u64,
        live_event_marker_count: u64,
    },
    CloseThread,
    OpenFocusedContext {
        room_id: String,
        event_id: String,
    },
    FocusedContextSubscribed {
        room_id: String,
        event_id: String,
    },
    FocusedContextSubscriptionFailed {
        room_id: String,
        event_id: String,
        message: String,
        /// #2039: `NotFound` is the server's authoritative answer that the
        /// target is absent; every other kind is a transport, timeout or SDK
        /// failure and must not be reported as a missing target.
        failure_kind: crate::OperationFailureKind,
    },
    CloseFocusedContext,
    /// The user opened a search result at `(room_id, event_id)`.
    SearchClosed,
    SearchEdited {
        query: String,
        scope: SearchScope,
    },
    SearchSubmitted {
        request_id: u64,
        /// Connection that submitted the query. See `SearchSucceeded`.
        connection_id: u64,
        query: String,
        scope: SearchScope,
    },
    SearchSucceeded {
        request_id: u64,
        /// Connection that submitted the query.
        ///
        /// Sequences are connection-local and every connection starts at one, so
        /// the sequence alone cannot tell two callers' requests apart.
        connection_id: u64,
        query: String,
        scope: SearchScope,
        results: Vec<SearchResult>,
    },
    SearchFailed {
        request_id: u64,
        connection_id: u64,
        query: String,
        scope: SearchScope,
        message: String,
    },
    SearchIndexRebuildRequested {
        request_id: u64,
    },
    HistoryCrawlStarted {
        request_id: u64,
        room_id: String,
        timestamp_ms: u64,
    },
    HistoryCrawlProgress {
        room_id: String,
        processed: u64,
        indexed: u64,
        timestamp_ms: u64,
    },
    HistoryCrawlWaitingForLiveSearch {
        room_id: String,
        processed: u64,
        timestamp_ms: u64,
    },
    HistoryCrawlCompleted {
        room_id: String,
        indexed: u64,
        timestamp_ms: u64,
    },
    HistoryCrawlFailed {
        room_id: String,
        kind: crate::state::SearchCrawlerFailureKind,
        timestamp_ms: u64,
    },
    HistoryCrawlStopped {
        room_id: String,
    },
    FilesViewOpened {
        request_id: u64,
        scope: FilesViewScope,
        filter: AttachmentFilter,
        sort: AttachmentSort,
    },
    FilesViewClosed,
    FilesViewQueryRequested {
        request_id: u64,
        scope: AttachmentScope,
        filter: AttachmentFilter,
        sort: AttachmentSort,
    },
    FilesViewQuerySucceeded {
        request_id: u64,
        items: Vec<AttachmentResult>,
    },
    FilesViewQueryFailed {
        request_id: u64,
        message: String,
    },
    FilesViewSelectionChanged {
        event_id: Option<String>,
    },
    OpenThreadsList {
        request_id: u64,
        room_id: String,
    },
    ThreadsListOpened {
        request_id: u64,
        room_id: String,
        items: Vec<crate::state::ThreadsListItem>,
        end_reached: bool,
    },
    ThreadsListUpdated {
        request_id: u64,
        room_id: String,
        items: Vec<crate::state::ThreadsListItem>,
        is_paginating: bool,
        end_reached: bool,
    },
    ThreadsListPaginationCompleted {
        request_id: u64,
        room_id: String,
        items: Vec<crate::state::ThreadsListItem>,
        end_reached: bool,
    },
    ThreadsListFailed {
        request_id: u64,
        room_id: String,
        failure_kind: crate::OperationFailureKind,
    },
    PaginateThreadsList {
        request_id: u64,
        room_id: String,
    },
    CloseThreadsList,
    /// #1160: open the Home/Space scheduled-sends projection. The scope is
    /// captured here and validated against the Ready session and the active
    /// Home/Space; there is no request id because the projection is derived
    /// synchronously and has no asynchronous completion to correlate.
    OpenScheduledSendsList {
        scope: crate::state::ScheduledSendsScope,
    },
    CloseScheduledSendsList,
    /// A Room timeline observed thread reply activity whose root is outside
    /// its canonical loaded items. This is not a pagination request.
    ThreadRootProjectionObserved {
        room_id: String,
        root_event_id: String,
        activity_event_id: String,
        activity_timestamp_ms: Option<u64>,
    },
    ThreadRootProjectionReady {
        room_id: String,
        root_event_id: String,
        activity_event_id: String,
        activity_timestamp_ms: Option<u64>,
    },
    ThreadRootProjectionFailed {
        room_id: String,
        root_event_id: String,
        activity_event_id: String,
        activity_timestamp_ms: Option<u64>,
        failure_kind: crate::OperationFailureKind,
    },
    ThreadRootProjectionCleared {
        room_id: String,
        root_event_id: String,
    },
    /// The Room timeline was unsubscribed, so no retained/pending root
    /// projection may survive into a future actor lifetime for that Room.
    ThreadRootProjectionsCleared {
        room_id: String,
    },
    ClearError {
        code: String,
    },
    BasicOperationRequested {
        request_id: u64,
        request: BasicOperationRequest,
    },
    BasicOperationSucceeded {
        request_id: u64,
    },
    BasicOperationFailed {
        request_id: u64,
        message: String,
    },
    /// An advisory availability check of a create-room address started
    /// (#1006); it replaces any earlier check.
    RoomAddressAvailabilityRequested {
        request_id: u64,
        full_alias: String,
    },
    /// Admitted only for the in-flight check of the same address.
    RoomAddressAvailabilitySettled {
        request_id: u64,
        full_alias: String,
        availability: crate::room_address::RoomAddressAvailability,
        suggestion: Option<crate::room_address::RoomAddressSuggestion>,
    },
    /// The dialog closed or the address no longer needs a check.
    RoomAddressAvailabilityCleared,
    /// The parent-Space linking step of the in-flight basic operation settled
    /// (#1007). Admitted only while `request_id` is in flight.
    SpaceChildLinkSettled {
        request_id: u64,
        space_id: String,
        child_room_id: String,
        outcome: SpaceChildLinkOutcome,
    },
    LiveRoomReceiptSummariesUpdated {
        room_id: String,
        /// Receipt scope of the observing timeline. Room and Thread actors send
        /// only their own scope; the reducer never merges scopes.
        scope: crate::state::ReceiptScope,
        /// Event IDs in `scope` whose summaries this observation replaces before
        /// merging. A live diff passes an empty list.
        scoped_event_ids: Vec<String>,
        receipts_by_event: Vec<LiveEventReceiptSummaryUpdate>,
    },
    LiveRoomReceiptsWindowReconciled {
        room_id: String,
        /// Receipt scope of the observing timeline.
        scope: crate::state::ReceiptScope,
        scoped_event_ids: Vec<String>,
        receipts_by_event: Vec<LiveEventReceipts>,
    },
    LiveRoomProfilesObserved {
        room_id: String,
        profiles: Vec<UserProfile>,
    },
    FullyReadMarkerUpdated {
        room_id: String,
        event_id: Option<String>,
    },
    /// #2030 B2: Core confirmed this room's main read boundary at `event_id`,
    /// and the boundary is the newest event its main timeline holds.
    ///
    /// The reducer publishes it as the room's read position whatever room is in
    /// the foreground, and settles the room list for it when the list's own
    /// newest activity is still that event. A list that moved on keeps its
    /// counts: the read covers what it covers, and nothing else.
    ConfirmedReadBoundarySettled {
        room_id: String,
        event_id: String,
    },
    TypingUsersUpdated {
        room_id: String,
        user_ids: Vec<String>,
    },
    PresenceUpdated {
        user_id: String,
        presence: PresenceKind,
    },
    ComposerReplyTargetSelected {
        room_id: String,
        event_id: String,
    },
    ComposerReplyCancelled,
    /// #1643: put the open thread's composer into reply mode for `event_id`.
    ThreadComposerReplyTargetSelected {
        room_id: String,
        root_event_id: String,
        event_id: String,
    },
    ThreadComposerReplyCancelled {
        room_id: String,
        root_event_id: String,
    },
}

impl fmt::Debug for AppAction {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HistoryKeyRecoveryChanged { state, .. } => formatter
                .debug_struct("HistoryKeyRecoveryChanged")
                .field("room_id", &"RoomId(..)")
                .field("state", state)
                .finish(),
            Self::LoginSubmitted {
                attempt_id,
                request,
            } => formatter
                .debug_struct("LoginSubmitted")
                .field("attempt_id", attempt_id)
                .field("request", request)
                .finish(),
            Self::MentionCandidatesDemanded {
                request_id,
                generation,
                surface,
                ..
            } => formatter
                .debug_struct("MentionCandidatesDemanded")
                .field("request_id", request_id)
                .field("generation", generation)
                .field("surface", surface)
                .finish(),
            Self::MentionCandidatesProjected {
                request_id,
                generation,
                surface,
                completeness,
                candidates,
                room_mention_allowed,
                ..
            } => formatter
                .debug_struct("MentionCandidatesProjected")
                .field("request_id", request_id)
                .field("generation", generation)
                .field("surface", surface)
                .field("completeness", completeness)
                .field("candidate_count", &candidates.len())
                .field("room_mention_allowed", room_mention_allowed)
                .finish(),
            Self::MentionCandidatesFailed {
                request_id,
                generation,
                surface,
                kind,
                ..
            } => formatter
                .debug_struct("MentionCandidatesFailed")
                .field("request_id", request_id)
                .field("generation", generation)
                .field("surface", surface)
                .field("kind", kind)
                .finish(),
            Self::DirectoryQueryRequested { request_id, query } => formatter
                .debug_struct("DirectoryQueryRequested")
                .field("request_id", request_id)
                .field("query", query)
                .finish(),
            Self::DirectoryQuerySucceeded {
                request_id,
                query,
                rooms,
                next_batch,
            } => formatter
                .debug_struct("DirectoryQuerySucceeded")
                .field("request_id", request_id)
                .field("query", query)
                .field("rooms", rooms)
                .field("next_batch", &next_batch.as_ref().map(|_| "PageToken(..)"))
                .finish(),
            Self::DirectoryQueryFailed {
                request_id,
                query,
                kind,
            } => formatter
                .debug_struct("DirectoryQueryFailed")
                .field("request_id", request_id)
                .field("query", query)
                .field("kind", kind)
                .finish(),
            Self::DirectoryPreviewRequested {
                request_id,
                via_servers,
                ..
            } => formatter
                .debug_struct("DirectoryPreviewRequested")
                .field("request_id", request_id)
                .field("room_id_or_alias", &"RoomIdOrAlias(..)")
                .field("via_server_count", &via_servers.len())
                .finish(),
            Self::DirectoryPreviewLoaded { request_id, room } => formatter
                .debug_struct("DirectoryPreviewLoaded")
                .field("request_id", request_id)
                .field("room", room)
                .finish(),
            Self::DirectoryPreviewFailed {
                request_id,
                via_servers,
                kind,
                ..
            } => formatter
                .debug_struct("DirectoryPreviewFailed")
                .field("request_id", request_id)
                .field("room_id_or_alias", &"RoomIdOrAlias(..)")
                .field("via_server_count", &via_servers.len())
                .field("kind", kind)
                .finish(),
            Self::DirectoryPreviewDismissed => formatter.write_str("DirectoryPreviewDismissed"),
            Self::DirectoryJoinRequested {
                request_id,
                via_servers,
                ..
            } => formatter
                .debug_struct("DirectoryJoinRequested")
                .field("request_id", request_id)
                .field("room_id_or_alias", &"RoomIdOrAlias(..)")
                .field("via_server_count", &via_servers.len())
                .finish(),
            Self::DirectoryJoinSucceeded { request_id, .. } => formatter
                .debug_struct("DirectoryJoinSucceeded")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .finish(),
            Self::DirectoryJoinFailed {
                request_id,
                via_servers,
                kind,
                ..
            } => formatter
                .debug_struct("DirectoryJoinFailed")
                .field("request_id", request_id)
                .field("room_id_or_alias", &"RoomIdOrAlias(..)")
                .field("via_server_count", &via_servers.len())
                .field("kind", kind)
                .finish(),
            Self::RoomUrlPreviewOverrideSet {
                request_id,
                enabled,
                ..
            } => formatter
                .debug_struct("RoomUrlPreviewOverrideSet")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("enabled", enabled)
                .finish(),
            Self::RoomIndexingOverrideSet {
                request_id,
                preference,
                ..
            } => formatter
                .debug_struct("RoomIndexingOverrideSet")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("preference", preference)
                .finish(),
            Self::RoomTopicObserved { .. } => formatter
                .debug_struct("RoomTopicObserved")
                .finish_non_exhaustive(),
            Self::RoomSettingsSnapshotLoaded { .. } => formatter
                .debug_struct("RoomSettingsSnapshotLoaded")
                .field("room_id", &"RoomId(..)")
                .field("settings", &"RoomSettingsSnapshot(..)")
                .finish(),
            Self::RoomSettingUpdateRequested {
                request_id, change, ..
            } => formatter
                .debug_struct("RoomSettingUpdateRequested")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("change", change)
                .finish(),
            Self::RoomSettingUpdateSucceeded {
                request_id, change, ..
            } => formatter
                .debug_struct("RoomSettingUpdateSucceeded")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("change", change)
                .field("settings", &"RoomSettingsSnapshot(..)")
                .finish(),
            Self::RoomSettingUpdateFailed {
                request_id, kind, ..
            } => formatter
                .debug_struct("RoomSettingUpdateFailed")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("kind", kind)
                .finish(),
            Self::RoomAccessDraftRuleSet { scope, rule } => formatter
                .debug_struct("RoomAccessDraftRuleSet")
                .field("scope", scope)
                .field("rule", rule)
                .finish(),
            Self::RoomAccessDraftAllowTargetsSet {
                scope,
                allow_targets,
            } => formatter
                .debug_struct("RoomAccessDraftAllowTargetsSet")
                .field("scope", scope)
                .field("allow_target_count", &allow_targets.len())
                .finish(),
            Self::RoomAccessDraftAllowTargetToggled {
                scope, selected, ..
            } => formatter
                .debug_struct("RoomAccessDraftAllowTargetToggled")
                .field("scope", scope)
                .field("selected", selected)
                .finish(),
            Self::RoomAccessDraftHistorySet { scope, history } => formatter
                .debug_struct("RoomAccessDraftHistorySet")
                .field("scope", scope)
                .field("history", history)
                .finish(),
            Self::RoomAccessDraftReset { scope } => formatter
                .debug_struct("RoomAccessDraftReset")
                .field("scope", scope)
                .finish(),
            Self::RoomAccessDraftOpened { scope, create } => formatter
                .debug_struct("RoomAccessDraftOpened")
                .field("scope", scope)
                .field("create", &create.is_some())
                .finish(),
            Self::RoomModerationRequested {
                request_id, action, ..
            } => formatter
                .debug_struct("RoomModerationRequested")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("target_user_id", &"UserId(..)")
                .field("action", action)
                .field("reason", &"ModerationReason(..)")
                .finish(),
            Self::RoomModerationSucceeded {
                request_id, action, ..
            } => formatter
                .debug_struct("RoomModerationSucceeded")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("target_user_id", &"UserId(..)")
                .field("action", action)
                .finish(),
            Self::RoomModerationFailed {
                request_id,
                action,
                kind,
                ..
            } => formatter
                .debug_struct("RoomModerationFailed")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("target_user_id", &"UserId(..)")
                .field("action", action)
                .field("kind", kind)
                .finish(),
            Self::RoomMemberRoleUpdateRequested {
                request_id,
                power_level,
                ..
            } => formatter
                .debug_struct("RoomMemberRoleUpdateRequested")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("target_user_id", &"UserId(..)")
                .field("power_level", power_level)
                .finish(),
            Self::RoomMemberRoleUpdateSucceeded {
                request_id,
                power_level,
                ..
            } => formatter
                .debug_struct("RoomMemberRoleUpdateSucceeded")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("target_user_id", &"UserId(..)")
                .field("power_level", power_level)
                .finish(),
            Self::RoomMemberRoleUpdateFailed {
                request_id, kind, ..
            } => formatter
                .debug_struct("RoomMemberRoleUpdateFailed")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("target_user_id", &"UserId(..)")
                .field("kind", kind)
                .finish(),
            Self::ActivityOpened { request_id } => formatter
                .debug_struct("ActivityOpened")
                .field("request_id", request_id)
                .finish(),
            Self::ActivityClosed => formatter.write_str("ActivityClosed"),
            Self::ActivitySnapshotLoaded {
                request_id,
                active_tab,
                recent,
                unread,
                excluded_room_ids,
            } => formatter
                .debug_struct("ActivitySnapshotLoaded")
                .field("request_id", request_id)
                .field("active_tab", active_tab)
                .field("recent", recent)
                .field("unread", unread)
                .field(
                    "excluded_room_ids",
                    &format_args!("{} room id(s)", excluded_room_ids.len()),
                )
                .finish(),
            Self::ActivityRowsObserved { rows } => formatter
                .debug_struct("ActivityRowsObserved")
                .field("rows", &format_args!("{} row(s)", rows.len()))
                .finish(),
            Self::CanonicalActivityWindowReconciled {
                rows,
                redacted_event_ids,
                hidden_event_ids,
                ..
            } => formatter
                .debug_struct("CanonicalActivityWindowReconciled")
                .field("rows", &format_args!("{} row(s)", rows.len()))
                .field(
                    "redacted_event_ids",
                    &format_args!("{} event id(s)", redacted_event_ids.len()),
                )
                .field(
                    "hidden_event_ids",
                    &format_args!("{} event id(s)", hidden_event_ids.len()),
                )
                .finish(),
            Self::CanonicalActivityWindowChanged {
                rows,
                removed_event_ids,
                redacted_event_ids,
                hidden_event_ids,
                unhidden_event_ids,
                ..
            } => formatter
                .debug_struct("CanonicalActivityWindowChanged")
                .field("rows", &format_args!("{} row(s)", rows.len()))
                .field(
                    "removed_event_ids",
                    &format_args!("{} event id(s)", removed_event_ids.len()),
                )
                .field(
                    "redacted_event_ids",
                    &format_args!("{} event id(s)", redacted_event_ids.len()),
                )
                .field(
                    "hidden_event_ids",
                    &format_args!("{} event id(s)", hidden_event_ids.len()),
                )
                .field(
                    "unhidden_event_ids",
                    &format_args!("{} event id(s)", unhidden_event_ids.len()),
                )
                .finish(),
            Self::CanonicalActivityWindowReleased { .. } => {
                formatter.write_str("CanonicalActivityWindowReleased")
            }
            Self::ActivityResolutionRowsObserved { generation, rows } => formatter
                .debug_struct("ActivityResolutionRowsObserved")
                .field("generation", generation)
                .field("rows", &format_args!("{} row(s)", rows.len()))
                .finish(),
            Self::ActivityRowsUpdated {
                recent,
                unread,
                excluded_room_ids,
            } => formatter
                .debug_struct("ActivityRowsUpdated")
                .field("recent", recent)
                .field("unread", unread)
                .field(
                    "excluded_room_ids",
                    &format_args!("{} room id(s)", excluded_room_ids.len()),
                )
                .finish(),
            Self::ActivityTabSelected { tab } => formatter
                .debug_struct("ActivityTabSelected")
                .field("tab", tab)
                .finish(),
            Self::ActivityMarkReadRequested { request_id, target } => formatter
                .debug_struct("ActivityMarkReadRequested")
                .field("request_id", request_id)
                .field("target", target)
                .finish(),
            Self::ActivityMarkReadSucceeded {
                request_id,
                cleared_event_ids,
            } => formatter
                .debug_struct("ActivityMarkReadSucceeded")
                .field("request_id", request_id)
                .field(
                    "cleared_event_ids",
                    &format_args!("{} event id(s)", cleared_event_ids.len()),
                )
                .finish(),
            Self::ActivityMarkReadFailed {
                request_id,
                target,
                kind,
            } => formatter
                .debug_struct("ActivityMarkReadFailed")
                .field("request_id", request_id)
                .field("target", target)
                .field("kind", kind)
                .finish(),
            Self::FilesViewOpened {
                request_id,
                scope,
                filter,
                sort,
            } => formatter
                .debug_struct("FilesViewOpened")
                .field("request_id", request_id)
                .field("scope", scope)
                .field("filter", filter)
                .field("sort", sort)
                .finish(),
            Self::FilesViewClosed => formatter.write_str("FilesViewClosed"),
            Self::FilesViewQueryRequested {
                request_id,
                scope,
                filter,
                sort,
            } => formatter
                .debug_struct("FilesViewQueryRequested")
                .field("request_id", request_id)
                .field("scope", scope)
                .field("filter", filter)
                .field("sort", sort)
                .finish(),
            Self::FilesViewQuerySucceeded { request_id, items } => formatter
                .debug_struct("FilesViewQuerySucceeded")
                .field("request_id", request_id)
                .field("items", &format_args!("{} item(s)", items.len()))
                .finish(),
            Self::FilesViewQueryFailed {
                request_id,
                message,
            } => formatter
                .debug_struct("FilesViewQueryFailed")
                .field("request_id", request_id)
                .field("message", message)
                .finish(),
            Self::NavigationPreferenceUpdated { update } => formatter
                .debug_struct("NavigationPreferenceUpdated")
                .field("update", update)
                .finish(),
            Self::FilesViewSelectionChanged { event_id } => formatter
                .debug_struct("FilesViewSelectionChanged")
                .field("event_id", &event_id.as_ref().map(|_| "EventId(..)"))
                .finish(),
            Self::HistoryExportRequested {
                request_id,
                scope,
                range,
            } => formatter
                .debug_struct("HistoryExportRequested")
                .field("request_id", request_id)
                .field("scope", scope)
                .field("range", range)
                .finish(),
            Self::HistoryExportPrepared { request_id, rooms } => formatter
                .debug_struct("HistoryExportPrepared")
                .field("request_id", request_id)
                .field("rooms", rooms)
                .finish(),
            Self::HistoryExportRoomProgressed {
                request_id,
                phase,
                counts,
                ..
            } => formatter
                .debug_struct("HistoryExportRoomProgressed")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("phase", phase)
                .field("counts", counts)
                .finish(),
            Self::HistoryExportRoomSettled {
                request_id,
                phase,
                counts,
                failure_kind,
                ..
            } => formatter
                .debug_struct("HistoryExportRoomSettled")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("phase", phase)
                .field("counts", counts)
                .field("failure_kind", failure_kind)
                .finish(),
            Self::SavedMessagesHydrated { items } => formatter
                .debug_struct("SavedMessagesHydrated")
                .field("item_count", &items.len())
                .finish(),
            Self::SavedMessagesLoadRequested { request_id } => formatter
                .debug_struct("SavedMessagesLoadRequested")
                .field("request_id", request_id)
                .finish(),
            Self::SavedMessagesLoaded { request_id, items } => formatter
                .debug_struct("SavedMessagesLoaded")
                .field("request_id", request_id)
                .field("item_count", &items.len())
                .finish(),
            Self::SavedMessagesLoadFailed {
                request_id,
                failure_kind,
            } => formatter
                .debug_struct("SavedMessagesLoadFailed")
                .field("request_id", request_id)
                .field("failure_kind", failure_kind)
                .finish(),
            Self::SavedMessageSaveRequested { request_id, .. } => formatter
                .debug_struct("SavedMessageSaveRequested")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("event_id", &"EventId(..)")
                .finish(),
            Self::SavedMessageUnsaveRequested { request_id, .. } => formatter
                .debug_struct("SavedMessageUnsaveRequested")
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("event_id", &"EventId(..)")
                .finish(),
            Self::SavedMessageOperationSucceeded {
                request_id,
                operation,
                items,
            } => formatter
                .debug_struct("SavedMessageOperationSucceeded")
                .field("request_id", request_id)
                .field("operation", operation)
                .field("item_count", &items.len())
                .finish(),
            Self::SavedMessageOperationFailed {
                request_id,
                operation,
                failure_kind,
                items,
            } => formatter
                .debug_struct("SavedMessageOperationFailed")
                .field("request_id", request_id)
                .field("operation", operation)
                .field("failure_kind", failure_kind)
                .field("reconciled_item_count", &items.as_ref().map(Vec::len))
                .finish(),
            Self::ImagePacksHydrated {
                account_pack,
                room_packs,
            } => formatter
                .debug_struct("ImagePacksHydrated")
                .field("has_account_pack", &account_pack.is_some())
                .field("room_count", &room_packs.len())
                .finish(),
            Self::ImagePacksLoadRequested { request_id } => formatter
                .debug_struct("ImagePacksLoadRequested")
                .field("request_id", request_id)
                .finish(),
            Self::ImagePacksLoaded {
                request_id,
                account_pack,
                room_packs,
            } => formatter
                .debug_struct("ImagePacksLoaded")
                .field("request_id", request_id)
                .field("has_account_pack", &account_pack.is_some())
                .field("room_count", &room_packs.len())
                .finish(),
            Self::ImagePacksLoadFailed {
                request_id,
                failure_kind,
            } => formatter
                .debug_struct("ImagePacksLoadFailed")
                .field("request_id", request_id)
                .field("failure_kind", failure_kind)
                .finish(),
            Self::ImagePackRoomUpdated { packs, .. } => formatter
                .debug_struct("ImagePackRoomUpdated")
                .field("room_id", &"RoomId(..)")
                .field("pack_count", &packs.len())
                .finish(),
            Self::ImagePackMutationRequested {
                request_id,
                operation,
            } => formatter
                .debug_struct("ImagePackMutationRequested")
                .field("request_id", request_id)
                .field("operation", operation)
                .finish(),
            Self::ImagePackMutationSucceeded {
                request_id,
                operation,
                scope,
                pack,
            } => formatter
                .debug_struct("ImagePackMutationSucceeded")
                .field("request_id", request_id)
                .field("operation", operation)
                .field("scope", scope)
                .field("has_pack", &pack.is_some())
                .finish(),
            Self::ImagePackMutationFailed {
                request_id,
                operation,
                failure_kind,
                reconciled,
            } => formatter
                .debug_struct("ImagePackMutationFailed")
                .field("request_id", request_id)
                .field("operation", operation)
                .field("failure_kind", failure_kind)
                .field("has_reconciled", &reconciled.is_some())
                .finish(),
            Self::ImagePackThumbnailRequested { request_id, .. } => formatter
                .debug_struct("ImagePackThumbnailRequested")
                .field("request_id", request_id)
                .field("mxc_uri", &"MxcUri(..)")
                .finish(),
            Self::ImagePackThumbnailUpdated { thumbnail, .. } => formatter
                .debug_struct("ImagePackThumbnailUpdated")
                .field("mxc_uri", &"MxcUri(..)")
                .field("thumbnail", thumbnail)
                .finish(),
            Self::GifPickerApiKeyHydrated { configured } => formatter
                .debug_struct("GifPickerApiKeyHydrated")
                .field("configured", configured)
                .finish(),
            Self::GifPickerApiKeyMutationRequested { request_id, saving } => formatter
                .debug_struct("GifPickerApiKeyMutationRequested")
                .field("request_id", request_id)
                .field("saving", saving)
                .finish(),
            Self::GifPickerApiKeyMutationSucceeded {
                request_id,
                configured,
            } => formatter
                .debug_struct("GifPickerApiKeyMutationSucceeded")
                .field("request_id", request_id)
                .field("configured", configured)
                .finish(),
            Self::GifPickerApiKeyMutationFailed {
                request_id,
                failure_kind,
            } => formatter
                .debug_struct("GifPickerApiKeyMutationFailed")
                .field("request_id", request_id)
                .field("failure_kind", failure_kind)
                .finish(),
            Self::GifPickerQueryRequested {
                request_id,
                query_kind,
                offset,
            } => formatter
                .debug_struct("GifPickerQueryRequested")
                .field("request_id", request_id)
                .field("query_kind", query_kind)
                .field("offset", offset)
                .finish(),
            Self::GifPickerQuerySucceeded {
                request_id,
                query_kind,
                results,
                has_more,
                next_offset,
            } => formatter
                .debug_struct("GifPickerQuerySucceeded")
                .field("request_id", request_id)
                .field("query_kind", query_kind)
                .field("result_count", &results.len())
                .field("has_more", has_more)
                .field("next_offset", next_offset)
                .finish(),
            Self::GifPickerQueryFailed {
                request_id,
                query_kind,
                failure_kind,
            } => formatter
                .debug_struct("GifPickerQueryFailed")
                .field("request_id", request_id)
                .field("query_kind", query_kind)
                .field("failure_kind", failure_kind)
                .finish(),
            Self::GifPickerSearchReset => formatter.write_str("GifPickerSearchReset"),
            Self::GifRemoteMediaRequested { .. } => formatter
                .debug_struct("GifRemoteMediaRequested")
                .field("url", &"GifUrl(..)")
                .finish(),
            Self::GifRemoteMediaUpdated { media_state, .. } => formatter
                .debug_struct("GifRemoteMediaUpdated")
                .field("url", &"GifUrl(..)")
                .field("media_state", media_state)
                .finish(),
            _ => formatter.write_str("AppAction(..)"),
        }
    }
}

/// Normalize an optional user-chosen device display name: trim surrounding
/// whitespace and treat empty/blank strings as unset (`None`) so callers fall
/// back to the platform default (#2158).
pub fn normalize_device_display_name(name: Option<&str>) -> Option<String> {
    name.map(str::trim)
        .filter(|trimmed| !trimmed.is_empty())
        .map(str::to_owned)
}

#[derive(Clone, Eq, PartialEq)]
pub struct LoginRequest {
    pub homeserver: String,
    pub username: String,
    pub password: AuthSecret,
    pub device_display_name: Option<String>,
}

impl fmt::Debug for LoginRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LoginRequest")
            .field("homeserver", &self.homeserver)
            .field("username", &"LoginIdentifier(..)")
            .field("password", &self.password)
            .field(
                "device_display_name",
                &self.device_display_name.as_ref().map(|_| "DeviceName(..)"),
            )
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct AuthSecret(String);

impl AuthSecret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose_secret(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for AuthSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AuthSecret(..)")
    }
}

impl Drop for AuthSecret {
    fn drop(&mut self) {
        use zeroize::Zeroize;

        self.0.zeroize();
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct RecoveryRequest {
    pub secret: AuthSecret,
}

impl fmt::Debug for RecoveryRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RecoveryRequest")
            .field("secret", &self.secret)
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub enum IdentityResetAuthRequest {
    OAuthApproved,
    UiaaPassword { password: AuthSecret },
}

impl fmt::Debug for IdentityResetAuthRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OAuthApproved => formatter.write_str("OAuthApproved"),
            Self::UiaaPassword { password } => formatter
                .debug_struct("UiaaPassword")
                .field("password", password)
                .finish(),
        }
    }
}
