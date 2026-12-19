export type NavigationInput = "pointer" | "keyboard" | "programmatic" | "notification";
export interface SessionAccessTokenReply { access_token: string; homeserver: string; user_id: string; device_id: string }
import type {
  ComposerPreview,
  PollKind,
  ReceiptSourceRef,
  ReaderWindowRequest,
  ReaderAvatarObservation,
  TimelineKey,
  ViewDelivery
} from "../domain/coreEvents";
import type {
  NotificationCategory,
  ActivityMarkReadTarget,
  ActivityTab,
  AttachmentFilter,
  AttachmentSort,
  CommandAdmission,
  MigrationImportAdmission,
  MigrationSources,
  CommandSettlement,
  AdvisoryDirectMessageSettlement,
  DirectMessageSettlement,
  CreateRoomSettlement,
  ComposerDocument,
  ComposerDraftAcceptanceResponse,
  PreparedUploadSendResponse,
  ComposerDraftRevision,
  ComposerKeyEvent,
  ComposerResolvedAction,
  ComposerResolverOptions,
  ComposerSurface,
  ComposerTarget,
  CreateRoomRequest,
  RoomAddressPreview,
  HistoryExportLabels,
  HistoryExportRangeInput,
  HistoryExportScopeInput,
  HistoryExportStart,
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
  DelegatedAuthMethod,
  DirectoryQuery,
  DisplayPlatform,
  FilesViewScope,
  ImagePackImageInfo,
  ImagePackImageSource,
  ImagePackScope,
  ImagePackUsage,
  InviteScopeSelection,
  MentionSurface,
  NavigationPreferenceUpdate,
  OidcBrowserLaunchResponse,
  PresenceKind,
  ResolvedCustomEmoji,
  RoomListFilter,
  RoomModerationAction,
  RoomNotificationMode,
  RoomSettingChange,
  RoomAccessDraftCommand,
  RoomAccessDraftScope,
  RoomAccessPreview,
  RoomAccessPreviewContext,
  CreateRoomAccessPreviewInput,
  CreateRoomAccessPreview,
  RoomTagKind,
  NotificationSinkSettings,
  NotificationDeliveryPreview,
  NotificationDeliveryPreviewSample,
  SavedSessionInfo,
  SearchScopeKind,
  SecureBackupSetupIntent,
  SessionStatusRefreshCommandTrigger,
  SettingsPatch,
  StageUploadBytesRequestItem,
  StagedUploadCompressionChoice,
  StagedUploadOutputSelection,
  ScheduledSendsScope,
  SubmissionResponse,
  ThreadOpenIntent,
  ThreadsListScope,
} from "../domain/types";
import type { DiagnosticLogSnapshot } from "../domain/diagnostics";
import type {
  ComposerDraftLeaseSnapshot,
  ComposerDraftScope
} from "../domain/composerDraftLifecycle";

export type ViewportSyncTrigger =
  | "page_load"
  | "resized"
  | "scale_factor_changed"
  | "density_commit"
  | "browser_resize";
export type ViewportSyncDensity = "compact" | "default" | "comfortable";

export interface ViewportSyncSize {
  width: number;
  height: number;
}

export interface ViewportSyncRect extends ViewportSyncSize {
  top: number;
  left: number;
}

export interface ViewportSyncObservation {
  trigger: ViewportSyncTrigger;
  density: ViewportSyncDensity;
  window: ViewportSyncSize;
  document: ViewportSyncSize;
  visualViewport: {
    present: boolean;
    width: number;
    height: number;
    offsetLeft: number;
    offsetTop: number;
  };
  body: ViewportSyncRect;
  root: ViewportSyncRect;
}

export interface ViewportSyncReceipt {
  generation: number;
  trigger: ViewportSyncTrigger;
  density: ViewportSyncDensity | null;
  nativeSupport: "supported" | "unsupported";
  decision: "in_sync" | "repair_to_parent_bounds" | "unsupported";
  nativeAligned: boolean;
  nativeOriginAligned: boolean;
  nativeSizeAligned: boolean;
  domAligned: boolean;
  domJsAligned: boolean;
  domRootAligned: boolean;
  parent: ViewportSyncRect | null;
  webview: ViewportSyncRect | null;
}

export interface ReceiptReaderResourceContent {
  bytes: number[];
  mime_type: string | null;
}

export interface DesktopApi {
  forAccountTab?(tabId: string): DesktopApi;
  getSnapshot(accountTabId?: string): Promise<DesktopSnapshot>;
  listAccountTabs(): Promise<AccountTabsSnapshot>;
  selectAccountTab(tabId: string): Promise<AccountTabsSnapshot>;
  addAccountTab(): Promise<AccountTabsSnapshot>;
  removeSignedOutAccountTab(tabId: string): Promise<AccountTabsSnapshot>;
  cancelAddAccountTab(tabId: string): Promise<AccountTabsSnapshot>;
  /**
   * #1504: sign out the account bound to a specific tab, which need not be the
   * selected one (account tab context menu).
   */
  logoutAccountTab(tabId: string): Promise<CommandSettlement>;
  getDesktopUpdateState(): Promise<DesktopUpdateState>;
  checkForDesktopUpdate(): Promise<void>;
  downloadDesktopUpdate(expectedGeneration: number): Promise<void>;
  restartToInstallDesktopUpdate(): Promise<void>;
  ignoreDesktopUpdate(version: string): Promise<void>;
  getMcpAssistantsState(): Promise<McpAssistantsState>;
  answerMcpApproval(requestId: number, allow: boolean): Promise<"applied" | "stale" | "store_failed">;
  setMcpPermission(clientName: string, accountId: string, need: McpNeed, allowed: boolean): Promise<void>;
  removeMcpAssistant(clientName: string): Promise<void>;
  registerMcpClient(client: McpRegistrationClient): Promise<McpRegisterOutcome>;
  createClaudeDesktopExtension(): Promise<McpExtensionOutcome>;
  settlementSnapshot(accountTabId?: string): Promise<DesktopSnapshot>;
  resyncSnapshot(accountTabId?: string): Promise<DesktopSnapshot>;
  getDiagnosticSnapshot(): Promise<DiagnosticLogSnapshot>;
  /** Native save dialog owned by the adapter; `null` when it was dismissed. */
  saveDiagnosticsReport(report: string, dialogTitle: string): Promise<string | null>;
  observeViewportSync(observation: ViewportSyncObservation): Promise<ViewportSyncReceipt>;
  discoverLoginMethods(homeserver: string): Promise<CommandSettlement>;
  startOidcLogin(
    homeserver: string,
    method: DelegatedAuthMethod,
    deviceDisplayName?: string
  ): Promise<OidcBrowserLaunchResponse>;
  cancelOidcLogin(): Promise<CommandAdmission>;
  completeOidcLogin(homeserver: string, callbackUrl: string): Promise<CommandSettlement>;
  submitLogin(
    homeserver: string,
    username: string,
    password: string,
    deviceDisplayName: string,
    platform: DisplayPlatform
  ): Promise<CommandSettlement>;
  submitSoftLogoutReauth(password: string): Promise<CommandSettlement>;
  listSavedSessions(): Promise<SavedSessionInfo[]>;
  switchAccount(session: SavedSessionInfo): Promise<CommandSettlement>;
  retrySlidingSyncCapability(): Promise<CommandAdmission>;
  changeHomeserver(): Promise<CommandAdmission>;
  logout(): Promise<CommandSettlement>;
  submitRecovery(secret: string): Promise<CommandAdmission>;
  /** Dedicated Secure Backup commands. */
  recoverSecureBackup: (secret: string) => Promise<CommandAdmission>;
  retrySecureBackupInspection: () => Promise<CommandAdmission>;
  startDeviceCleanup(): Promise<CommandAdmission>;
  submitDeviceCleanupUia(flowId: number, password: string): Promise<CommandAdmission>;
  eraseLocalDataAnyway(): Promise<CommandAdmission>;
  restartSync(): Promise<CommandAdmission>;
  updateSettings(patch: SettingsPatch): Promise<CommandAdmission>;
  importLegacySettings(patch: SettingsPatch): Promise<CommandAdmission>;
  updateNavigationPreference(update: NavigationPreferenceUpdate): Promise<CommandAdmission>;
  rebuildSearchIndex(): Promise<CommandAdmission>;
  setRoomUrlPreviewOverride(roomId: string, enabled: boolean): Promise<CommandAdmission>;
  selectRoomListFilter(filter: RoomListFilter): Promise<CommandAdmission>;
  markRoomAsRead(roomId: string, eventId: string): Promise<CommandAdmission>;
  markRoomAndThreadsAsRead(roomId: string): Promise<CommandAdmission>;
  markRoomAsUnread(roomId: string, unread: boolean): Promise<CommandAdmission>;
  forceRotateOutboundSession(roomId: string): Promise<CommandSettlement>;
  setRoomNotificationMode(roomId: string, mode: RoomNotificationMode): Promise<CommandAdmission>;
  refreshCurrentSessionStatus(trigger: SessionStatusRefreshCommandTrigger): Promise<CommandAdmission>;
  submitAccountManagementUia(flowId: number, password: string): Promise<CommandAdmission>;
  loadAccountManagementCapabilities(): Promise<CommandAdmission>;
  /** Account notification settings (#981). `load` is read-only. */
  loadAccountNotifications(): Promise<CommandAdmission>;
  /** Personal saved messages / bookmarks (#60). */
  listSavedMessages(): Promise<CommandAdmission>;
  saveMessage(roomId: string, eventId: string): Promise<CommandAdmission>;
  unsaveMessage(roomId: string, eventId: string): Promise<CommandAdmission>;
  /** Custom emoji and sticker image packs (`im.ponies.user_emotes` / `m.image_pack`, #52). */
  listImagePacks(roomId?: string | null): Promise<CommandAdmission>;
  loadRoomImagePacks(roomId: string): Promise<CommandAdmission>;
  createImagePack(
    scope: ImagePackScope,
    displayName: string,
    attribution: string | null,
    usage: ImagePackUsage[]
  ): Promise<CommandAdmission>;
  deleteImagePack(scope: ImagePackScope): Promise<CommandAdmission>;
  addImagePackImage(
    scope: ImagePackScope,
    shortcode: string,
    body: string | null,
    usage: ImagePackUsage[],
    source: ImagePackImageSource
  ): Promise<CommandAdmission>;
  removeImagePackImage(scope: ImagePackScope, shortcode: string): Promise<CommandAdmission>;
  setImagePackShortcode(
    scope: ImagePackScope,
    oldShortcode: string,
    newShortcode: string
  ): Promise<CommandAdmission>;
  importImagePack(
    scope: ImagePackScope,
    json: string,
    replace: boolean
  ): Promise<CommandAdmission>;
  exportImagePack(scope: ImagePackScope): Promise<CommandAdmission>;
  downloadImagePackThumbnail(mxcUri: string): Promise<CommandAdmission>;
  /** Contact security details (#1024); read-only. */
  loadContactSecurity(userId: string): Promise<CommandAdmission>;
  closeContactSecurity(): Promise<CommandAdmission>;
  /** Verify user (#1024): request SAS verification of the contact. */
  requestContactVerification(userId: string): Promise<CommandAdmission>;
  setNotificationCategory(category: NotificationCategory, enabled: boolean): Promise<CommandAdmission>;
  setAccountPushEnabled(enabled: boolean): Promise<CommandAdmission>;
  requestNotificationEmailToken(address: string, lang: string): Promise<CommandAdmission>;
  resendNotificationEmailToken(): Promise<CommandAdmission>;
  confirmNotificationEmail(): Promise<CommandAdmission>;
  submitNotificationEmailUia(flowId: number, password: string): Promise<CommandAdmission>;
  cancelNotificationEmail(): Promise<CommandAdmission>;
  enableEmailNotifications(address: string, lang: string): Promise<CommandAdmission>;
  disableEmailNotifications(): Promise<CommandAdmission>;
  /**
   * #1427 keyword push rules. `add` carries the raw field text; Rust trims and
   * validates it, then owns the deterministic rule id. Both are account state
   * writes and settle through the account notification operation state.
   */
  addNotificationKeyword(pattern: string): Promise<CommandAdmission>;
  removeNotificationKeyword(ruleId: string): Promise<CommandAdmission>;
  /**
   * Device-local notification delivery (#1427). The secret is written straight to the OS
   * credential store; the value is never echoed back in a snapshot, an event, or a receipt.
   */
  setNotificationDeliverySecret(sinkId: string, secret: string): Promise<CommandAdmission>;
  /**
   * #1468: the detail screen's single Save. Rust validates the destination, upserts its
   * non-secret fields, stores `secret` when one is given (`null` keeps the stored one), and
   * mints the content consent when `acceptContentConsent` is true. A refusal rejects.
   */
  saveNotificationSink(
    sink: NotificationSinkSettings,
    secret: string | null,
    acceptContentConsent: boolean
  ): Promise<CommandAdmission>;
  clearNotificationDeliverySecret(sinkId: string): Promise<CommandAdmission>;
  testNotificationDelivery(sinkId: string): Promise<CommandAdmission>;
  /**
   * #1492: the message the unsaved draft would send for the catalog's sample direct
   * message, rendered by Rust's digest. Stateless: no account, no credential, nothing kept.
   */
  previewNotificationDelivery(
    sink: NotificationSinkSettings,
    sample: NotificationDeliveryPreviewSample
  ): Promise<NotificationDeliveryPreview>;
  /**
   * #2202: store the user's GIF provider API key in Rust's credential store.
   * Write-only; never echoed back in snapshots, events, or logs.
   */
  setGifProviderApiKey(provider: GifProviderKind, apiKey: string): Promise<CommandAdmission>;
  clearGifProviderApiKey(provider: GifProviderKind): Promise<CommandAdmission>;
  queryGifPicker(
    kind: GifQueryKind,
    query: string,
    offset: number,
    limit: number
  ): Promise<CommandAdmission>;
  fetchRemoteGifMedia(url: string): Promise<CommandAdmission>;
  resetGifPickerSearch(): Promise<CommandAdmission>;
  changePassword(newPassword: string): Promise<CommandAdmission>;
  deactivateAccount(eraseData: boolean, password: string): Promise<CommandAdmission>;
  signOutOtherSessions(deviceIds: string[], password?: string): Promise<CommandAdmission>;
  currentSessionAccessToken(expectedSession: {homeserver: string; user_id: string; device_id: string}): Promise<SessionAccessTokenReply>;
  probeLocalEncryptionHealth(): Promise<CommandAdmission>;
  resetLocalData(): Promise<CommandAdmission>;
  bootstrapCrossSigning(): Promise<CommandAdmission>;
  enableKeyBackup(): Promise<CommandAdmission>;
  exportRoomKeys(destinationPath: string, passphrase: string): Promise<CommandAdmission>;
  importRoomKeys(sourcePath: string, passphrase: string): Promise<CommandAdmission>;
  chooseRoomKeyExportDestination(dialogTitle: string): Promise<string | null>;
  chooseRoomKeyImportSource(dialogTitle: string): Promise<string | null>;
  /** #1871: read-only detection of local Element sources. Imports nothing. */
  migrationDetectSources(): Promise<MigrationSources>;
  /** #1871: quit and relaunch Element Desktop on a loopback port, then import. */
  migrationImportElementDesktop(): Promise<MigrationImportAdmission>;
  historyExportTimeZone(): Promise<string>;
  exportHistory(
    scope: HistoryExportScopeInput,
    range: HistoryExportRangeInput,
    labels: HistoryExportLabels,
    dialogTitle: string,
    folderNameStem: string
  ): Promise<HistoryExportStart>;
  stopHistoryExport(targetRequestId: number): Promise<CommandAdmission>;
  retryHistoryExport(targetRequestId: number): Promise<HistoryExportStart>;
  bootstrapSecureBackup(
    passphrase: string | null,
    intent: SecureBackupSetupIntent
  ): Promise<CommandAdmission>;
  changeSecureBackupPassphrase(
    oldSecret: string,
    newPassphrase: string
  ): Promise<CommandAdmission>;
  /** Optional "Save to file" for the revealed recovery key (#927). */
  saveSecureBackupRecoveryKey(
    revealRequestId: number,
    recoveryKeyDestinationPath: string
  ): Promise<CommandAdmission>;
  /** Explicit "I saved the recovery key" confirmation (#927). */
  confirmSecureBackupRecoveryKeySaved(revealRequestId: number): Promise<CommandAdmission>;
  acceptVerification(flowId: number): Promise<CommandAdmission>;
  startOwnUserSas(): Promise<CommandAdmission>;
  retryCurrentDeviceTrustDiscovery(): Promise<CommandAdmission>;
  mismatchSasVerification(flowId: number): Promise<CommandAdmission>;
  /** Identity bootstrap (#1049); the recovery key is revealed on screen. */
  startSessionBootstrap(passphrase: string | null): Promise<CommandAdmission>;
  confirmSessionBootstrapSaved(flowId: number): Promise<CommandAdmission>;
  confirmSasVerification(flowId: number): Promise<CommandAdmission>;
  cancelVerification(flowId: number): Promise<CommandAdmission>;
  resetIdentity(): Promise<CommandAdmission>;
  cancelIdentityReset(flowId: number): Promise<CommandAdmission>;
  submitIdentityResetPassword(flowId: number, password: string): Promise<CommandAdmission>;
  submitIdentityResetOAuth(flowId: number): Promise<CommandAdmission>;
  resolveComposerKeyAction(
    surface: ComposerSurface,
    keyEvent: ComposerKeyEvent,
    options: ComposerResolverOptions
  ): Promise<ComposerResolvedAction>;
  /** #2341 / #52: the draft as the timeline will draw it once sent (Core-rendered). */
  renderComposerPreview(
    document: ComposerDocument,
    roomId?: string | null
  ): Promise<ComposerPreview>;
  /** #52: resolve custom-emoji shortcodes in a composer draft via Rust image-pack rules. */
  resolveComposerShortcodes(
    text: string,
    roomId?: string | null
  ): Promise<ResolvedCustomEmoji[]>;
  /** #52: send a Matrix `m.sticker` event to a room or thread timeline. */
  sendSticker(
    roomId: string,
    body: string,
    url: string,
    info?: ImagePackImageInfo | null,
    threadRootEventId?: string | null
  ): Promise<CommandAdmission>;
  selectSpace(spaceId: string | null, input?: NavigationInput): Promise<CommandAdmission>;
  reorderSpaces(spaceIds: string[]): Promise<CommandAdmission>;
  /**
   * `activationId` is the notification activation that asked for this selection
   * (#1953); it is passed through, never interpreted, here.
   */
  selectRoom(
    roomId: string,
    input?: NavigationInput,
    activationId?: number
  ): Promise<CommandSettlement>;
  openActivityEvent(roomId: string, eventId: string): Promise<CommandSettlement>;
  openPinnedEvent(roomId: string, eventId: string): Promise<CommandSettlement>;
  openNotificationEvent(
    roomId: string,
    eventId: string,
    activationId?: number
  ): Promise<CommandSettlement>;
  openReplyQuoteEvent(roomId: string, eventId: string): Promise<CommandSettlement>;
  selectSearchResult(roomId: string, eventId: string): Promise<CommandSettlement>;
  openTimelineAtTimestamp(roomId: string, timestampMs: number): Promise<CommandSettlement>;
  dismissEventNavigationFailure(): Promise<CommandAdmission>;
  dismissUnverifiedOwnSessionsAlert(): Promise<CommandAdmission>;
  closeFocusedContext(): Promise<CommandSettlement>;
  closeSearch(): Promise<CommandSettlement>;
  beginComposerDraftRendererGeneration(): Promise<string>;
  acquireComposerDraftLease(
    scope: ComposerDraftScope,
    rendererGeneration: string
  ): Promise<ComposerDraftLeaseSnapshot>;
  releaseComposerDraftLease(leaseId: string, rendererGeneration: string): Promise<void>;
  sendText(
    account: ComposerDraftAccountOwner,
    leaseId: string,
    rendererGeneration: string,
    submissionId: string,
    roomId: string,
    document: ComposerDocument,
    draftRevision?: ComposerDraftRevision
  ): Promise<SubmissionResponse>;
  scheduleSend(
    account: ComposerDraftAccountOwner,
    leaseId: string,
    rendererGeneration: string,
    target: ComposerTarget,
    document: ComposerDocument,
    sendAtMs: number,
    draftRevision: ComposerDraftRevision
  ): Promise<ComposerDraftAcceptanceResponse>;
  stageUploadBytes(
    target: ComposerTarget,
    items: StageUploadBytesRequestItem[],
    composerDocument?: ComposerDocument
  ): Promise<CommandSettlement>;
  selectStagedUploadOutput(
    target: ComposerTarget,
    stagedId: string,
    selection: StagedUploadOutputSelection
  ): Promise<CommandSettlement>;
  retryStagedUploadPreparation(target: ComposerTarget, stagedId: string): Promise<CommandSettlement>;
  useOriginalStagedUpload(target: ComposerTarget, stagedId: string): Promise<CommandSettlement>;
  preparedUploadPreview(
    target: ComposerTarget,
    stagedId: string,
    variantId: string
  ): Promise<number[]>;
  sendPreparedUploads(
    account: ComposerDraftAccountOwner,
    leaseId: string,
    rendererGeneration: string,
    target: ComposerTarget,
    draftRevision: ComposerDraftRevision,
    draftDocument?: ComposerDocument
  ): Promise<PreparedUploadSendResponse>;
  updateStagedUploadCaption(
    target: ComposerTarget,
    stagedId: string,
    document: ComposerDocument | null
  ): Promise<CommandSettlement>;
  updateStagedUploadCompression(
    target: ComposerTarget,
    stagedId: string,
    compressionChoice: StagedUploadCompressionChoice
  ): Promise<CommandSettlement>;
  clearUploadStaging(target: ComposerTarget): Promise<CommandSettlement>;
  cancelScheduledSend(scheduledId: string): Promise<CommandAdmission>;
  rescheduleScheduledSend(
    scheduledId: string,
    document: ComposerDocument,
    sendAtMs: number
  ): Promise<CommandAdmission>;
  retrySend(roomId: string, transactionId: string): Promise<CommandAdmission>;
  cancelSend(roomId: string, transactionId: string): Promise<CommandAdmission>;
  sendReaction(roomId: string, eventId: string, reactionKey: string): Promise<CommandAdmission>;
  redactReaction(
    roomId: string,
    eventId: string,
    reactionKey: string,
    reactionEventId: string
  ): Promise<CommandAdmission>;
  startPoll(
    roomId: string,
    question: string,
    options: string[],
    kind: PollKind,
    maxSelections?: number
  ): Promise<CommandAdmission>;
  /** #2519: reports the clicked option; Rust derives the vote payload. */
  castPollVote(
    roomId: string,
    pollEventId: string,
    optionId: string
  ): Promise<CommandAdmission>;
  endPoll(roomId: string, pollEventId: string): Promise<CommandAdmission>;
  sendReadReceipt(roomId: string, eventId: string, threadRootEventId?: string | null): Promise<void>;
  setFullyRead(roomId: string, eventId: string): Promise<void>;
  setTyping(roomId: string, isTyping: boolean): Promise<void>;
  setPresence(presence: PresenceKind): Promise<CommandAdmission>;
  setDisplayName(displayName: string | null): Promise<CommandAdmission>;
  setLocalUserAlias(userId: string, alias: string | null): Promise<CommandAdmission>;
  ignoreUser(userId: string): Promise<CommandAdmission>;
  unignoreUser(userId: string): Promise<CommandAdmission>;
  reportUser(userId: string, reason: string): Promise<CommandAdmission>;
  reportContent(roomId: string, eventId: string, reason: string): Promise<CommandAdmission>;
  reportRoom(roomId: string, reason: string): Promise<CommandAdmission>;
  setAvatar(mimeType: string, bytes: number[]): Promise<CommandAdmission>;
  editMessage(
    roomId: string,
    eventId: string,
    document: ComposerDocument
  ): Promise<CommandAdmission>;
  redactMessage(roomId: string, eventId: string): Promise<CommandAdmission>;
  loadMessageSource(roomId: string, eventId: string): Promise<CommandAdmission>;
  requestRoomKey(
    roomId: string,
    eventId: string,
    origin?: "user" | "automatic",
    timelineKey?: TimelineKey
  ): Promise<CommandAdmission>;
  requestHistoryKeys(roomId: string, forceAll?: boolean): Promise<CommandAdmission>;
  requestLateDecryption(
    roomId: string,
    timelineKey?: TimelineKey
  ): Promise<CommandAdmission>;
  forwardMessage(
    roomId: string,
    sourceEventId: string,
    destinationRoomId: string
  ): Promise<CommandAdmission>;
  loadLinkPreviews(roomId: string, eventId: string): Promise<CommandAdmission>;
  hideLinkPreview(roomId: string, eventId: string): Promise<CommandAdmission>;
  leaveRoom(roomId: string): Promise<CommandAdmission>;
  leaveSpace(spaceId: string, childRoomIds: string[]): Promise<CommandSettlement>;
  forgetRoom(roomId: string): Promise<CommandAdmission>;
  setRoomTag(roomId: string, tag: RoomTagKind, order?: number | null): Promise<CommandSettlement>;
  removeRoomTag(roomId: string, tag: RoomTagKind): Promise<CommandSettlement>;
  pinEvent(roomId: string, eventId: string): Promise<CommandSettlement>;
  unpinEvent(roomId: string, eventId: string): Promise<CommandSettlement>;
  openActivity(): Promise<CommandAdmission>;
  closeActivity(): Promise<CommandAdmission>;
  setActivityTab(tab: ActivityTab): Promise<CommandAdmission>;
  paginateActivity(tab: ActivityTab, cursor?: string | null): Promise<CommandAdmission>;
  retryActivityResolution(): Promise<CommandAdmission>;
  markActivityRead(target: ActivityMarkReadTarget): Promise<CommandAdmission>;
  setComposerDraft(
    account: ComposerDraftAccountOwner,
    leaseId: string,
    rendererGeneration: string,
    roomId: string,
    document: ComposerDocument,
    revision: ComposerDraftRevision
  ): Promise<CommandAdmission>;
  dismissAssistantDraftMarker(
    account: ComposerDraftAccountOwner,
    target: ComposerTarget
  ): Promise<CommandAdmission>;
  openThread(
    roomId: string,
    rootEventId: string,
    intent: ThreadOpenIntent
  ): Promise<CommandAdmission>;
  closeThread(): Promise<CommandAdmission>;
  openThreadsList(scope: ThreadsListScope): Promise<CommandAdmission>;
  closeThreadsList(): Promise<CommandAdmission>;
  paginateThreadsList(scope: ThreadsListScope): Promise<CommandAdmission>;
  openScheduledSendsList(scope: ScheduledSendsScope): Promise<CommandAdmission>;
  closeScheduledSendsList(): Promise<CommandAdmission>;
  openFilesView(scope: FilesViewScope, filter: AttachmentFilter, sort: AttachmentSort): Promise<CommandAdmission>;
  closeFilesView(): Promise<CommandAdmission>;
  subscribeReceiptReader(
    source: ReceiptSourceRef,
    start: number,
    limit: number
  ): Promise<string>;
  receiveReceiptReader(scope: string): Promise<ViewDelivery | null>;
  updateReceiptReaderWindow(scope: string, request: ReaderWindowRequest): Promise<void>;
  observeReceiptReaderAvatars(scope: string, request: ReaderAvatarObservation): Promise<void>;
  ackReceiptReader(scope: string, revision: string): Promise<void>;
  readReceiptReaderResource(
    scope: string,
    revision: string,
    sourceRef: string
  ): Promise<ReceiptReaderResourceContent | null>;
  closeReceiptReader(scope: string): Promise<void>;
  setThreadComposerDraft(
    account: ComposerDraftAccountOwner,
    leaseId: string,
    rendererGeneration: string,
    roomId: string,
    rootEventId: string,
    document: ComposerDocument,
    revision: ComposerDraftRevision
  ): Promise<CommandAdmission>;
  sendThreadReply(
    account: ComposerDraftAccountOwner,
    leaseId: string,
    rendererGeneration: string,
    submissionId: string,
    roomId: string,
    rootEventId: string,
    document: ComposerDocument,
    draftRevision?: ComposerDraftRevision,
    /** #1643: the thread composer's Rust-owned reply target, if any. */
    inReplyToEventId?: string | null
  ): Promise<SubmissionResponse>;
  submitSearch(query: string, scope: SearchScopeKind): Promise<CommandSettlement>;
  queryDirectory(query: DirectoryQuery): Promise<CommandSettlement>;
  joinDirectoryRoom(roomIdOrAlias: string, viaServers?: string[]): Promise<CommandSettlement>;
  previewJoinTarget(roomIdOrAlias: string, viaServers?: string[]): Promise<CommandSettlement>;
  dismissDirectoryPreview(): Promise<CommandAdmission>;
  joinRoom(roomId: string): Promise<CommandSettlement>;
  loadRoomSettings(roomId: string): Promise<CommandSettlement>;
  loadSpaceMembers(spaceId: string, generation: number): Promise<CommandSettlement>;
  loadSpaceChildren(spaceId: string, generation: number): Promise<CommandSettlement>;
  inviteUserToSpace(
    spaceId: string,
    userId: string,
    generation: number
  ): Promise<CommandSettlement>;
  cancelSpaceInvite(
    spaceId: string,
    userId: string,
    generation: number
  ): Promise<CommandSettlement>;
  queryMentionCandidates(
    roomId: string,
    surface: MentionSurface,
    query: string
  ): Promise<void>;
  repairRoomTimeline(roomId: string): Promise<CommandAdmission>;
  updateRoomSetting(roomId: string, change: RoomSettingChange): Promise<CommandSettlement>;
  moderateRoomMember(
    roomId: string,
    targetUserId: string,
    action: RoomModerationAction,
    reason?: string | null
  ): Promise<CommandSettlement>;
  updateRoomMemberRole(
    roomId: string,
    targetUserId: string,
    powerLevel: number
  ): Promise<CommandSettlement>;
  updateSpaceMemberRole(
    spaceId: string,
    userId: string,
    generation: number,
    expectedPowerLevelsRevision: string | null,
    expectedPowerLevel: number,
    powerLevel: number,
    confirmed: boolean
  ): Promise<CommandSettlement>;
  /** #1416: `aliasLocalpart === null` previews the create session's default. */
  previewRoomAddress(createSessionId: number, aliasLocalpart: string | null): Promise<RoomAddressPreview>;
  setRoomAccessDraft(command: RoomAccessDraftCommand): Promise<CommandAdmission>;
  previewRoomAccess(
    scope: RoomAccessDraftScope,
    context: RoomAccessPreviewContext
  ): Promise<RoomAccessPreview>;
  previewCreateRoomAccess(
    scope: RoomAccessDraftScope,
    input: CreateRoomAccessPreviewInput
  ): Promise<CreateRoomAccessPreview>;
  createRoom(request: CreateRoomRequest): Promise<CreateRoomSettlement>;
  createSpace(name: string): Promise<CommandSettlement>;
  setSpaceChild(spaceId: string, childRoomId: string): Promise<CommandAdmission>;
  setSpaceChildSuggested(
    spaceId: string,
    childRoomId: string,
    suggested: boolean
  ): Promise<CommandAdmission>;
  joinSuggestedSpaceRooms(spaceId: string): Promise<CommandAdmission>;
  dismissSuggestedSpaceRooms(spaceId: string): Promise<CommandAdmission>;
  checkRoomAddressAvailability(aliasLocalpart: string): Promise<CommandAdmission>;
  clearRoomAddressAvailability(): Promise<CommandAdmission>;
  acceptInvite(roomId: string): Promise<CommandSettlement>;
  declineInvite(roomId: string): Promise<CommandSettlement>;
  /**
   * #1702: opens the direct chat with `userId`; creates it only when
   * `createIfMissing`, otherwise settles `missing` and creates nothing.
   */
  startDirectMessage(userId: string, createIfMissing: boolean): Promise<DirectMessageSettlement>;
  startAdvisoryDirectMessage(
    userId: string,
    document: ComposerDocument,
    createIfMissing: boolean,
    occupiedEditorRoomId: string | null
  ): Promise<AdvisoryDirectMessageSettlement>;
  inviteUser(roomId: string, userId: string): Promise<CommandSettlement>;
  openInviteWorkflow(roomId: string): Promise<CommandSettlement>;
  closeInviteWorkflow(): Promise<CommandSettlement>;
  searchInviteTargets(roomId: string, query: string): Promise<CommandSettlement>;
  setInviteScope(roomId: string, scope: InviteScopeSelection): Promise<CommandSettlement>;
  selectInviteTarget(roomId: string, userId: string): Promise<CommandSettlement>;
  removeInviteTarget(userId: string): Promise<CommandSettlement>;
  inviteTargets(
    roomId: string,
    userIds: string[],
    scope: InviteScopeSelection
  ): Promise<CommandSettlement>;
  setComposerReplyTarget(roomId: string, eventId: string): Promise<CommandAdmission>;
  requestReplyQuoteThumbnail(roomId: string, quotedEventId: string): Promise<void>;
  cancelComposerReply(): Promise<CommandAdmission>;
  setThreadComposerReplyTarget(
    roomId: string,
    rootEventId: string,
    eventId: string
  ): Promise<CommandAdmission>;
  cancelThreadComposerReply(roomId: string, rootEventId: string): Promise<CommandAdmission>;
  sendReply(
    account: ComposerDraftAccountOwner,
    leaseId: string,
    rendererGeneration: string,
    submissionId: string,
    roomId: string,
    inReplyToEventId: string,
    document: ComposerDocument,
    draftRevision?: ComposerDraftRevision
  ): Promise<SubmissionResponse>;
  startRoomCrawl(roomId: string): Promise<CommandAdmission>;
  stopRoomCrawl(roomId: string): Promise<CommandAdmission>;
}

export interface ComposerDraftAccountOwner {
  homeserver: string;
  userId: string;
  deviceId: string;
}
