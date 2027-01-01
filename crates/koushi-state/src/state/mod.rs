use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

// ── Existing cohesive submodules (pre-#87) ──────────────────────────────────
pub mod media_download;
mod metadata_recency;
pub mod search_crawler;

// ── New per-feature submodules (#87 Phase 2) ────────────────────────────────
mod account_notifications;
mod activity;
mod auth_failure;
mod basic_operation;
mod cjk;
mod composer_draft;
mod contact_security;
mod directory;
mod e2ee;
mod errors;
mod files_view;
mod gif_picker;
mod history_export;
mod history_keys;
mod image_packs;
mod indexing_policy;
pub use history_keys::{
    HistoryKeyRecoveryFailure, HistoryKeyRecoveryState, HistoryKeyRecoveryStatus,
    history_key_request_targets_all,
};
pub use indexing_policy::{
    EffectiveIndexingPolicy, LocalIndexingOverride, LocalIndexingSource, disabled_indexing_rooms,
    disabled_indexing_rooms_while_pending, effective_room_indexing_policy,
    effective_space_indexing_policy, indexing_override_for,
};
mod invite_workflow;
mod live_signals;
mod local_encryption;
mod mention;
mod native_attention;
mod navigation;
mod notification_delivery;
mod poll;
mod preview_formula;
mod profile;
mod room;
mod room_activity;
mod room_interactions;
mod room_management;
mod saved_messages;
mod search;
mod sender_device_advisories;
mod session;
mod session_status;
mod settings;
mod shared;
mod sliding_sync;
mod space_children;
mod space_members;
mod sync;
mod thread;
mod timeline;

#[cfg(any(test, feature = "test-hooks"))]
pub use shared::counters as shared_counters;
pub use shared::{RoomCollection, Shared, SharedMap, SharedVec};

// ── Re-exports: media_download ──────────────────────────────────────────────
pub use media_download::{MediaTransferProgress, TimelineMediaDownloadState};
pub use metadata_recency::{MetadataRecency, bound_metadata};

// ── Re-exports: search_crawler ──────────────────────────────────────────────
pub use search_crawler::{
    SearchCrawlerFailureKind, SearchCrawlerLastActive, SearchCrawlerLastActiveStatus,
    SearchCrawlerRoomState, SearchCrawlerSettings, SearchCrawlerSpeed, SearchCrawlerState,
};

// ── Re-exports: errors ──────────────────────────────────────────────────────
pub use composer_draft::{
    ComposerDraftProtection, MAX_LIVE_COMPOSER_ROOM_TOMBSTONES, MAX_LIVE_COMPOSER_THREAD_TOMBSTONES,
};
pub use errors::{AppError, OperationFailureKind};

// ── Re-exports: contact security details (#1024) ───────────────────────────
pub use contact_security::{
    ContactDeviceCounts, ContactDeviceSignature, ContactDevicesStatus, ContactIdentityVerification,
    ContactSecurityFailureKind, ContactSecurityLoadState, ContactSecurityState,
    ContactSecuritySummary, ContactVerificationDirectChat, ContactVerificationOffer,
};

// ── Re-exports: sender device advisories (#1494) ──────────────────────────
pub use sender_device_advisories::SenderDeviceAdvisoriesState;

// ── Re-exports: image_packs (#52) ───────────────────────────────────────────
pub use gif_picker::{
    GifContentRating, GifPickerFailureKind, GifPickerKeyMutation, GifPickerSearchState,
    GifPickerSettings, GifPickerState, GifProviderKind, GifQueryKind, GifRemoteMediaState,
    GifSearchResult, MAX_GIF_PICKER_MEDIA_CACHE_ENTRIES, MAX_GIF_SEARCH_PAGE_LIMIT,
};
pub use image_packs::{
    ImagePack, ImagePackExportPayload, ImagePackImage, ImagePackImageInfo, ImagePackInfo,
    ImagePackScope, ImagePackUsage, ImagePacksFailureKind, ImagePacksLoadState,
    ImagePacksOperation, ImagePacksOperationState, ImagePacksPendingMutation,
    ImagePacksResolvedView, ImagePacksState, MAX_IMAGE_PACK_SHORTCODE_LEN, ResolvedCustomEmoji,
    ResolvedImagePackEntry, ResolvedImagePackSection, ResolvedMxcEmoji, ResolvedRoomImagePacks,
    apply_add_image_to_pack, apply_remove_image_from_pack, apply_set_shortcode_in_pack,
    effective_image_usage, image_pack_from_export_payload, image_pack_to_export_payload,
    normalize_image_pack, normalize_image_pack_export_payload, normalize_shortcode,
    normalize_usage, resolve_composer_document_custom_emojis, resolve_composer_shortcodes_in_html,
    resolve_composer_text_custom_emojis, resolve_custom_emoji_by_mxc,
    resolve_custom_emoji_shortcode, resolve_image_packs_view, resolve_reaction_key_for_send,
    validate_image_pack_scope, validate_mxc_uri,
};

// ── Re-exports: polls (#50) ─────────────────────────────────────────────────
pub use poll::{
    POLL_MAX_OPTIONS, POLL_MIN_OPTIONS, PollAggregate, PollEndInput, PollKind,
    PollOptionProjection, PollOptionSpec, PollResponseInput, PollSelectionEvent, PollStartInput,
    PollValidationError, PollVoteValidationError, TimelinePoll, ValidatedPollStart,
    poll_ended_fallback_text, project_poll_from_votes, validate_poll_start, validate_poll_vote,
};

// ── Re-exports: saved_messages (#60) ────────────────────────────────────────
pub use saved_messages::{
    MAX_SAVED_MESSAGE_TIMESTAMP_MS, SavedMessageItem, SavedMessagesAccountData,
    SavedMessagesFailureKind, SavedMessagesLoadState, SavedMessagesOperation,
    SavedMessagesOperationState, SavedMessagesPendingMutation, SavedMessagesState,
    apply_save_to_saved_messages, apply_unsave_to_saved_messages, is_valid_saved_message_timestamp,
    normalize_saved_messages, validate_saved_message_target,
};

// ── Re-exports: account notifications ───────────────────────────────────────
pub use account_notifications::{
    AccountNotificationsFailureKind, AccountNotificationsLoadState, AccountNotificationsOperation,
    AccountNotificationsOperationState, AccountNotificationsSnapshot, AccountNotificationsState,
    MAX_NOTIFICATION_EMAIL_LEN, MAX_NOTIFICATION_KEYWORD_CHARS, MAX_NOTIFICATION_KEYWORDS,
    NotificationCategory, NotificationCategoryState, NotificationCategoryStates,
    NotificationEmailAddress, NotificationEmailManagement, NotificationKeywordRuleState,
    PendingNotificationEmail, ServerEmailDelivery, normalize_notification_email,
    normalize_notification_keyword, normalize_notification_keyword_removal,
};

// ── Re-exports: sync ────────────────────────────────────────────────────────
pub use sync::{SYNC_REASON_STALLED, SyncLifecycleStatus, SyncState};

// ── Re-exports: auth failure vocabulary (#1268) ─────────────────────────────
pub use auth_failure::{
    AuthFailureDetail, AuthFailureStage, AuthFailureTransport, AuthMatrixErrorKind, AuthMethod,
    DelegatedAuthMethod,
};

// ── Re-exports: session ─────────────────────────────────────────────────────
pub use session::{
    AccountManagementCapabilities, AccountManagementOperation, AccountManagementState,
    AccountManagementUrl, AuthDiscoveryState, AuthFailureKind, CapabilityState, ConversationAccess,
    CurrentDeviceTrustState, DelegatedAuthLinks, DeviceCleanupAuthMode, DeviceCleanupFailureKind,
    DeviceCleanupLocalMode, DeviceCleanupOfferReason, DeviceCleanupRemoteOutcome,
    DeviceCleanupState, LoginAttemptId, LoginFlow, LoginFlowKind, OtherSessionsSignOutAuth,
    OtherSessionsSignOutCapability, PendingKeyCountBucket, ProvisionalPhase, QrLoginState,
    RecoveryMethod, SecureBackupFailureDetail, SecureBackupFailureStage,
    SecureBackupFailureTransport, SecureBackupGateFailureKind, SecureBackupGateState,
    SecureBackupInspectionFailure, SecureBackupMatrixErrorKind, SecureBackupSetupAdmission,
    SecureBackupSetupIntent, SessionAuthenticationMethod, SessionInfo, SessionLockReason,
    SessionState, SoftLogoutReauthState, VerificationAccountKind, VerificationGateFailureKind,
    VerificationGateRejectReason, VerificationGateState, VerificationMethod,
    VerificationMethodCapability, secure_backup_failure_is_retryable,
};
pub use session_status::{
    ArmedSessionStatusCheck, CurrentSessionBackupState, CurrentSessionStatusDetails,
    CurrentSessionStatusFailureKind, CurrentSessionStatusState, CurrentSessionSyncState,
    OwnIdentityVerification, SESSION_STATUS_FAILURE_BACKOFF_BASE_MS,
    SESSION_STATUS_FAILURE_BACKOFF_CAP_MS, SESSION_STATUS_FRESHNESS_MS,
    SESSION_STATUS_SCHEDULED_REQUEST_ID_BASE, SessionStatusCheckDecision, SessionStatusCheckStats,
    SessionStatusRefreshTrigger, SessionStatusSchedule, session_status_failure_backoff_ms,
};
pub use sliding_sync::{
    SlidingSyncAdmission, SlidingSyncAdmissionKind, SlidingSyncAdmissionSource,
    SlidingSyncCapabilityFailureKind, SlidingSyncCapabilityResult, SlidingSyncCapabilityState,
    SlidingSyncPositiveEvidence, SlidingSyncRevalidationState,
};

// ── Re-exports: settings ────────────────────────────────────────────────────
pub use settings::{
    AccountDisplaySettings, AccountNotificationSettings, AccountSearchCrawlerSettings,
    AccountSettingsValues, AgentAccountPatch, AgentAccountRole, AgentAccounts, AppDisplaySettings,
    AppSettingsValues, AppearanceSettings, ComposerSendShortcut, ComposerSettings, DisplayDensity,
    DisplaySettings, EmojiPreference, FontPreference, ImageUploadCompressionMode,
    ImageUploadCompressionPolicy, KeyboardSettings, LinkPreviewSettingsState, LocaleSettings,
    MAX_QUICK_REACTION_CHARS, MAX_QUICK_REACTIONS, McpSettings, MediaSettings,
    MentionAllowedSenders, NotificationSettings, QuickReactionsSettings, RoomHistorySettings,
    RoomNotificationMode, RoomNotificationModeOperation, RoomNotificationSettings, RoomPreference,
    RoomPreferencesState, RoomUrlPreviews, SIDEBAR_HOME_SCOPE_KEY, SettingsPatch,
    SettingsPatchScope, SettingsPersistenceState, SettingsState, SettingsValues, SidebarCategory,
    SidebarCollapsedSections, SidebarScopeSettings, SidebarSectionKind, SidebarSectionPatch,
    SidebarSectionReveal, SidebarSectionSettings, SidebarSettings, TextDirectionPreference,
    ThemePreference, ThreadListOrder, TypographySettings, UpdatesSettings, WebViewSettings,
    WindowSettings, sidebar_scope_key,
};

// ── Re-exports: notification delivery ───────────────────────────────────────
pub use notification_delivery::{
    BoundedNotificationDeliveryText, DEFAULT_NOTIFICATION_DELIVERY_PREFIX_GRAPHEMES,
    DEFAULT_NOTIFICATION_SENDER_NAME, DEFAULT_RESEND_FROM_ADDRESS, DEFAULT_SERVERCHAN_ENDPOINT,
    MAX_NOTIFICATION_DELIVERY_DWELL_SECS, MAX_NOTIFICATION_DELIVERY_MESSAGE_SOURCE_CHARS,
    MAX_NOTIFICATION_DELIVERY_MIN_INTERVAL_SECS, MAX_NOTIFICATION_DELIVERY_PREFIX_GRAPHEMES,
    MAX_NOTIFICATION_DELIVERY_SINKS, NOTIFICATION_DELIVERY_MAIL_TEXT_BUDGET,
    NOTIFICATION_DELIVERY_SERVERCHAN_TEXT_BUDGET, NotificationDeliveryContent,
    NotificationDeliveryContentConsent, NotificationDeliveryOutcomeState,
    NotificationDeliveryPartnerLabel, NotificationDeliveryPresetState,
    NotificationDeliverySettings, NotificationDeliverySinkState, NotificationDeliveryState,
    NotificationDeliveryTarget, NotificationDeliveryTargets, NotificationDeliveryTiming,
    NotificationSinkConfig, NotificationSinkSettings, SmtpTls,
    bounded_notification_delivery_message_source,
};

// ── Re-exports: profile ─────────────────────────────────────────────────────
pub use preview_formula::PreviewFormula;
pub use profile::{
    AvatarImage, AvatarThumbnailFailureKind, AvatarThumbnailState, IgnoredUserUpdateState,
    LocalUserAliasUpdateState, OwnProfile, ProfileResolution, ProfileResolutionInput,
    ProfileResolutionSource, ProfileState, ProfileUpdateRequest, ProfileUpdateState, UserProfile,
    genuine_sender_name_hint, is_ignored_user, matrix_account_name, normalize_local_user_alias,
    refresh_profile_user_display_projection, refresh_room_settings_member_display_projection,
    refresh_room_summary_display_projection, refresh_room_summary_display_projection_shared,
    resolve_optional_user_display_name, resolve_optional_user_display_name_in_room,
    resolve_people_label, resolve_sender_label, resolve_sender_label_ref,
    resolve_timeline_user_display_label, resolve_timeline_user_display_label_in_room,
    resolve_user_display_name,
};

// ── Re-exports: space children ────────────────────────────────────────────
pub use space_children::{
    RECENTLY_JOINED_ROOM_LIMIT, RecentlyJoinedRoomIds, SpaceChildMembership,
    SpaceChildSuggestedEditState, SpaceChildSummary, SpaceChildrenLoadState, SpaceChildrenState,
    SuggestedRoomCandidate, SuggestedRoomJoinOutcome, SuggestedRoomJoinResult, SuggestedRoomsOffer,
};

// ── Re-exports: space members ─────────────────────────────────────────────
pub(crate) use space_members::resolve_entry as resolve_space_member_entry;
pub use space_members::{
    SpaceMemberEntry, SpaceMemberInviteOutcome, SpaceMemberMembership, SpaceMemberRoleFailureKind,
    SpaceMemberRoleOption, SpaceMemberRoleUpdateOutcome, SpaceMembersCommandRejection,
    SpaceMembersOperationState, SpaceMembersProjection, SpaceMembersState,
    admit_space_member_cancellation, admit_space_member_invite, admit_space_member_role,
    admit_space_members_load, refresh_space_member_display_projection,
    resolve_space_members_projection, sort_entries,
};

// ── Re-exports: room ────────────────────────────────────────────────────────
pub(crate) use room::compare_conversation_activity;
pub use room::{
    ConversationActivity, ConversationActivitySource, InvitePreview, RoomAttentionKind,
    RoomAttentionProjection, RoomAttentionSummary, RoomLatestEventSummary, RoomNamePlaceholder,
    RoomReadActivity, RoomSummary, RoomTagInfo, RoomTagKind, RoomTags, SpaceSummary,
    room_activity_unread_count, room_attention_kind, room_attention_projection,
    room_attention_summary,
};

// ── Re-exports: room_activity ───────────────────────────────────────────────
pub use room_activity::{RoomActivityRecord, RoomActivityState};

// ── Re-exports: invite_workflow ─────────────────────────────────────────────
pub use invite_workflow::{
    INVITE_ALREADY_IN_SPACE_MESSAGE, InviteDestination, InviteDestinationKind,
    InviteDestinationResult, InviteDestinationResultKind, InviteHistoryPolicy,
    InviteHistoryReadiness, InviteOperationState, InviteScopeOption, InviteScopePlan,
    InviteScopeSelection, InviteSelectedTarget, InviteTargetCandidate, InviteTargetCandidateSource,
    InviteTargetCandidateStatus, InviteTargetQueryState, InviteWorkflowState,
    build_invite_history_policy, build_invite_scope_plan, build_invite_target_query_state,
    invite_notice_from_results, selected_target_from_query,
};

// ── Re-exports: room_interactions ──────────────────────────────────────────
pub use room_interactions::{
    PinOp, PinOperationState, PinnedEvent, PinnedEventState, ReplyQuote, ReplyQuoteCodeBlock,
    ReplyQuoteFormattedBody, ReplyQuoteMedia, ReplyQuoteMediaKind, ReplyQuoteState,
    RoomInteractionState,
};

// ── Re-exports: navigation ──────────────────────────────────────────────────
pub use navigation::{
    EventNavigationFailureKind, EventNavigationSource, EventNavigationState, FocusedContextState,
    HomeSelection, MAX_SPACE_LOCAL_PRESENTATIONS, MainTimelineAnchor, MissingTargetPolicy,
    NavigationPreferenceUpdate, NavigationState, RoomListEntryKind, RoomListFailureKind,
    RoomListFilter, RoomListProjection, RoomListProjectionItem, RoomListReadiness, RoomListSort,
    RoomListSource, SpaceConversationSurface, SpaceLocalPresentation, SpaceLocalPresentations,
    SpaceNavigationSelection, TimelineScrollAnchor, TimelineScrollAnchorEdge,
    compute_room_list_projection,
};

// ── Re-exports: activity ────────────────────────────────────────────────────
pub use activity::{
    ActivityMarkReadState, ActivityMarkReadTarget, ActivityResolutionState, ActivityRow,
    ActivityRowKind, ActivityState, ActivityStream, ActivityTab, sort_activity_rows,
};

// ── Re-exports: directory ───────────────────────────────────────────────────
pub use directory::{
    DirectoryJoinState, DirectoryPreviewJoinability, DirectoryPreviewMembership,
    DirectoryPreviewState, DirectoryQuery, DirectoryQueryState, DirectoryRoomPreview,
    DirectoryRoomSummary, DirectoryState,
};

// ── Re-exports: room_management ─────────────────────────────────────────────
pub use room_management::{
    CreateRoomAccessPreview, CreateRoomAccessPreviewInput, CreateRoomAccessRejection,
    CreateRoomAccessSeed, RestrictedConditions, RoomAccessCondition, RoomAccessDraft,
    RoomAccessDraftScope, RoomAccessObservation, RoomAccessPolicy, RoomAccessPreview,
    RoomAccessPreviewContext, RoomAllowTarget, RoomAllowTargetKind, RoomHistoryVisibility,
    RoomJoinRule, RoomManagementOperationKind, RoomManagementOperationState, RoomManagementState,
    RoomMemberMembership, RoomMemberRole, RoomMemberRoleOption, RoomMemberSummary,
    RoomModerationAction, RoomPermissionFacts, RoomSettingChange, RoomSettingsSnapshot,
    UserTrustState, access_policy_target_rejection, canonical_access_policy,
    confirmed_access_policy, confirmed_room_access_outcome, preview_create_room_access,
    preview_room_access_draft,
};

// ── Re-exports: e2ee ────────────────────────────────────────────────────────
pub use e2ee::{
    CrossSigningStatus, DeviceTrustLevel, DeviceTrustSummary, E2eeKeyManagementState,
    E2eeRecoveryState, E2eeTrustState, IdentityResetAuthType, IdentityResetState,
    KeptRecoveryKeyState, KeyBackupStatus, KeyUploadHealth, OWN_SESSION_CHECK_INTERVAL_MS,
    OWN_SESSION_CHECK_RETRY_MS, RECOVERY_KEY_QUESTION_INTERVAL_MS, RECOVERY_KEY_QUESTIONS,
    RecoveryKeyDeliveryState, RecoveryKeyMaterial, RecoveryKeyQuestions, RoomKeyExportState,
    RoomKeyImportState, SasEmoji, SecureBackupPassphraseChangeState, SecureBackupSetupState,
    TrustOperationFailureKind, UnverifiedOwnSessionsAlert, VerificationCancelReason,
    VerificationFlowState, VerificationInitiator, VerificationTarget, own_session_check_due_at_ms,
    unverified_own_sessions_alert,
};

// ── Re-exports: local_encryption ────────────────────────────────────────────
pub use local_encryption::{LocalEncryptionHealth, LocalEncryptionState};

// ── Re-exports: native_attention ─────────────────────────────────────────────
pub(crate) use native_attention::native_attention_projection_from_rooms_with_live_room;
pub use native_attention::{
    DirectPartner, NativeAttentionCandidate, NativeAttentionCapabilities,
    NativeAttentionCapability, NativeAttentionContext, NativeAttentionDispatchId,
    NativeAttentionDispatchState, NativeAttentionObservationKind, NativeAttentionProjection,
    NativeAttentionProjectionInput, NativeAttentionSoundOutcome, NativeAttentionState,
    NativeAttentionSummary, NativeAttentionSuppressionReason, NativeNotificationPayload,
    NativeNotificationTarget, RoomAttentionCandidate, attention_room_candidates,
    attention_room_candidates_for_state, attention_room_notification_modes,
    native_attention_capabilities_for_platform, native_attention_projection_from_rooms,
    native_attention_state_from_rooms,
};

// #1818: the attention handle stays inside the crate; only the reducer compares it.
pub(crate) use native_attention::native_attention_room_handle;

// ── Re-exports: cjk ─────────────────────────────────────────────────────────
pub use cjk::{
    CjkCollationProfile, CjkNormalizationProfile, CjkTextPolicyState, JapaneseCatalogProfile,
};

// ── Re-exports: timeline ────────────────────────────────────────────────────
pub use timeline::{
    AssistantDraftMarker, ComposerDraftPersistenceEntry, ComposerDraftPersistenceImportError,
    ComposerDraftPersistenceProjection, ComposerDraftStore, ComposerMode, ComposerState,
    ComposerSubmissionRecord, ComposerSubmissionRegistry, MAX_PERSISTED_COMPOSER_DRAFT_BYTES,
    MAX_PERSISTED_COMPOSER_DRAFT_ROOM_COUNT, MAX_PERSISTED_COMPOSER_DRAFT_THREAD_COUNT,
    MediaGalleryPagination, MediaGalleryStore, MediaPreparationFailureKind,
    PendingComposerSendKind, PreparedUploadFormat, PreparedUploadVariant, ScheduledSendCapability,
    ScheduledSendHandle, ScheduledSendItem, ScheduledSendStore, ScheduledSendsListState,
    ScheduledSendsScope, StagedUploadCompressionChoice, StagedUploadFormatChoice, StagedUploadItem,
    StagedUploadKind, StagedUploadOutputSelection, StagedUploadPreparation,
    StagedUploadResizeChoice, TimelineContinuityInspection, TimelineContinuityState,
    TimelineGapRepairFailureKind, TimelineMediaGalleryItem, TimelineMediaGalleryMedia,
    TimelineMediaGallerySource, TimelineMediaGalleryThumbnail, TimelineMediaKind,
    TimelinePaneState, UploadStagingStore, staged_upload_item_with_completed_output,
    staged_upload_send_consumes_composer_draft, staged_uploads_are_sendable,
};

// ── Re-exports: thread ──────────────────────────────────────────────────────
pub use thread::{
    ThreadAttentionState, ThreadOpenIntent, ThreadPaneState, ThreadRootAttention,
    ThreadRootProjectionState, ThreadRootProjectionStatus, ThreadsListItem, ThreadsListScope,
    ThreadsListState, sort_threads_list_items,
};

// ── Re-exports: search ──────────────────────────────────────────────────────
pub use search::{
    SearchMatchField, SearchMatchKind, SearchResult, SearchRoomFilter, SearchScope, SearchState,
    TextRange, search_query_too_short,
};

// ── Re-exports: files_view ──────────────────────────────────────────────────
pub use files_view::{
    AttachmentFilter, AttachmentKind, AttachmentResult, AttachmentScope, AttachmentSort,
    FilesViewScope, FilesViewState,
};

// ── Re-exports: history_export ──────────────────────────────────────────────
pub use history_export::{
    HistoryExportFailureKind, HistoryExportRange, HistoryExportRoom, HistoryExportRoomCounts,
    HistoryExportRoomFailureKind, HistoryExportRoomPhase, HistoryExportRoomSkipReason,
    HistoryExportScope, HistoryExportState,
};

// ── Re-exports: basic_operation ─────────────────────────────────────────────
pub use basic_operation::{
    BasicOperationRequest, BasicOperationState, SpaceChildLinkOutcome, SpaceChildLinkResult,
    SpaceChildLinkResults,
};

// ── Re-exports: live_signals ────────────────────────────────────────────────
pub use live_signals::{
    LiveEventReceiptSummary, LiveEventReceiptSummaryUpdate, LiveEventReceipts, LiveReadReceipt,
    LiveRoomSignalUpdate, LiveSignalsState, LiveTypingUser, PresenceKind, ReceiptScope,
    RoomLiveSignals, enrich_live_receipt, refresh_live_receipt_display_projection,
    refresh_live_typing_user_display_projection, resolve_live_receipt_profile,
};

// ── Re-exports: mention candidates ──────────────────────────────────────────
pub use mention::{
    MAX_MENTION_CANDIDATE_TARGETS, MentionCandidate, MentionCandidateMembership,
    MentionCandidatesCompleteness, MentionCandidatesFailureKind, MentionCandidatesState,
    MentionCandidatesTarget, MentionSurface, RoomMentionPermission,
};

// ── Helper used by search_crawler submodule via crate::state::default_true ──
pub(crate) fn default_true() -> bool {
    true
}

// ── AppState ─────────────────────────────────────────────────────────────────
/// #1238 diagnostic (temporary): where an unopened thread's replies stop being
/// delivered to this client. Recorded once per room from the authenticated client
/// so the QA can name the boundary instead of inferring it from a badge.
/// Session-scoped and never serialized to the webview.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ThreadDeliveryDiagnostic {
    /// The server advertises `org.matrix.msc4306` and the client opted in.
    pub capability_advertised: Option<bool>,
    /// A thread subscription request was sent for a root the room window exposed.
    pub subscribe_attempted: bool,
    /// That request was accepted.
    pub subscribe_succeeded: Option<bool>,
    /// The SDK thread cache was read for that root.
    pub thread_cache_read: bool,
    pub thread_cache_unread: u64,
    pub thread_cache_notifications: u64,
    pub thread_cache_mentions: u64,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct AppState {
    pub session: SessionState,
    #[serde(default)]
    pub session_lock_reason: Option<SessionLockReason>,
    #[serde(default)]
    pub secure_backup_gate: SecureBackupGateState,
    #[serde(skip)]
    pub sliding_sync_account_epoch: u64,
    /// Core-owned process-unique lifetime fence for transient secret disclosure.
    #[serde(default)]
    pub session_disclosure_epoch: u64,
    #[serde(skip)]
    pub sliding_sync_capability: SlidingSyncCapabilityState,
    /// #1238 diagnostic (temporary): see [`ThreadDeliveryDiagnostic`].
    #[serde(skip)]
    pub thread_delivery: ThreadDeliveryDiagnostic,
    /// #1259/#1238: per-root SDK thread-cache attention, keyed by
    /// `(room_id, root_event_id)`. The Threads list rows read the unread half and
    /// the reducer sums both halves into the room's thread badge fields.
    #[serde(skip)]
    pub thread_unread: SharedMap<(String, String), ThreadRootAttention>,
    /// #1683: per room, the activity the last successful local mark-read
    /// cleared. Decides which later unread snapshots are stale.
    #[serde(skip)]
    pub locally_read_activity: SharedMap<String, RoomReadActivity>,
    #[serde(default)]
    pub device_cleanup: DeviceCleanupState,
    #[serde(default)]
    pub current_session_status: CurrentSessionStatusState,
    /// #1009: reducer-owned check scheduling; not rendered.
    #[serde(skip)]
    pub current_session_status_schedule: SessionStatusSchedule,
    pub auth: AuthDiscoveryState,
    #[serde(default)]
    pub account_management_url: Option<AccountManagementUrl>,
    #[serde(default)]
    pub account_management: AccountManagementState,
    #[serde(default)]
    pub account_management_capabilities: AccountManagementCapabilities,
    /// Server-owned account notification settings (#981).
    #[serde(default)]
    pub account_notifications: AccountNotificationsState,
    /// Personal saved message bookmarks (`app.koushi.saved_messages`, #60).
    #[serde(default)]
    pub saved_messages: SavedMessagesState,
    /// Custom emoji and sticker image packs (`im.ponies.user_emotes` + `m.image_pack`, #52).
    #[serde(default)]
    pub image_packs: ImagePacksState,
    /// Opt-in GIF picker and remote GIF media cache (#2202).
    #[serde(default)]
    pub gif_picker: GifPickerState,
    /// Security details of the contact whose User info is open (#1024).
    #[serde(default)]
    pub contact_security: ContactSecurityState,
    /// Senders with devices they never confirmed, per open room (#1494).
    #[serde(default)]
    pub sender_device_advisories: SenderDeviceAdvisoriesState,
    #[serde(default)]
    pub soft_logout_reauth: SoftLogoutReauthState,
    #[serde(default)]
    pub qr_login: QrLoginState,
    pub settings: SettingsState,
    /// #1427: the device-local notification delivery channel's runtime facts - which
    /// sinks hold a credential and how their last send ended. App scope, never
    /// persisted, and never a secret value. The channel's settings live in
    /// `settings.values.delivery`.
    #[serde(default)]
    pub notification_delivery: NotificationDeliveryState,
    #[serde(default)]
    pub link_preview_settings: LinkPreviewSettingsState,
    #[serde(default)]
    pub room_preferences: RoomPreferencesState,
    /// #1364: newest conversation activity observed per room. Merged into
    /// `rooms` before the room-list projection runs, so Recent-first ordering
    /// survives a restart. A local cache; never published to the frontend.
    #[serde(skip)]
    pub room_activity: RoomActivityState,
    pub profile: ProfileState,
    #[serde(default)]
    pub space_children: SpaceChildrenState,
    #[serde(default)]
    pub space_members: SpaceMembersState,
    pub sync: SyncState,
    #[serde(default)]
    pub sync_generation: u64,
    pub navigation: NavigationState,
    pub spaces: Vec<SpaceSummary>,
    /// In-flight `m.space_order` writes shown before sync confirms them, by
    /// Space ID (see `space_order::reconcile_space_order_echoes`).
    #[serde(skip)]
    pub space_order_echoes: BTreeMap<String, crate::space_order::SpaceOrderEcho>,
    pub rooms: SharedVec<RoomSummary>,
    pub invites: Vec<InvitePreview>,
    #[serde(default)]
    pub invite_workflow: InviteWorkflowState,
    #[serde(default)]
    pub room_list: RoomListProjection,
    #[serde(default)]
    pub room_notification_settings: Shared<HashMap<String, RoomNotificationSettings>>,
    /// Local writes retain authority until the matching server policy is observed.
    #[serde(skip)]
    pub room_notification_awaiting_echo: HashMap<String, (u64, RoomNotificationMode)>,
    pub room_interactions: SharedMap<String, RoomInteractionState>,
    /// Each joined room's authoritative access condition, from its own
    /// `m.room.join_rules` (#1166). Empty until a room-list update has projected
    /// it; an absent room is "not yet known", never a guessed rule. Never derived
    /// from encryption, DM status, the viewer's membership or `can_join`.
    #[serde(default)]
    pub room_access: SharedMap<String, RoomAccessCondition>,
    /// The last authoritative/provisional observation behind `room_access`,
    /// per room (#1177). Kept apart from the displayed value so a locally
    /// accepted access/history value that has not been observed is never
    /// mistaken for an unchanged old observation.
    #[serde(skip)]
    pub room_access_observed: SharedMap<String, RoomAccessObservation>,
    /// The raw pre-send access condition of each room's last settings read
    /// (#1177), kept apart from the presentation-preserved `settings.access` so
    /// the reducer's admission check sees the facts the read actually found and
    /// agrees with Core's own pre-send verdict instead of the local accepted
    /// value. Cleared with the room's other access state.
    #[serde(skip)]
    pub room_access_pre_send: BTreeMap<String, RoomAccessCondition>,
    /// The highest create-editor session identity Rust has admitted (#1177). A
    /// stale `Open` at or below it is a retired lifetime and is rejected, so it
    /// can never recreate a draft or replace a newer one. Monotonic for the
    /// process; never serialized.
    #[serde(skip)]
    pub create_access_session_watermark: u64,
    #[serde(skip)]
    pub composer_drafts: ComposerDraftStore,
    #[serde(skip)]
    pub scheduled_sends: ScheduledSendStore,
    #[serde(skip)]
    pub upload_staging: UploadStagingStore,
    #[serde(skip)]
    pub media_gallery: MediaGalleryStore,
    pub directory: DirectoryState,
    pub room_management: RoomManagementState,
    #[serde(default)]
    pub mention_candidates: MentionCandidatesState,
    pub activity: ActivityState,
    pub timeline: TimelinePaneState,
    pub thread: ThreadPaneState,
    pub thread_attention: ThreadAttentionState,
    pub threads_list: ThreadsListState,
    /// #1160: the explicitly opened Home/Space scheduled-sends projection. Kept
    /// out of [`scheduled_sends`](Self::scheduled_sends) because only this slice
    /// is deliberately body-bearing for non-visible rooms while open.
    #[serde(default)]
    pub scheduled_sends_list: ScheduledSendsListState,
    #[serde(default)]
    pub thread_root_projections: ThreadRootProjectionState,
    pub focused_context: FocusedContextState,
    pub search: SearchState,
    /// Connection that submitted the current search request, so a result from
    /// another connection with the same connection-local sequence is refused.
    #[serde(default)]
    pub search_request_connection_id: Option<u64>,
    #[serde(default)]
    pub search_crawler: SearchCrawlerState,
    pub files_view: FilesViewState,
    #[serde(default)]
    pub history_export: HistoryExportState,
    pub basic_operation: BasicOperationState,
    /// Core-owned; the frontend reads the sidebar's Space add-rooms projection.
    #[serde(default)]
    pub space_child_links: SpaceChildLinkResults,
    /// Advisory address check of the create-room dialog (#1006).
    #[serde(default)]
    pub room_address_availability: crate::room_address::RoomAddressAvailabilityState,
    pub live_signals: LiveSignalsState,
    pub e2ee_trust: E2eeTrustState,
    pub local_encryption: LocalEncryptionState,
    pub native_attention: NativeAttentionState,
    #[serde(skip)]
    pub native_attention_context: NativeAttentionContext,
    pub cjk_text_policy: CjkTextPolicyState,
    pub errors: Vec<AppError>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            session: SessionState::SignedOut,
            session_lock_reason: None,
            secure_backup_gate: SecureBackupGateState::Inactive,
            sliding_sync_account_epoch: 0,
            session_disclosure_epoch: 0,
            sliding_sync_capability: SlidingSyncCapabilityState::Unknown,
            thread_delivery: ThreadDeliveryDiagnostic::default(),
            thread_unread: SharedMap::default(),
            locally_read_activity: SharedMap::default(),
            device_cleanup: DeviceCleanupState::Idle,
            current_session_status: CurrentSessionStatusState::Idle,
            current_session_status_schedule: SessionStatusSchedule::default(),
            auth: AuthDiscoveryState::Unknown,
            account_management_url: None,
            account_management: AccountManagementState::Idle,
            account_management_capabilities: AccountManagementCapabilities::default(),
            account_notifications: AccountNotificationsState::default(),
            saved_messages: SavedMessagesState::default(),
            image_packs: ImagePacksState::default(),
            gif_picker: GifPickerState::default(),
            contact_security: ContactSecurityState::default(),
            sender_device_advisories: SenderDeviceAdvisoriesState::default(),
            soft_logout_reauth: SoftLogoutReauthState::Idle,
            qr_login: QrLoginState::Idle,
            settings: SettingsState::default(),
            notification_delivery: NotificationDeliveryState::default(),
            link_preview_settings: LinkPreviewSettingsState::default(),
            room_preferences: RoomPreferencesState::default(),
            room_activity: RoomActivityState::default(),
            profile: ProfileState::default(),
            space_children: SpaceChildrenState::default(),
            space_members: SpaceMembersState::default(),
            sync: SyncState::Stopped,
            sync_generation: 0,
            navigation: NavigationState::default(),
            spaces: Vec::new(),
            space_order_echoes: BTreeMap::new(),
            rooms: SharedVec::default(),
            invites: Vec::new(),
            invite_workflow: InviteWorkflowState::default(),
            room_list: RoomListProjection::default(),
            room_notification_settings: Shared::default(),
            room_notification_awaiting_echo: HashMap::new(),
            room_interactions: SharedMap::default(),
            room_access: SharedMap::default(),
            room_access_observed: SharedMap::default(),
            room_access_pre_send: BTreeMap::new(),
            create_access_session_watermark: 0,
            composer_drafts: ComposerDraftStore::default(),
            scheduled_sends: ScheduledSendStore::default(),
            upload_staging: UploadStagingStore::default(),
            media_gallery: MediaGalleryStore::default(),
            directory: DirectoryState::default(),
            room_management: RoomManagementState::default(),
            mention_candidates: MentionCandidatesState::default(),
            activity: ActivityState::default(),
            timeline: TimelinePaneState::default(),
            thread: ThreadPaneState::Closed,
            thread_attention: ThreadAttentionState::Closed,
            threads_list: ThreadsListState::Closed,
            scheduled_sends_list: ScheduledSendsListState::Closed,
            thread_root_projections: ThreadRootProjectionState::default(),
            focused_context: FocusedContextState::Closed,
            search: SearchState::Closed,
            search_request_connection_id: None,
            search_crawler: SearchCrawlerState::default(),
            files_view: FilesViewState::Closed,
            history_export: HistoryExportState::Idle,
            basic_operation: BasicOperationState::Idle,
            space_child_links: SpaceChildLinkResults::default(),
            room_address_availability: Default::default(),
            live_signals: LiveSignalsState::default(),
            e2ee_trust: E2eeTrustState::default(),
            local_encryption: LocalEncryptionState::Unknown,
            native_attention: NativeAttentionState::default(),
            native_attention_context: NativeAttentionContext::default(),
            cjk_text_policy: CjkTextPolicyState::default(),
            errors: Vec::new(),
        }
    }
}

// #1985: `AppState` is the app's general diagnostic dump (`format!("{state:?}")`
// is what a failing test or a log line prints), and it reaches account, room and
// event identities, message text, drafts and previews through dozens of leaf
// types. Its `Debug` therefore renders this account's shape: kinds, booleans and
// counts. Sub-states whose own `Debug` is already a summary stay, because they
// carry nothing private and their presence is what a reader looks for first.
impl std::fmt::Debug for AppState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AppState")
            .field("session", &self.session)
            .field("session_lock_reason", &self.session_lock_reason)
            .field("secure_backup_gate", &self.secure_backup_gate)
            .field(
                "sliding_sync_account_epoch",
                &self.sliding_sync_account_epoch,
            )
            .field("session_disclosure_epoch", &self.session_disclosure_epoch)
            .field("sliding_sync_capability", &self.sliding_sync_capability)
            .field("thread_delivery", &self.thread_delivery)
            .field("sync", &self.sync)
            .field("conversation_access", &self.conversation_access())
            .field("sync_generation", &self.sync_generation)
            .field("navigation", &self.navigation)
            .field("profile", &self.profile)
            .field("saved_messages", &self.saved_messages)
            .field("image_packs", &self.image_packs)
            .field("gif_picker", &self.gif_picker)
            .field("activity", &self.activity)
            .field("basic_operation", &self.basic_operation)
            .field("current_session_status", &self.current_session_status)
            .field("contact_security", &self.contact_security)
            .field("files_view", &self.files_view)
            .field("history_export", &self.history_export)
            .field("local_encryption", &self.local_encryption)
            .field("room_address_availability", &self.room_address_availability)
            .field("room_management", &self.room_management)
            .field("space_members", &self.space_members)
            .field("timeline", &self.timeline)
            .field("thread", &self.thread)
            .field("mention_candidates", &self.mention_candidates)
            .field("search_crawler", &self.search_crawler)
            .field("live_signals", &self.live_signals)
            .field("sender_device_advisories", &self.sender_device_advisories)
            .field("composer_drafts", &self.composer_drafts)
            .field("scheduled_sends", &self.scheduled_sends)
            .field("upload_staging", &self.upload_staging)
            .field("media_gallery", &self.media_gallery)
            .field(
                "sidebar_scope_preferences",
                &self.settings.values.sidebar.scope_preferences.len(),
            )
            .field(
                "notification_sinks",
                &self.notification_delivery.sinks.len(),
            )
            .field("thread_unread", &self.thread_unread.len())
            .field("locally_read_activity", &self.locally_read_activity.len())
            .field("spaces", &self.spaces.len())
            .field("space_order_echoes", &self.space_order_echoes.len())
            .field("rooms", &self.rooms.len())
            .field("invites", &self.invites.len())
            .field(
                "room_notification_settings",
                &self.room_notification_settings.len(),
            )
            .field(
                "room_notification_awaiting_echo",
                &self.room_notification_awaiting_echo.len(),
            )
            .field("room_interactions", &self.room_interactions.len())
            .field("room_access", &self.room_access.len())
            .field("room_access_observed", &self.room_access_observed.len())
            .field("room_access_pre_send", &self.room_access_pre_send.len())
            .field("space_child_links", &self.space_child_links.entries.len())
            .field("threads_list_items", &self.threads_list.items().len())
            .field("errors", &self.errors.len())
            .finish()
    }
}

impl AppState {
    /// Mutable access to one room by ID, recording only that entry in the
    /// shared room slice.
    pub fn room_mut(&mut self, room_id: &str) -> Option<&mut RoomSummary> {
        let index = self.rooms.iter().position(|room| room.room_id == room_id)?;
        self.rooms.get_mut(index)
    }

    /// The agent role of the account this state belongs to (#2110), if any.
    ///
    /// The single fact behind every owner-facing interruption: an agent
    /// account raises no OS notification, no sound and no badge, and its tab may
    /// be hidden. Its messages and unread state stay in the data. It is derived
    /// from the device's agent-account list and the session's user id, so it
    /// survives a sign-out and a sign-in of the same user.
    pub fn agent_role(&self) -> Option<AgentAccountRole> {
        let info = match &self.session {
            SessionState::Ready(info)
            | SessionState::Provisional { info, .. }
            | SessionState::AwaitingVerification { info, .. }
            | SessionState::Verifying { info, .. }
            | SessionState::AwaitingBootstrapConfirmation { info, .. }
            | SessionState::Rejecting { info, .. }
            | SessionState::Locked(info)
            | SessionState::CapabilityBlocked { info, .. }
            | SessionState::SwitchingAccount { info } => info,
            _ => return None,
        };
        self.settings.values.agent_accounts.role_for(&info.user_id)
    }

    pub fn is_agent_account(&self) -> bool {
        self.agent_role().is_some()
    }

    /// #1737: project the restored session's read and send admission from owned
    /// state. Nothing here is stored, so it can never disagree with the
    /// session, room-list readiness, or Secure Backup gate it reads.
    pub fn conversation_access(&self) -> ConversationAccess {
        let readable = crate::reducer::is_session_ready(self)
            && self.secure_backup_gate.admits_cached_reading();
        ConversationAccess {
            readable,
            list_authoritative: readable
                && matches!(self.room_list.readiness, RoomListReadiness::Ready { .. }),
            send_admitted: crate::encrypted_messaging_is_admitted(self),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn native_attention_context_is_process_local_and_defaults_focused() {
        let state = AppState::default();

        assert!(state.native_attention_context.window_focused);
        assert!(
            serde_json::to_value(&state)
                .unwrap()
                .get("native_attention_context")
                .is_none()
        );

        let restored: AppState = serde_json::from_value(serde_json::to_value(state).unwrap())
            .expect("serialized AppState should restore");
        assert!(restored.native_attention_context.window_focused);
    }

    #[test]
    fn timeline_media_download_state_serializes_as_tagged_union() {
        let pending = TimelineMediaDownloadState::Pending {
            progress: Some(MediaTransferProgress {
                current: 3,
                total: 10,
            }),
        };
        assert_eq!(
            serde_json::to_value(&pending).unwrap(),
            json!({
                "kind": "pending",
                "progress": { "current": 3, "total": 10 }
            })
        );

        let ready = TimelineMediaDownloadState::Ready {
            source_ref: "download/1234567890123456/6543210987654321".to_owned(),
            width: Some(640),
            height: Some(480),
            mime_type: Some("image/png".to_owned()),
        };
        assert_eq!(
            serde_json::to_value(&ready).unwrap(),
            json!({
                "kind": "ready",
                "source_ref": "download/1234567890123456/6543210987654321",
                "width": 640,
                "height": 480,
                "mime_type": "image/png"
            })
        );

        let failed = TimelineMediaDownloadState::Failed {
            failure_kind: OperationFailureKind::Network,
        };
        assert_eq!(
            serde_json::to_value(&failed).unwrap(),
            json!({ "kind": "failed", "failure_kind": "network" })
        );
    }
}
