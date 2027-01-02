// SDK-backed room projection futures exceed the default layout-query depth.
#![recursion_limit = "256"]

mod account_notifications;
mod auth;

pub use account_notifications::{
    AddNotificationEmailError, EMAIL_PUSHER_APP_ID, KEYWORD_PATTERN_MAX_CHARS,
    KEYWORD_RULE_ID_MAX_CHARS, KEYWORD_RULE_ID_PREFIX, KEYWORD_RULES_MAX, KeywordRule,
    MatrixKeywordRuleError, RuleActions, RuleWrite, add_keyword_rule, add_notification_email,
    build_account_notifications_snapshot, disable_email_notifications, email_notifications_active,
    encrypted_event_push_enabled, fetch_keyword_rules, fetch_push_ruleset,
    keyword_rules_from_ruleset, load_account_notifications, plan_account_push_writes,
    plan_category_writes, plan_keyword_rule, remove_keyword_rule, request_notification_email_token,
    set_account_push_enabled, set_email_notification_target, set_notification_category,
    summarize_categories,
};

mod client_session;
mod contact_security;
pub use contact_security::{
    ContactDeviceFacts, ContactIdentityFacts, ContactSecurityChanges, ContactVerificationFacts,
    SenderDeviceChanges, classify_contact_security, load_contact_security,
    observe_contact_security_changes, observe_sender_device_changes, read_contact_security,
    read_room_sender_device_advisories, read_users_with_unconfirmed_devices,
    request_user_verification,
};

mod e2ee;
mod history_reads;
mod image_packs;

pub use history_reads::{attribute_history_reads, measure_history_reads};
pub use image_packs::{
    LEGACY_ROOM_EMOTES_STATE_TYPE, MAX_IMAGE_PACK_UPLOAD_BYTES, ROOM_IMAGE_PACK_STATE_TYPE,
    USER_EMOTES_ACCOUNT_DATA_TYPE, add_image_to_pack, build_sticker_event_content,
    create_image_pack, delete_image_pack, get_cached_room_image_packs, get_image_pack,
    get_room_image_pack_for_key, get_room_image_packs, get_user_emotes_pack, import_image_pack,
    parse_image_pack_json, parse_image_pack_value, remove_image_from_pack,
    serialize_image_pack_json, set_room_image_pack, set_shortcode_in_pack, set_user_emotes_pack,
    upload_image_pack_media, write_image_pack,
};

mod login_store;
mod own_sessions;
pub use own_sessions::{OwnSessionsInventory, OwnSessionsInventoryError, inspect_own_sessions};

#[cfg(any(test, feature = "test-hooks"))]
pub mod login_store_test_support;

mod profile;

mod qa_reports;

mod room_operations;

mod retention;
mod room_projection;
mod saved_messages;

mod space_children;

mod search;

mod sync;

mod timeline;

mod sliding_sync_discovery;

pub use auth::{
    AccountManagementDestination, Homeserver, LOCAL_USER_ALIASES_ACCOUNT_DATA_TYPE, LoginDiscovery,
    LoginDiscoveryError, MatrixLoginDiscovery, MatrixLoginFlow, MatrixLoginFlowKind,
    OidcAuthorization, PasswordLoginError, PendingOidcLogin, discover_login_flows,
    finish_oidc_login, login_with_password, login_with_password_blocking,
    login_with_password_with_new_device, login_with_password_with_store,
    login_with_password_with_store_and_device, logout_blocking, map_login_flows_to_desktop,
    parse_login_discovery, parse_login_discovery_http_response, parse_matrix_login_flows,
    parse_well_known_client, resolve_active_session_account_management_destination,
    resolve_active_session_account_management_url, resolve_homeserver, start_oidc_login,
    start_oidc_login_with_store,
};

pub use login_store::{
    LocalServerDeviceKeyComparison, SavedCryptoStorePreflight, preflight_saved_crypto_store,
};

pub use client_session::{
    MatrixClientSession, MatrixClientStoreConfig, MatrixClientStoreKey, MatrixEventCacheError,
    MatrixEventCacheStatus, MatrixSlidingSyncInviteListSupport, PersistableAuthKind,
    PersistableMatrixSession, ProvisionalEncryptionSyncError, enable_event_cache, logout,
    restore_session, restore_session_blocking, restore_session_with_store,
    restore_session_with_verified_store,
};

pub use e2ee::{
    AccountManagementCapabilities, AccountManagementError, CurrentDeviceTrustObservation,
    CurrentDeviceTrustRecheckError, CurrentDeviceTrustStream, DeviceSignOutError,
    E2eeRecoveryError, E2eeRecoveryStateStream, E2eeTrustError, E2eeTrustFailureKind,
    IdentityResetOutcome, KeyBackupRestoreScope, KeyBackupRestoreSummary, MatrixCrossSigningStatus,
    MatrixCurrentSessionInspection, MatrixCurrentSessionInspectionError,
    MatrixDeviceCleanupOutcome, MatrixDeviceNameOutcome, MatrixDuplicateKeyUploadObserver,
    MatrixIdentityResetAuthType, MatrixIdentityResetHandle, MatrixIncomingVerificationRequest,
    MatrixIncomingVerificationRequestObserver, MatrixOwnUserVerificationHandle,
    MatrixRoomKeyReceiveDiagnostics, MatrixRoomKeyRotationReason, MatrixRoomKeyWithheldCode,
    MatrixSasState, MatrixSasStateStream, MatrixSasVerificationHandle,
    MatrixSecureBackupInspection, MatrixSecureBackupLocalState, MatrixSecureBackupRecoveryState,
    MatrixSecureBackupServerState, MatrixSecureBackupState, MatrixSecureBackupStateObservation,
    MatrixSecureBackupTrustState, MatrixSecureBackupUploadState, MatrixVerificationCancelKind,
    MatrixVerificationRequestHandle, MatrixVerificationRequestState,
    MatrixVerificationRequestStateStream, OwnIdentitySource, RoomKeyExportSummary,
    RoomKeyImportSummary, SecureBackupSetupSummary, SecureBackupStateStream,
    accept_sas_verification, accept_verification_request, account_management_capabilities,
    bootstrap_cross_signing, bootstrap_secure_backup, cancel_own_user_sas_verification,
    cancel_sas_verification, cancel_verification_request, change_password,
    change_secure_backup_passphrase, classify_secure_backup_inspection_failure,
    cleanup_current_device, complete_identity_reset, confirm_sas_verification,
    cross_signing_status, deactivate_account, discover_current_session_verification_methods,
    download_joined_room_keys_from_backup, download_room_key_from_backup, enable_key_backup,
    ensure_device_display_name, has_inbound_group_session,
    incoming_verification_request_protection_counters, late_decryption_report_stream,
    map_backup_state_to_desktop, map_cross_signing_status_to_desktop,
    map_identity_reset_auth_type_to_desktop, map_sdk_sas_emojis_to_desktop,
    mismatch_sas_verification, observe_duplicate_key_upload_errors,
    observe_incoming_verification_requests, other_sessions_sign_out_auth, recover_e2ee,
    recover_e2ee_blocking, reported_duplicate_one_time_key_upload, request_device_verification,
    request_late_decryption, request_own_user_sas_verification, request_room_key_for_event,
    reset_identity, restore_key_backup, room_key_receive_diagnostics, room_key_rotation_reason,
    room_key_withheld_codes, room_key_withheld_stream, set_device_display_name, sign_out_devices,
    start_own_user_sas_verification, start_sas_verification, write_recovery_key_material,
};

pub use matrix_sdk_base::crypto::IncomingVerificationRequestProtectionCounters;

#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub use e2ee::inbound_group_session_index0_summary;

#[cfg(not(target_family = "wasm"))]
pub use e2ee::export_room_keys_to_file;

#[cfg(not(target_family = "wasm"))]
pub use e2ee::import_room_keys_from_file;

#[cfg(not(target_family = "wasm"))]
pub use e2ee::{MigratedRoomKeysSummary, import_migrated_room_keys};

pub use saved_messages::{
    SAVED_MESSAGES_ACCOUNT_DATA_TYPE, get_saved_messages, save_message, set_saved_messages,
    unsave_message,
};

pub use profile::{
    MatrixIgnoredUserListError, MatrixIgnoredUserListFailureKind, MatrixLocalUserAliases,
    MatrixOwnProfile, MatrixProfileError, MatrixProfileFailureKind, MatrixReportError,
    MatrixReportFailureKind, get_ignored_user_list, get_local_user_aliases, get_own_profile,
    ignore_user, remove_avatar, report_content, report_room, report_user, set_avatar,
    set_display_name, set_local_user_aliases, unignore_user, update_local_user_alias,
};

pub use qa_reports::{
    RealAccountQaReport, RoomListSmokeReport, SearchSmokeReport, TimelineSmokeReport,
    real_account_qa_report, real_account_qa_report_with_search, restored_real_account_qa_report,
    room_list_smoke_report, search_smoke_report, timeline_smoke_report,
};

pub use room_operations::{
    MatrixCreateRoomAccessPolicy, MatrixCreateRoomOptions, MatrixCreateRoomParentSpace,
    MatrixCreateRoomVisibility, MatrixJoinTarget, MatrixPinnedEventOutcome,
    MatrixPreviewJoinability, MatrixPreviewMembership, MatrixPublicRoomDirectoryQuery,
    MatrixPublicRoomDirectoryResult, MatrixPublicRoomDirectoryRoom, MatrixRoomAliasAvailability,
    MatrixRoomDirectoryVisibility, MatrixRoomHistoryVisibility, MatrixRoomJoinRule,
    MatrixRoomMarkAllAsReadOutcome, MatrixRoomMemberRole, MatrixRoomModerationAction,
    MatrixRoomOperationError, MatrixRoomOperationFailureKind, MatrixRoomPermissionFacts,
    MatrixRoomPreview, MatrixRoomSettingChange, MatrixRoomSettingsSnapshot,
    MatrixSpaceChildLinkOutcome, MatrixSpaceInviteCancellationOutcome,
    MatrixSpaceMemberRoleFailureKind, MatrixSpaceMemberRoleUpdateResult,
    MatrixSpaceParentLinkOutcome, MatrixUserTrustState, accept_invited_room, cancel_space_invite,
    check_room_alias_availability, create_public_directory_room, create_room, create_space,
    discard_outbound_room_key, fetch_room_notification_mode, find_direct_message, forget_room,
    get_room_directory_visibility, get_room_settings_snapshot, get_room_topic_metadata,
    invite_user_to_room, join_room_by_id, join_room_target, leave_room, load_pinned_event_ids,
    mark_room_and_threads_as_read, mark_room_as_read, mark_room_as_unread, moderate_room_member,
    pin_event, preview_join_target, preview_room_address, query_public_room_directory,
    random_room_address_suffix, remove_room_tag, room_can_send_text_message,
    room_has_active_member_no_sync, room_is_joined, set_room_notification_mode, set_room_tag,
    set_space_child, set_space_child_suggested, set_space_order, start_direct_message, unpin_event,
    update_room_member_power_level, update_room_setting, update_space_member_power_level,
};

pub use space_children::{
    MatrixSpaceChildEntry, MatrixSpaceChildMembership, matrix_space_can_edit_children,
    matrix_space_children_projection,
};

pub use room_projection::{
    MatrixActiveMemberSnapshot, MatrixAllowTarget, MatrixAllowTargetKind,
    MatrixCachedDirectAccountData, MatrixConversationActivity, MatrixConversationActivitySource,
    MatrixDirectTargetsByRoom, MatrixFormattedMentions, MatrixInvitePreview,
    MatrixLatestEventSource, MatrixLatestEventText, MatrixRestrictedCompleteness,
    MatrixRoomAccessFacts, MatrixRoomLatestEventSummary, MatrixRoomListError, MatrixRoomListRoom,
    MatrixRoomListSnapshot, MatrixRoomListSpace, MatrixRoomMemberRoleOption,
    MatrixRoomMemberSummary, MatrixRoomTagInfo, MatrixRoomTagKind, MatrixRoomTags,
    MatrixSpaceMemberEntry, MatrixSpaceMemberRoleOption, MatrixSpaceMembersProjection,
    MatrixUserProfile, PresentLatestEventText, RecentActivity, RoomListFact,
    RoomListProjectionCounters, RoomListProjectionInvalidation, RoomListProjectionResult,
    RoomListProjectionState, RoomListSummaryMemory, SdkUnreadTraceLedger,
    cached_direct_account_data_targets_by_room, direct_account_data_targets_by_room,
    formatted_message_html, matrix_invite_previews_from_rooms, matrix_is_joined_verified_space,
    matrix_room_access_facts, matrix_room_is_dm, matrix_room_join_rule_or_default,
    matrix_space_members_projection, room_attention_summary_from_counts,
    room_attention_summary_from_room, room_list_snapshot, room_list_snapshot_blocking,
    room_list_snapshot_from_sdk_rooms, room_list_snapshot_from_sdk_rooms_with_direct_targets,
    room_list_snapshot_from_sdk_rooms_with_invites, timeline_event_thread_root,
};

pub use retention::{
    MatrixEventCacheDiagnostics, MatrixRetentionDiagnostics, MatrixSearchIndexDiagnostics,
    MatrixSearchIndexingPolicyDiagnostics, retention_diagnostics, room_history_activity,
};

pub use search::{
    MatrixLiteralCandidate, MatrixLiteralSearchPager, MatrixPersistedEventCursor,
    MatrixPersistedEventPage, MatrixPersistedEventPageDiagnostics, MatrixPersistedEventPageOutcome,
    MatrixPersistedEventReadDiagnostics, MatrixPersistedGapPosition, MatrixResolvedMessage,
    MatrixSearchCandidate, MatrixSearchCursor, MatrixSearchError, MatrixSearchIndexKey,
    MatrixSearchIndexStoreConfig, MatrixSearchMembershipDiagnostics, MatrixSearchScope,
    cached_invalid_replacement_ids, cached_redacted_event_ids, index_room_events_now,
    index_room_events_now_for_origin, index_room_events_now_for_origin_committed,
    live_search_batch_delay, live_search_pending_deadlines, merge_room_index,
    merge_room_index_for_origin, persisted_event_read_diagnostics, persisted_room_event_page,
    persisted_room_event_page_validated, resolve_cached_message, resolve_persisted_gap,
    search_message_candidates, search_message_candidates_blocking,
    search_message_candidates_scoped, validate_persisted_room_cursor,
};

pub use sync::{
    EncryptionSyncLifecycleOwner, EncryptionSyncLifecycleStage, EncryptionSyncPermitOwner,
    MatrixSyncError, MatrixSyncLoopControl, close_session_stores, new_encryption_sync_permit_owner,
    probe_sliding_sync_invite_list_support, provisional_encryption_sync_loop,
    record_encryption_sync_lifecycle, sync_loop,
};

#[cfg(any(test, feature = "test-hooks", feature = "smoke"))]
pub use sync::sync_once_blocking;

#[cfg(any(test, feature = "test-hooks", feature = "smoke"))]
pub use sync::sync_once;

pub use timeline::{
    MatrixCommittedRoomTimelineCheckpoint, MatrixLiveTailRefreshCancellation,
    MatrixLiveTailRefreshDiagnostics, MatrixLiveTailRefreshOutcome, MatrixLiveTailRefreshResult,
    MatrixRoomSubscriptionCheckpoint, MatrixTimelineContinuity, MatrixTimelineError,
    MatrixTimelineGapError, MatrixTimelineGapHandle, MatrixTimelineGapInspection,
    MatrixTimelineGapInspectionDiagnostics, MatrixTimelineGapRepairBudget,
    MatrixTimelineGapRepairOutcome, MatrixTimelineGapRepairResult, MatrixTimelineItem,
    MatrixTimelinePaginationHandle, MatrixTimelineSubscription, MatrixTimelineUpdate,
    MatrixTimelineUpdateStream, edit_text_message, redact_message, room_timeline_visible_items,
    room_timeline_visible_items_blocking, send_text_message, subscribe_room_timeline,
    subscribe_room_timeline_blocking,
};

pub use sliding_sync_discovery::{
    DiscoveryResponseFailureKind, DiscoverySource, DiscoveryTransportFailureKind, HttpStatusClass,
    SlidingSyncDiscoveryResult, discover_sliding_sync_support,
};

pub use koushi_state::E2eeRecoveryState;
