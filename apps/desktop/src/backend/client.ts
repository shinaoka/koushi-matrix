import { invoke } from "@tauri-apps/api/core";

import type {
  ComposerDraftAccountOwner,
  DesktopApi,
  ReceiptReaderResourceContent,
  ViewportSyncObservation,
  ViewportSyncReceipt
} from "./desktopApi";
import { COMPOSER_DRAFT_REVISION_ZERO } from "../domain/composerDraftRevision";
import type {
  ActivityMarkReadTarget,
  CommandAdmission,
  MigrationImportAdmission,
  MigrationSources,
  CommandSettlement,
  ActivityTab,
  AccountTabsSnapshot,
  DesktopSnapshot,
  DesktopUpdateState,
  GifProviderKind,
  GifQueryKind,
  McpAssistantsState,
  McpExtensionOutcome,
  McpNeed,
  McpRegisterOutcome,
  McpRegistrationClient,
  ComposerKeyEvent,
  ComposerResolvedAction,
  ComposerResolverOptions,
  ComposerSurface,
  ComposerTarget,
  ComposerDocument,
  ComposerDraftRevision,
  ComposerDraftAcceptanceResponse,
  PreparedUploadSendResponse,
  DelegatedAuthMethod,
  DirectoryQuery,
  ImagePackImageInfo,
  ImagePackImageSource,
  ImagePackScope,
  ImagePackUsage,
  MentionSurface,
  NavigationPreferenceUpdate,
  OidcBrowserLaunchResponse,
  PresenceKind,
  ResolvedCustomEmoji,
  InviteScopeSelection,
  RoomListFilter,
  RoomModerationAction,
  NotificationCategory,
  RoomNotificationMode,
  RoomSettingChange,
  RoomAccessDraftCommand,
  RoomAccessDraftScope,
  RoomAccessPreview,
  RoomAccessPreviewContext,
  CreateRoomAccessPreviewInput,
  CreateRoomAccessPreview,
  RoomTagKind,
  SavedSessionInfo,
  SearchScopeKind,
  SessionStatusRefreshCommandTrigger,
  SettingsPatch,
  StagedUploadCompressionChoice,
  StagedUploadOutputSelection,
  StageUploadBytesRequestItem,
  AttachmentFilter,
  AttachmentSort,
  CreateRoomRequest,
  AdvisoryDirectMessageSettlement,
  DirectMessageSettlement,
  CreateRoomSettlement,
  RoomAddressPreview,
  HistoryExportLabels,
  HistoryExportRangeInput,
  HistoryExportScopeInput,
  HistoryExportStart,
  FilesViewScope,
  NotificationSinkSettings,
  NotificationDeliveryPreview,
  NotificationDeliveryPreviewSample,
  ScheduledSendsScope,
  SubmissionResponse,
  ThreadOpenIntent,
  ThreadsListScope
} from "../domain/types";
import type { DiagnosticLogSnapshot } from "../domain/diagnostics";
import type {
  ComposerPreview,
  ReceiptSourceRef,
  ReaderWindowRequest,
  ReaderAvatarObservation,
  TimelineKey,
  ViewDelivery
} from "../domain/coreEvents";
import type {
  ComposerDraftLeaseSnapshot,
  ComposerDraftScope
} from "../domain/composerDraftLifecycle";
import type { DisplayPlatform } from "../domain/types";

export type DesktopInvoke = typeof invoke;

let selectedAccountTabId: string | null = null;

export function setRendererSelectedAccountTabId(id: string | null): void {
  selectedAccountTabId = id;
}

/** The account tab the renderer currently shows, or `null` before selection. */
export function rendererSelectedAccountTabId(): string | null {
  return selectedAccountTabId;
}

export function isRendererSelectedAccountTabId(id: string): boolean {
  return selectedAccountTabId === id;
}

export class TauriDesktopApi implements DesktopApi {
  private readonly invokeCommand: DesktopInvoke;

  constructor(
    private readonly rawInvokeCommand: DesktopInvoke = invoke,
    private readonly accountTabId?: string
  ) {
    this.invokeCommand = ((command, args) => {
      if (this.accountTabId !== undefined && selectedAccountTabId !== this.accountTabId) {
        return Promise.reject(new Error("account tab is no longer selected"));
      }
      if (this.accountTabId === undefined) {
        return args === undefined
          ? this.rawInvokeCommand(command)
          : this.rawInvokeCommand(command, args);
      }
      if (args !== undefined && (args === null || typeof args !== "object" || Array.isArray(args))) {
        return this.rawInvokeCommand(command, args);
      }
      return this.rawInvokeCommand(command, { ...args, accountTabId: this.accountTabId });
    }) as DesktopInvoke;
  }

  forAccountTab(tabId: string): DesktopApi {
    return new TauriDesktopApi(this.rawInvokeCommand, tabId);
  }
  async getSnapshot(accountTabId?: string): Promise<DesktopSnapshot> {
    return accountTabId === undefined
      ? this.invokeCommand<DesktopSnapshot>("get_snapshot")
      : this.invokeCommand<DesktopSnapshot>("get_snapshot", { accountTabId });
  }

  async listAccountTabs(): Promise<AccountTabsSnapshot> {
    return this.invokeCommand("list_account_tabs");
  }

  async selectAccountTab(tabId: string): Promise<AccountTabsSnapshot> {
    return this.invokeCommand("select_account_tab", { tabId });
  }

  async addAccountTab(): Promise<AccountTabsSnapshot> {
    return this.invokeCommand("add_account_tab");
  }

  async removeSignedOutAccountTab(
    tabId: string
  ): Promise<AccountTabsSnapshot> {
    return this.invokeCommand("remove_signed_out_account_tab", { tabId });
  }

  async cancelAddAccountTab(tabId: string): Promise<AccountTabsSnapshot> {
    return this.invokeCommand("cancel_add_account_tab", { tabId });
  }

  async logoutAccountTab(tabId: string): Promise<CommandSettlement> {
    // Bypasses the selected-tab guard: the Tauri command routes by `accountTabId`.
    return this.rawInvokeCommand<CommandSettlement>("logout", { accountTabId: tabId });
  }

  async getDesktopUpdateState(): Promise<DesktopUpdateState> {
    return this.invokeCommand<DesktopUpdateState>("get_desktop_update_state");
  }

  async checkForDesktopUpdate(): Promise<void> {
    return this.invokeCommand<void>("check_for_desktop_update");
  }

  async downloadDesktopUpdate(expectedGeneration: number): Promise<void> {
    return this.invokeCommand<void>("download_desktop_update", { expectedGeneration });
  }

  async restartToInstallDesktopUpdate(): Promise<void> {
    return this.invokeCommand<void>("restart_to_install_desktop_update");
  }

  async ignoreDesktopUpdate(version: string): Promise<void> {
    return this.invokeCommand<void>("ignore_desktop_update", { version });
  }

  async getMcpAssistantsState(): Promise<McpAssistantsState> {
    return this.invokeCommand<McpAssistantsState>("get_mcp_assistants_state");
  }

  async answerMcpApproval(
    requestId: number,
    allow: boolean
  ): Promise<"applied" | "stale" | "store_failed"> {
    return this.invokeCommand("answer_mcp_approval", { requestId, allow });
  }

  async setMcpPermission(
    clientName: string,
    accountId: string,
    need: McpNeed,
    allowed: boolean
  ): Promise<void> {
    return this.invokeCommand<void>("set_mcp_permission", { clientName, accountId, need, allowed });
  }

  async removeMcpAssistant(clientName: string): Promise<void> {
    return this.invokeCommand<void>("remove_mcp_assistant", { clientName });
  }

  async registerMcpClient(client: McpRegistrationClient): Promise<McpRegisterOutcome> {
    return this.invokeCommand<McpRegisterOutcome>("register_mcp_client", { client });
  }

  async createClaudeDesktopExtension(): Promise<McpExtensionOutcome> {
    return this.invokeCommand<McpExtensionOutcome>("create_claude_desktop_extension");
  }

  async settlementSnapshot(accountTabId?: string): Promise<DesktopSnapshot> {
    return accountTabId === undefined
      ? this.invokeCommand<DesktopSnapshot>("settlement_snapshot")
      : this.invokeCommand<DesktopSnapshot>("settlement_snapshot", {
          accountTabId
        });
  }

  async resyncSnapshot(accountTabId?: string): Promise<DesktopSnapshot> {
    return accountTabId === undefined
      ? this.invokeCommand<DesktopSnapshot>("resync_snapshot")
      : this.invokeCommand<DesktopSnapshot>("resync_snapshot", {
          accountTabId
        });
  }

  async getDiagnosticSnapshot(): Promise<DiagnosticLogSnapshot> {
    return this.invokeCommand<DiagnosticLogSnapshot>("get_diagnostic_snapshot");
  }

  /** Native save dialog owned by the adapter; `null` when it was dismissed. */
  async saveDiagnosticsReport(report: string, dialogTitle: string): Promise<string | null> {
    return this.invokeCommand<string | null>("save_diagnostics_report", {
      report,
      dialogTitle
    });
  }

  async observeViewportSync(
    observation: ViewportSyncObservation
  ): Promise<ViewportSyncReceipt> {
    return this.invokeCommand<ViewportSyncReceipt>("observe_viewport_sync", { observation });
  }

  async discoverLoginMethods(homeserver: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("discover_login_methods", { homeserver });
  }

  async startOidcLogin(
    homeserver: string,
    method: DelegatedAuthMethod,
    deviceDisplayName?: string
  ): Promise<OidcBrowserLaunchResponse> {
    const trimmedDeviceDisplayName = deviceDisplayName?.trim() || undefined;
    const args: Record<string, unknown> = { homeserver, method };
    if (trimmedDeviceDisplayName !== undefined) {
      args.deviceDisplayName = trimmedDeviceDisplayName;
    }
    if (this.accountTabId !== undefined) {
      args.accountTabId = this.accountTabId;
    }
    return this.invokeCommand<OidcBrowserLaunchResponse>("start_oidc_login", args);
  }

  async cancelOidcLogin(): Promise<CommandAdmission> {
    const args = this.accountTabId === undefined
      ? {}
      : { accountTabId: this.accountTabId };
    return this.invokeCommand<CommandAdmission>("cancel_oidc_login", args);
  }

  async completeOidcLogin(
    homeserver: string,
    callbackUrl: string
  ): Promise<CommandSettlement> {
    const args = this.accountTabId === undefined
      ? { homeserver, callbackUrl }
      : { homeserver, callbackUrl, accountTabId: this.accountTabId };
    return this.invokeCommand<CommandSettlement>("complete_oidc_login", args);
  }

  async submitLogin(
    homeserver: string,
    username: string,
    password: string,
    deviceDisplayName: string,
    platform: DisplayPlatform
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("submit_login", {
      homeserver,
      username,
      password,
      // An empty device name must not reach the server: the Rust core then
      // applies the platform-aware default ("Koushi on …") after login.
      deviceDisplayName: deviceDisplayName.trim() || undefined,
      platform
    });
  }

  async submitSoftLogoutReauth(password: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("submit_soft_logout_reauth", { password });
  }

  async listSavedSessions(): Promise<SavedSessionInfo[]> {
    return this.invokeCommand<SavedSessionInfo[]>("list_saved_sessions");
  }

  async switchAccount(session: SavedSessionInfo): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("switch_account", {
      homeserver: session.homeserver,
      userId: session.user_id,
      deviceId: session.device_id
    });
  }

  async retrySlidingSyncCapability(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("retry_sliding_sync_capability");
  }

  async changeHomeserver(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("change_homeserver");
  }

  async logout(): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("logout");
  }

  async submitRecovery(secret: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("submit_recovery", { secret });
  }

  async recoverSecureBackup(secret: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("recover_secure_backup", { secret });
  }

  async startDeviceCleanup(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("start_device_cleanup");
  }

  async submitDeviceCleanupUia(flowId: number, password: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("submit_device_cleanup_uia", { flowId, password });
  }

  async eraseLocalDataAnyway(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("erase_local_data_anyway");
  }

  async restartSync(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("restart_sync");
  }

  async updateSettings(patch: SettingsPatch): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("update_settings", { patch });
  }

  async importLegacySettings(patch: SettingsPatch): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("import_legacy_settings", { patch });
  }

  async updateNavigationPreference(
    update: NavigationPreferenceUpdate
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("update_navigation_preference", { update });
  }

  async rebuildSearchIndex(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("rebuild_search_index");
  }

  async setRoomUrlPreviewOverride(
    roomId: string,
    enabled: boolean
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_room_url_preview_override", { roomId, enabled });
  }

  async selectRoomListFilter(filter: RoomListFilter): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("select_room_list_filter", { filter });
  }

  async markRoomAsRead(roomId: string, eventId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("mark_room_as_read", { roomId, eventId });
  }

  async markRoomAndThreadsAsRead(roomId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("mark_room_and_threads_as_read", { roomId });
  }

  async markRoomAsUnread(roomId: string, unread: boolean): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("mark_room_as_unread", { roomId, unread });
  }

  async forceRotateOutboundSession(roomId: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("force_rotate_outbound_session", { roomId });
  }

  async setRoomNotificationMode(
    roomId: string,
    mode: RoomNotificationMode
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_room_notification_mode", { roomId, mode });
  }

  async refreshCurrentSessionStatus(
    trigger: SessionStatusRefreshCommandTrigger
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("refresh_current_session_status", { trigger });
  }

  async submitAccountManagementUia(flowId: number, password: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("submit_account_management_uia", { flowId, password });
  }

  async loadAccountNotifications(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("load_account_notifications");
  }

  async listSavedMessages(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("list_saved_messages");
  }

  async saveMessage(roomId: string, eventId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("save_message", { roomId, eventId });
  }

  async unsaveMessage(roomId: string, eventId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("unsave_message", { roomId, eventId });
  }

  async listImagePacks(roomId?: string | null): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("list_image_packs", {
      roomId: roomId ?? null
    });
  }

  async loadRoomImagePacks(roomId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("load_room_image_packs", { roomId });
  }

  async createImagePack(
    scope: ImagePackScope,
    displayName: string,
    attribution: string | null,
    usage: ImagePackUsage[]
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("create_image_pack", {
      scope,
      displayName,
      attribution,
      usage
    });
  }

  async deleteImagePack(scope: ImagePackScope): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("delete_image_pack", { scope });
  }

  async addImagePackImage(
    scope: ImagePackScope,
    shortcode: string,
    body: string | null,
    usage: ImagePackUsage[],
    source: ImagePackImageSource
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("add_image_pack_image", {
      scope,
      shortcode,
      body,
      usage,
      source
    });
  }

  async removeImagePackImage(
    scope: ImagePackScope,
    shortcode: string
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("remove_image_pack_image", {
      scope,
      shortcode
    });
  }

  async setImagePackShortcode(
    scope: ImagePackScope,
    oldShortcode: string,
    newShortcode: string
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_image_pack_shortcode", {
      scope,
      oldShortcode,
      newShortcode
    });
  }

  async importImagePack(
    scope: ImagePackScope,
    json: string,
    replace: boolean
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("import_image_pack", {
      scope,
      json,
      replace
    });
  }

  async exportImagePack(scope: ImagePackScope): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("export_image_pack", { scope });
  }

  async downloadImagePackThumbnail(mxcUri: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("download_image_pack_thumbnail", {
      mxcUri
    });
  }

  async loadContactSecurity(userId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("load_contact_security", { userId });
  }

  async closeContactSecurity(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("close_contact_security");
  }

  async requestContactVerification(userId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("request_contact_verification", { userId });
  }

  async setNotificationCategory(
    category: NotificationCategory,
    enabled: boolean
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_notification_category", { category, enabled });
  }

  async setAccountPushEnabled(enabled: boolean): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_account_push_enabled", { enabled });
  }

  async requestNotificationEmailToken(address: string, lang: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("request_notification_email_token", { address, lang });
  }

  async resendNotificationEmailToken(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("resend_notification_email_token");
  }

  async confirmNotificationEmail(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("confirm_notification_email");
  }

  async submitNotificationEmailUia(flowId: number, password: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("submit_notification_email_uia", { flowId, password });
  }

  async cancelNotificationEmail(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("cancel_notification_email");
  }

  async enableEmailNotifications(address: string, lang: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("enable_email_notifications", { address, lang });
  }

  async disableEmailNotifications(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("disable_email_notifications");
  }

  /**
   * #1427 keyword push rules. `pattern` is the raw field text: Rust trims and
   * validates it and mints the rule id, so the renderer never invents one. As
   * with the neighbouring account-notification commands, the wrapper adds the
   * optional `accountTabId` when this client is bound to a tab, and the request
   * id stays Rust's business.
   */
  async addNotificationKeyword(pattern: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("add_notification_keyword", { pattern });
  }

  async removeNotificationKeyword(ruleId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("remove_notification_keyword", { ruleId });
  }

  /**
   * Device-local notification delivery (#1427). `secret` is a write-only value: the command
   * stores it in the OS credential store and the answer carries only an admission. It is
   * never put in a URL, a log, or a snapshot, and it is never read back to the renderer.
   */
  async setNotificationDeliverySecret(
    sinkId: string,
    secret: string
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_notification_delivery_secret", {
      sinkId,
      secret
    });
  }

  /**
   * #1468: one Save of a destination. `secret` is write-only, exactly like
   * `setNotificationDeliverySecret`; the admission is the only answer.
   */
  async saveNotificationSink(
    sink: NotificationSinkSettings,
    secret: string | null,
    acceptContentConsent: boolean
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("save_notification_sink", {
      sink,
      secret,
      acceptContentConsent
    });
  }

  async clearNotificationDeliverySecret(sinkId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("clear_notification_delivery_secret", { sinkId });
  }

  async testNotificationDelivery(sinkId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("test_notification_delivery", { sinkId });
  }

  async previewNotificationDelivery(
    sink: NotificationSinkSettings,
    sample: NotificationDeliveryPreviewSample
  ): Promise<NotificationDeliveryPreview> {
    return this.invokeCommand<NotificationDeliveryPreview>("preview_notification_delivery", {
      sink,
      partnerUserId: sample.partnerUserId,
      partnerAlias: sample.partnerAlias,
      messageText: sample.messageText
    });
  }

  /**
   * #2202: store the user's GIF provider API key in Rust's credential store.
   * Write-only: the value never appears in snapshots, events, or logs.
   */
  async setGifProviderApiKey(
    provider: GifProviderKind,
    apiKey: string
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_gif_provider_api_key", {
      provider,
      apiKey
    });
  }

  async clearGifProviderApiKey(provider: GifProviderKind): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("clear_gif_provider_api_key", {
      provider
    });
  }

  async queryGifPicker(
    kind: GifQueryKind,
    query: string,
    offset: number,
    limit: number
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("query_gif_picker", {
      kind,
      query,
      offset,
      limit
    });
  }

  async fetchRemoteGifMedia(url: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("fetch_remote_gif_media", {
      url
    });
  }

  async resetGifPickerSearch(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("reset_gif_picker_search");
  }

  async loadAccountManagementCapabilities(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("load_account_management_capabilities");
  }

  async changePassword(newPassword: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("change_password", { newPassword });
  }

  async deactivateAccount(eraseData: boolean, password: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("deactivate_account", { eraseData, password });
  }

  async signOutOtherSessions(deviceIds: string[], password?: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("sign_out_other_sessions", {
      deviceIds,
      password: password ?? null
    });
  }

  async currentSessionAccessToken(expectedSession: { homeserver: string; user_id: string; device_id: string }): Promise<import("./desktopApi").SessionAccessTokenReply> {
    return this.invokeCommand("current_session_access_token", { expectedSession });
  }

  async probeLocalEncryptionHealth(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("probe_local_encryption_health");
  }

  async resetLocalData(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("reset_local_data");
  }

  async bootstrapCrossSigning(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("bootstrap_cross_signing");
  }

  async enableKeyBackup(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("enable_key_backup");
  }

  async exportRoomKeys(destinationPath: string, passphrase: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("export_room_keys", { destinationPath, passphrase });
  }

  async importRoomKeys(sourcePath: string, passphrase: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("import_room_keys", { sourcePath, passphrase });
  }

  /** Native save dialog owned by the adapter; `null` when dismissed. */
  async chooseRoomKeyExportDestination(dialogTitle: string): Promise<string | null> {
    return this.invokeCommand<string | null>("choose_room_key_export_destination", { dialogTitle });
  }

  /** Native open dialog owned by the adapter; `null` when dismissed. */
  async migrationDetectSources(): Promise<MigrationSources> {
    return this.invokeCommand<MigrationSources>("migration_detect_sources");
  }
  async migrationImportElementDesktop(): Promise<MigrationImportAdmission> {
    return this.invokeCommand<MigrationImportAdmission>("migration_import_element_desktop");
  }
  async chooseRoomKeyImportSource(dialogTitle: string): Promise<string | null> {
    return this.invokeCommand<string | null>("choose_room_key_import_source", { dialogTitle });
  }

  async historyExportTimeZone(): Promise<string> {
    return this.invokeCommand<string>("history_export_time_zone");
  }

  async exportHistory(
    scope: HistoryExportScopeInput,
    range: HistoryExportRangeInput,
    labels: HistoryExportLabels,
    dialogTitle: string,
    folderNameStem: string
  ): Promise<HistoryExportStart> {
    return this.invokeCommand<HistoryExportStart>("export_history", {
      scope,
      range,
      labels,
      dialogTitle,
      folderNameStem
    });
  }

  async stopHistoryExport(targetRequestId: number): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("stop_history_export", { targetRequestId });
  }

  async retryHistoryExport(targetRequestId: number): Promise<HistoryExportStart> {
    return this.invokeCommand<HistoryExportStart>("retry_history_export", { targetRequestId });
  }

  async bootstrapSecureBackup(
    passphrase: string | null,
    intent: import("../domain/types").SecureBackupSetupIntent
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("bootstrap_secure_backup", {
      passphrase,
      intent
    });
  }

  async saveSecureBackupRecoveryKey(
    revealRequestId: number,
    recoveryKeyDestinationPath: string
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("save_secure_backup_recovery_key", {
      revealRequestId,
      recoveryKeyDestinationPath
    });
  }

  async confirmSecureBackupRecoveryKeySaved(revealRequestId: number): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("confirm_secure_backup_recovery_key_saved", {
      revealRequestId
    });
  }

  async retrySecureBackupInspection(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("retry_secure_backup_inspection");
  }

  async changeSecureBackupPassphrase(
    oldSecret: string,
    newPassphrase: string
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("change_secure_backup_passphrase", {
      oldSecret,
      newPassphrase
    });
  }

  async acceptVerification(flowId: number): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("accept_verification", { flowId });
  }

  async startOwnUserSas(): Promise<CommandAdmission> { return this.invokeCommand("start_own_user_sas"); }
  async retryCurrentDeviceTrustDiscovery(): Promise<CommandAdmission> { return this.invokeCommand("retry_current_device_trust_discovery"); }
  async mismatchSasVerification(flowId: number): Promise<CommandAdmission> { return this.invokeCommand("mismatch_sas_verification", { flowId }); }
  async startSessionBootstrap(passphrase: string | null): Promise<CommandAdmission> { return this.invokeCommand("start_session_bootstrap", { passphrase }); }
  async confirmSessionBootstrapSaved(flowId: number): Promise<CommandAdmission> { return this.invokeCommand("confirm_session_bootstrap_saved", { flowId }); }

  async confirmSasVerification(flowId: number): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("confirm_sas_verification", { flowId });
  }

  async cancelVerification(flowId: number): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("cancel_verification", { flowId });
  }

  async resetIdentity(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("reset_identity");
  }

  async cancelIdentityReset(flowId: number): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("cancel_identity_reset", { flowId });
  }

  async submitIdentityResetPassword(
    flowId: number,
    password: string
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("submit_identity_reset_password", { flowId, password });
  }

  async submitIdentityResetOAuth(flowId: number): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("submit_identity_reset_oauth", { flowId });
  }

  async resolveComposerKeyAction(
    surface: ComposerSurface,
    keyEvent: ComposerKeyEvent,
    options: ComposerResolverOptions
  ): Promise<ComposerResolvedAction> {
    return this.invokeCommand<ComposerResolvedAction>("resolve_composer_key_action", {
      surface,
      keyEvent,
      autocompleteOpen: options.autocomplete_open,
      sendEnabled: options.send_enabled
    });
  }

  async renderComposerPreview(
    document: ComposerDocument,
    roomId?: string | null
  ): Promise<ComposerPreview> {
    return this.invokeCommand<ComposerPreview>("render_composer_preview", {
      document,
      roomId: roomId ?? null
    });
  }

  async resolveComposerShortcodes(
    text: string,
    roomId?: string | null
  ): Promise<ResolvedCustomEmoji[]> {
    return this.invokeCommand<ResolvedCustomEmoji[]>("resolve_composer_shortcodes", {
      text,
      roomId: roomId ?? null
    });
  }

  async sendSticker(
    roomId: string,
    body: string,
    url: string,
    info?: ImagePackImageInfo | null,
    threadRootEventId?: string | null
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("send_sticker", {
      roomId,
      threadRootEventId: threadRootEventId ?? null,
      body,
      url,
      info: info ?? null
    });
  }

  async selectSpace(spaceId: string | null, input?: import("./desktopApi").NavigationInput): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("select_space", { spaceId, ...(input ? { input } : {}) });
  }

  async reorderSpaces(spaceIds: string[]): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("reorder_spaces", { spaceIds });
  }

  async selectRoom(
    roomId: string,
    input?: import("./desktopApi").NavigationInput,
    activationId?: number
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("select_room", {
      roomId,
      ...(input ? { input } : {}),
      ...(activationId !== undefined ? { activationId } : {})
    });
  }

  async beginComposerDraftRendererGeneration(): Promise<string> {
    return this.invokeCommand<string>("begin_composer_draft_renderer_generation");
  }

  async acquireComposerDraftLease(
    scope: ComposerDraftScope,
    rendererGeneration: string
  ): Promise<ComposerDraftLeaseSnapshot> {
    return this.invokeCommand<ComposerDraftLeaseSnapshot>("acquire_composer_draft_lease", {
      accountHomeserver: scope.account.homeserver,
      accountUserId: scope.account.user_id,
      accountDeviceId: scope.account.device_id,
      target: scope.target,
      rendererGeneration
    });
  }

  async releaseComposerDraftLease(
    leaseId: string,
    rendererGeneration: string
  ): Promise<void> {
    return this.invokeCommand<void>("release_composer_draft_lease", {
      leaseId,
      rendererGeneration
    });
  }

  async sendText(
    account: ComposerDraftAccountOwner,
    leaseId: string,
    rendererGeneration: string,
    submissionId: string,
    roomId: string,
    document: ComposerDocument,
    draftRevision: ComposerDraftRevision = COMPOSER_DRAFT_REVISION_ZERO
  ): Promise<SubmissionResponse> {
    return this.invokeCommand<SubmissionResponse>("send_text", {
      accountHomeserver: account.homeserver,
      accountUserId: account.userId,
      accountDeviceId: account.deviceId,
      leaseId,
      rendererGeneration,
      submissionId,
      roomId,
      document,
      draftRevision
    });
  }

  async scheduleSend(
    account: ComposerDraftAccountOwner,
    leaseId: string,
    rendererGeneration: string,
    target: ComposerTarget,
    document: ComposerDocument,
    sendAtMs: number,
    draftRevision: ComposerDraftRevision
  ): Promise<ComposerDraftAcceptanceResponse> {
    return this.invokeCommand<ComposerDraftAcceptanceResponse>("schedule_send", {
      accountHomeserver: account.homeserver,
      accountUserId: account.userId,
      accountDeviceId: account.deviceId,
      leaseId,
      rendererGeneration,
      target,
      document,
      sendAtMs,
      draftRevision
    });
  }

  async stageUploadBytes(
    target: ComposerTarget,
    items: StageUploadBytesRequestItem[],
    composerDocument?: ComposerDocument
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("stage_upload_bytes", {
      target,
      items,
      composerDocument
    });
  }

  async selectStagedUploadOutput(
    target: ComposerTarget,
    stagedId: string,
    selection: StagedUploadOutputSelection
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("select_staged_upload_output", {
      target,
      stagedId,
      selection
    });
  }

  async preparedUploadPreview(
    target: ComposerTarget,
    stagedId: string,
    variantId: string
  ): Promise<number[]> {
    return this.invokeCommand<number[]>("prepared_upload_preview", { target, stagedId, variantId });
  }

  async retryStagedUploadPreparation(
    target: ComposerTarget,
    stagedId: string
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("retry_staged_upload_preparation", { target, stagedId });
  }

  async useOriginalStagedUpload(
    target: ComposerTarget,
    stagedId: string
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("use_original_staged_upload", { target, stagedId });
  }

  async sendPreparedUploads(
    account: ComposerDraftAccountOwner,
    leaseId: string,
    rendererGeneration: string,
    target: ComposerTarget,
    draftRevision: ComposerDraftRevision,
    draftDocument?: ComposerDocument
  ): Promise<PreparedUploadSendResponse> {
    return this.invokeCommand<PreparedUploadSendResponse>("send_prepared_uploads", {
      accountHomeserver: account.homeserver,
      accountUserId: account.userId,
      accountDeviceId: account.deviceId,
      leaseId,
      rendererGeneration,
      target,
      draftRevision,
      draftDocument
    });
  }

  async updateStagedUploadCaption(
    target: ComposerTarget,
    stagedId: string,
    document: ComposerDocument | null
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("update_staged_upload_caption", { target, stagedId, document });
  }

  async updateStagedUploadCompression(
    target: ComposerTarget,
    stagedId: string,
    compressionChoice: StagedUploadCompressionChoice
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("update_staged_upload_compression", {
      target,
      stagedId,
      compressionChoice
    });
  }

  async clearUploadStaging(target: ComposerTarget): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("clear_upload_staging", { target });
  }

  async cancelScheduledSend(scheduledId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("cancel_scheduled_send", { scheduledId });
  }

  async rescheduleScheduledSend(
    scheduledId: string,
    document: ComposerDocument,
    sendAtMs: number
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("reschedule_scheduled_send", { scheduledId, document, sendAtMs });
  }

  async retrySend(roomId: string, transactionId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("retry_send", { roomId, transactionId });
  }

  async cancelSend(roomId: string, transactionId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("cancel_send", { roomId, transactionId });
  }

  async sendReaction(
    roomId: string,
    eventId: string,
    reactionKey: string
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("send_reaction", { roomId, eventId, reactionKey });
  }

  async redactReaction(
    roomId: string,
    eventId: string,
    reactionKey: string,
    reactionEventId: string
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("redact_reaction", {
      roomId,
      eventId,
      reactionKey,
      reactionEventId
    });
  }

  async startPoll(
    roomId: string,
    question: string,
    options: string[],
    kind: import("../domain/coreEvents").PollKind,
    maxSelections = 1
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("start_poll", {
      roomId,
      question,
      options,
      kind,
      maxSelections
    });
  }

  async castPollVote(
    roomId: string,
    pollEventId: string,
    optionId: string
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("cast_poll_vote", {
      roomId,
      pollEventId,
      optionId
    });
  }

  async endPoll(roomId: string, pollEventId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("end_poll", {
      roomId,
      pollEventId
    });
  }

  async sendReadReceipt(
    roomId: string,
    eventId: string,
    threadRootEventId?: string | null
  ): Promise<void> {
    return this.invokeCommand<void>("send_read_receipt", { roomId, eventId, threadRootEventId });
  }

  async setFullyRead(roomId: string, eventId: string): Promise<void> {
    return this.invokeCommand<void>("set_fully_read", { roomId, eventId });
  }

  async setTyping(roomId: string, isTyping: boolean): Promise<void> {
    return this.invokeCommand<void>("set_typing", { roomId, isTyping });
  }

  async setPresence(presence: PresenceKind): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_presence", { presence });
  }

  async setDisplayName(displayName: string | null): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_display_name", { displayName });
  }

  async setLocalUserAlias(userId: string, alias: string | null): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_local_user_alias", { userId, alias });
  }

  async ignoreUser(userId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("ignore_user", { userId });
  }

  async unignoreUser(userId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("unignore_user", { userId });
  }

  async reportUser(userId: string, reason: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("report_user", { userId, reason });
  }

  async reportContent(
    roomId: string,
    eventId: string,
    reason: string
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("report_content", { roomId, eventId, reason });
  }

  async reportRoom(roomId: string, reason: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("report_room", { roomId, reason });
  }

  async setAvatar(mimeType: string, bytes: number[]): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_avatar", { mimeType, bytes });
  }

  async editMessage(
    roomId: string,
    eventId: string,
    document: ComposerDocument
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("edit_message", { roomId, eventId, document });
  }

  async redactMessage(roomId: string, eventId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("redact_message", { roomId, eventId });
  }

  async loadMessageSource(roomId: string, eventId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("load_message_source", { roomId, eventId });
  }

  async requestRoomKey(
    roomId: string,
    eventId: string,
    origin?: "user" | "automatic",
    timelineKey?: TimelineKey
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("request_room_key", { roomId, eventId, origin, timelineKey });
  }

  async requestHistoryKeys(roomId: string, forceAll = false): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("request_history_keys", { roomId, forceAll });
  }

  async requestLateDecryption(
    roomId: string,
    timelineKey?: TimelineKey
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("request_late_decryption", { roomId, timelineKey });
  }

  async forwardMessage(
    roomId: string,
    sourceEventId: string,
    destinationRoomId: string
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("forward_message", {
      roomId,
      sourceEventId,
      destinationRoomId
    });
  }

  async loadLinkPreviews(roomId: string, eventId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("load_link_previews", { roomId, eventId });
  }

  async hideLinkPreview(roomId: string, eventId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("hide_link_preview", { roomId, eventId });
  }

  async leaveRoom(roomId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("leave_room", { roomId });
  }

  async leaveSpace(spaceId: string, childRoomIds: string[]): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("leave_space", { spaceId, childRoomIds });
  }

  async forgetRoom(roomId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("forget_room", { roomId });
  }

  async setRoomTag(
    roomId: string,
    tag: RoomTagKind,
    order: number | null = null
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("set_room_tag", { roomId, tag, order });
  }

  async removeRoomTag(roomId: string, tag: RoomTagKind): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("remove_room_tag", { roomId, tag });
  }

  async pinEvent(roomId: string, eventId: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("pin_event", { roomId, eventId });
  }

  async unpinEvent(roomId: string, eventId: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("unpin_event", { roomId, eventId });
  }

  async loadRoomSettings(roomId: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("load_room_settings", { roomId });
  }

  async loadSpaceMembers(spaceId: string, generation: number): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("load_space_members", { spaceId, generation });
  }

  async loadSpaceChildren(spaceId: string, generation: number): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("load_space_children", { spaceId, generation });
  }

  async queryMentionCandidates(
    roomId: string,
    surface: MentionSurface,
    query: string
  ): Promise<void> {
    return this.invokeCommand<void>("query_mention_candidates", { roomId, surface, query });
  }

  async repairRoomTimeline(roomId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("repair_room_timeline", { roomId });
  }

  async updateRoomSetting(
    roomId: string,
    change: RoomSettingChange
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("update_room_setting", { roomId, change });
  }

  async moderateRoomMember(
    roomId: string,
    targetUserId: string,
    action: RoomModerationAction,
    reason: string | null = null
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("moderate_room_member", {
      roomId,
      targetUserId,
      action,
      reason
    });
  }

  async updateRoomMemberRole(
    roomId: string,
    targetUserId: string,
    powerLevel: number
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("update_room_member_role", {
      roomId,
      targetUserId,
      powerLevel
    });
  }

  async updateSpaceMemberRole(
    spaceId: string,
    userId: string,
    generation: number,
    expectedPowerLevelsRevision: string | null,
    expectedPowerLevel: number,
    powerLevel: number,
    confirmed: boolean
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("update_space_member_role", {
      spaceId,
      userId,
      generation,
      expectedPowerLevelsRevision,
      expectedPowerLevel,
      powerLevel,
      confirmed
    });
  }

  async openActivity(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("open_activity");
  }

  async closeActivity(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("close_activity");
  }

  async setActivityTab(tab: ActivityTab): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_activity_tab", { tab });
  }

  async paginateActivity(
    tab: ActivityTab,
    cursor: string | null = null
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("paginate_activity", { tab, cursor });
  }

  async retryActivityResolution(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("retry_activity_resolution");
  }

  async markActivityRead(target: ActivityMarkReadTarget): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("mark_activity_read", { target });
  }

  async setComposerDraft(
    account: ComposerDraftAccountOwner,
    leaseId: string,
    rendererGeneration: string,
    roomId: string,
    document: ComposerDocument,
    revision: ComposerDraftRevision
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_composer_draft", {
      accountHomeserver: account.homeserver,
      accountUserId: account.userId,
      accountDeviceId: account.deviceId,
      leaseId,
      rendererGeneration,
      roomId,
      document,
      draftRevision: revision
    });
  }

  async dismissAssistantDraftMarker(
    account: ComposerDraftAccountOwner,
    target: ComposerTarget
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("dismiss_assistant_draft_marker", {
      accountHomeserver: account.homeserver,
      accountUserId: account.userId,
      accountDeviceId: account.deviceId,
      target
    });
  }

  async openThread(
    roomId: string,
    rootEventId: string,
    intent: ThreadOpenIntent
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("open_thread", { roomId, rootEventId, intent });
  }

  async closeThread(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("close_thread");
  }

  async openThreadsList(scope: ThreadsListScope): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("open_threads_list", { scope });
  }

  async closeThreadsList(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("close_threads_list");
  }

  async openScheduledSendsList(scope: ScheduledSendsScope): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("open_scheduled_sends_list", { scope });
  }

  async closeScheduledSendsList(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("close_scheduled_sends_list");
  }

  async openFilesView(
    scope: FilesViewScope,
    filter: AttachmentFilter,
    sort: AttachmentSort
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("open_files_view", { scope, filter, sort });
  }

  async closeFilesView(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("close_files_view");
  }

  async subscribeReceiptReader(
    source: ReceiptSourceRef,
    start: number,
    limit: number
  ): Promise<string> {
    return this.invokeCommand<string>("subscribe_receipt_reader", { source, start, limit });
  }

  async receiveReceiptReader(scope: string): Promise<ViewDelivery | null> {
    return this.invokeCommand<ViewDelivery | null>("receive_receipt_reader", { scope });
  }

  async updateReceiptReaderWindow(
    scope: string,
    request: ReaderWindowRequest
  ): Promise<void> {
    return this.invokeCommand<void>("update_receipt_reader_window", { scope, request });
  }

  async observeReceiptReaderAvatars(
    scope: string,
    request: ReaderAvatarObservation
  ): Promise<void> {
    return this.invokeCommand<void>("observe_receipt_reader_avatars", { scope, request });
  }

  async ackReceiptReader(scope: string, revision: string): Promise<void> {
    return this.invokeCommand<void>("ack_receipt_reader", { scope, revision });
  }

  async readReceiptReaderResource(
    scope: string,
    revision: string,
    sourceRef: string
  ): Promise<ReceiptReaderResourceContent | null> {
    return this.invokeCommand<ReceiptReaderResourceContent | null>(
      "read_receipt_reader_resource",
      { scope, revision, sourceRef }
    );
  }

  async closeReceiptReader(scope: string): Promise<void> {
    return this.invokeCommand<void>("close_receipt_reader", { scope });
  }

  async paginateThreadsList(scope: ThreadsListScope): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("paginate_threads_list", { scope });
  }

  async setThreadComposerDraft(
    account: ComposerDraftAccountOwner,
    leaseId: string,
    rendererGeneration: string,
    roomId: string,
    rootEventId: string,
    document: ComposerDocument,
    revision: ComposerDraftRevision
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_thread_composer_draft", {
      accountHomeserver: account.homeserver,
      accountUserId: account.userId,
      accountDeviceId: account.deviceId,
      leaseId,
      rendererGeneration,
      roomId,
      rootEventId,
      document,
      draftRevision: revision
    });
  }

  async sendThreadReply(
    account: ComposerDraftAccountOwner,
    leaseId: string,
    rendererGeneration: string,
    submissionId: string,
    roomId: string,
    rootEventId: string,
    document: ComposerDocument,
    draftRevision: ComposerDraftRevision = COMPOSER_DRAFT_REVISION_ZERO,
    inReplyToEventId: string | null = null
  ): Promise<SubmissionResponse> {
    return this.invokeCommand<SubmissionResponse>("send_thread_reply", {
      accountHomeserver: account.homeserver,
      accountUserId: account.userId,
      accountDeviceId: account.deviceId,
      leaseId,
      rendererGeneration,
      submissionId,
      roomId,
      rootEventId,
      inReplyToEventId,
      document,
      draftRevision
    });
  }

  async selectSearchResult(roomId: string, eventId: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("select_search_result", { roomId, eventId });
  }

  async openActivityEvent(roomId: string, eventId: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("open_activity_event", { roomId, eventId });
  }

  async openPinnedEvent(roomId: string, eventId: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("open_pinned_event", { roomId, eventId });
  }

  async openNotificationEvent(
    roomId: string,
    eventId: string,
    activationId?: number
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("open_notification_event", {
      roomId,
      eventId,
      ...(activationId !== undefined ? { activationId } : {})
    });
  }

  async openReplyQuoteEvent(roomId: string, eventId: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("open_reply_quote_event", { roomId, eventId });
  }

  async dismissEventNavigationFailure(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("dismiss_event_navigation_failure", {});
  }

  async dismissUnverifiedOwnSessionsAlert(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("dismiss_unverified_own_sessions_alert", {});
  }

  async openTimelineAtTimestamp(
    roomId: string,
    timestampMs: number
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("open_timeline_at_timestamp", { roomId, timestampMs });
  }

  async closeFocusedContext(): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("close_focused_context");
  }

  async closeSearch(): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("close_search");
  }

  async submitSearch(query: string, scope: SearchScopeKind): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("submit_search", { query, scope });
  }

  async queryDirectory(query: DirectoryQuery): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("query_directory", {
      term: query.term,
      serverName: query.server_name,
      limit: query.limit,
      since: query.since
    });
  }

  async joinDirectoryRoom(
    roomIdOrAlias: string,
    viaServers: string[] = []
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("join_directory_room", {
      roomIdOrAlias,
      viaServers
    });
  }

  async previewJoinTarget(
    roomIdOrAlias: string,
    viaServers: string[] = []
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("preview_join_target", {
      roomIdOrAlias,
      viaServers
    });
  }

  async dismissDirectoryPreview(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("dismiss_directory_preview", {});
  }

  async joinRoom(roomId: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("join_room", { roomId });
  }

  async previewRoomAddress(createSessionId: number, aliasLocalpart: string | null): Promise<RoomAddressPreview> {
    return this.invokeCommand<RoomAddressPreview>("preview_room_address", { createSessionId, aliasLocalpart });
  }

  async setRoomAccessDraft(command: RoomAccessDraftCommand): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_room_access_draft", { command });
  }

  async previewRoomAccess(
    scope: RoomAccessDraftScope,
    context: RoomAccessPreviewContext
  ): Promise<RoomAccessPreview> {
    return this.invokeCommand<RoomAccessPreview>("preview_room_access", { scope, context });
  }

  async previewCreateRoomAccess(
    scope: RoomAccessDraftScope,
    input: CreateRoomAccessPreviewInput
  ): Promise<CreateRoomAccessPreview> {
    return this.invokeCommand<CreateRoomAccessPreview>("preview_create_room_access", { scope, input });
  }

  async createRoom(request: CreateRoomRequest): Promise<CreateRoomSettlement> {
    return this.invokeCommand<CreateRoomSettlement>("create_room", { options: request });
  }

  async createSpace(name: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("create_space", { name });
  }

  async checkRoomAddressAvailability(aliasLocalpart: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("check_room_address_availability", { aliasLocalpart });
  }

  async clearRoomAddressAvailability(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("clear_room_address_availability");
  }

  async setSpaceChild(spaceId: string, childRoomId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_space_child", { spaceId, childRoomId });
  }

  async setSpaceChildSuggested(
    spaceId: string,
    childRoomId: string,
    suggested: boolean
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_space_child_suggested", {
      spaceId,
      childRoomId,
      suggested
    });
  }

  async joinSuggestedSpaceRooms(spaceId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("join_suggested_space_rooms", { spaceId });
  }

  async dismissSuggestedSpaceRooms(spaceId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("dismiss_suggested_space_rooms", { spaceId });
  }

  async acceptInvite(roomId: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("accept_invite", { roomId });
  }

  async declineInvite(roomId: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("decline_invite", { roomId });
  }

  async startDirectMessage(
    userId: string,
    createIfMissing: boolean
  ): Promise<DirectMessageSettlement> {
    return this.invokeCommand<DirectMessageSettlement>("start_direct_message", {
      userId,
      createIfMissing
    });
  }

  async startAdvisoryDirectMessage(
    userId: string,
    document: ComposerDocument,
    createIfMissing: boolean,
    occupiedEditorRoomId: string | null
  ): Promise<AdvisoryDirectMessageSettlement> {
    return this.invokeCommand<AdvisoryDirectMessageSettlement>("start_advisory_direct_message", {
      userId,
      document,
      createIfMissing,
      occupiedEditorRoomId
    });
  }

  async inviteUser(roomId: string, userId: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("invite_user", { roomId, userId });
  }

  async inviteUserToSpace(
    spaceId: string,
    userId: string,
    generation: number
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("invite_user_to_space", {
      spaceId,
      userId,
      generation
    });
  }

  async cancelSpaceInvite(
    spaceId: string,
    userId: string,
    generation: number
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("cancel_space_invite", {
      spaceId,
      userId,
      generation
    });
  }

  async openInviteWorkflow(roomId: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("open_invite_workflow", { roomId });
  }

  async closeInviteWorkflow(): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("close_invite_workflow");
  }

  async searchInviteTargets(roomId: string, query: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("search_invite_targets", { roomId, query });
  }

  async setInviteScope(roomId: string, scope: InviteScopeSelection): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("set_invite_scope", { roomId, scope });
  }

  async selectInviteTarget(roomId: string, userId: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("select_invite_target", { roomId, userId });
  }

  async removeInviteTarget(userId: string): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("remove_invite_target", { userId });
  }

  async inviteTargets(
    roomId: string,
    userIds: string[],
    scope: InviteScopeSelection
  ): Promise<CommandSettlement> {
    return this.invokeCommand<CommandSettlement>("invite_targets", { roomId, userIds, scope });
  }

  async setComposerReplyTarget(roomId: string, eventId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_composer_reply_target", { roomId, eventId });
  }

  async requestReplyQuoteThumbnail(
    roomId: string,
    quotedEventId: string
  ): Promise<void> {
    return this.invokeCommand<void>("request_reply_quote_thumbnail", {
      roomId,
      quotedEventId
    });
  }

  async cancelComposerReply(): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("cancel_composer_reply");
  }

  async setThreadComposerReplyTarget(
    roomId: string,
    rootEventId: string,
    eventId: string
  ): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("set_thread_composer_reply_target", {
      roomId,
      rootEventId,
      eventId
    });
  }

  async cancelThreadComposerReply(roomId: string, rootEventId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("cancel_thread_composer_reply", {
      roomId,
      rootEventId
    });
  }

  async sendReply(
    account: ComposerDraftAccountOwner,
    leaseId: string,
    rendererGeneration: string,
    submissionId: string,
    roomId: string,
    inReplyToEventId: string,
    document: ComposerDocument,
    draftRevision: ComposerDraftRevision = COMPOSER_DRAFT_REVISION_ZERO
  ): Promise<SubmissionResponse> {
    return this.invokeCommand<SubmissionResponse>("send_reply", {
      accountHomeserver: account.homeserver,
      accountUserId: account.userId,
      accountDeviceId: account.deviceId,
      leaseId,
      rendererGeneration,
      submissionId,
      roomId,
      inReplyToEventId,
      document,
      draftRevision
    });
  }

  async startRoomCrawl(roomId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("start_room_crawl", { roomId });
  }

  async stopRoomCrawl(roomId: string): Promise<CommandAdmission> {
    return this.invokeCommand<CommandAdmission>("stop_room_crawl", { roomId });
  }
}
