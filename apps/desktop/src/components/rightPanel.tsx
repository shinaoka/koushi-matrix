import {
  type FormEvent,
  type ReactNode,
  type RefObject,
  useEffect,
  useMemo
} from "react";
import { X } from "lucide-react";
import { t } from "../i18n/messages";
import type {
  StagedUploadOutputSelection,
  AttachmentFilter,
  AttachmentScope,
  AttachmentSort,
  DesktopSnapshot,
  DisplayDensity,
  MentionSurface,
  FilesViewScope,
  ComposerDocument,
  ResolveComposerKeyAction,
  RoomModerationAction,
  InviteTargetCandidate,
  RoomNotificationMode,
  RoomJoinRule,
  RoomSettingChange,
  RoomAccessDraftCommand,
  RoomAccessPreview,
  SavedSessionInfo,
  SearchResult,
  SettingsPatch,
  SpaceLocalPresentation,
  SpaceMemberRoleOption,
  SecureBackupSetupIntent,
  ThreadOpenIntent,
  ThreadsListScope,
  AccountTabsSnapshot,
  SessionStatusRefreshCommandTrigger
} from "../domain/types";
import {
  focusedTimelineKey,
  threadTimelineKey
} from "../domain/coreEvents";
import {
  currentSavedSession,
  forwardDestinationsFromSnapshot,
  hasScheduledSendPersistenceFailure,
  ICON_SIZE,
  ignoreComposerKeyAction,
  pinnedEventIdsForRoom,
  pinnedEventsForRoom,
  roomDisplayLabel,
  savedEventIdsForRoom,
  shortcutLabelProfileFromLocaleProfile,
  threadReplyToTimelineMessage
} from "../app/uiShared";
import { selectMentionCandidates } from "../domain/appStore";
import { documentFromText } from "../domain/composerDocument";
import {
  roomOrSpaceForPeoplePanelScope,
  type PeoplePanelScope,
  type RightPanelMode
} from "../domain/rightPanel";
import { RecoveryPanel } from "./auth";
import {
  TimelineView,
  type OpenSenderDeviceAdvisory,
  type TimelineDiagnosticLogEntry,
  type TimelineRowActionHandlers,
  type TimelineTransport
} from "./TimelineView";
import { FilesView } from "./FilesView";
import type { MarkdownDocumentBlockDto } from "../backend/linkMediaPort";
import { writeClipboardText } from "./timeline/TimelineMessageBody";
import { MarkdownDocumentPanel } from "./timeline/MarkdownDocumentPanel";
import { MarkdownDocumentDiffPanel } from "./timeline/MarkdownDocumentDiffPanel";
import type {
  MarkdownDocument,
  MarkdownDocumentDiffRequest,
  MarkdownDocumentSource
} from "./timeline/MarkdownDocumentContext";
import { ModalDialog } from "./ModalDialog";
import { RoomInfoPanel, type RoomInfoRevealRequest } from "./RoomInfoPanel";
import { sidebarRoomAccess } from "../domain/accessCondition";
import { Tooltip } from "./Tooltip";
import type { HistoryExportControls } from "./HistoryExportDialog";
import { SpaceInfoPanel } from "./SpaceInfoPanel";
import { ThreadsListView } from "./ThreadsListView";
import { SavedMessagesView } from "./SavedMessagesView";
import { UserSettingsPanel } from "./UserSettingsPanel";
import { AccountTabStrip, type AccountTabAction, type RuntimeAlert } from "./Shell";
import type { AccountNotificationActions } from "./user-settings/AccountNotificationsSections";
import type { NotificationDeliveryActions } from "./user-settings/NotificationDeliverySection";
import type { NotificationPermission } from "../domain/desktopNotification";
import { PeoplePanel, ProfilePanel } from "./PeoplePanel";
import type { ContactSecurityActions } from "./ContactSecurityDetails";
import {
  SpaceMembersPanel,
  type SpaceInviteAvailabilityReason,
  type SpaceInviteCancellationAvailabilityReason
} from "./SpaceMembersPanel";
import { MessageArticle, PinnedEventsList, ScheduledMessagesList, SearchResults } from "./mediaLists";
import { ThreadComposer, type ComposerSendingAccount } from "./composer";
import { UploadStagingDialog, uploadStagingItemsAreSendable } from "./dialogs";
import type { ComposerModeProp, OpenContextMenu } from "../app/uiShared";
import { useStableEvent } from "./useStableEvent";
import { useTimelineStoreContext } from "./timelineStoreContext";
import { composerReplyQuote } from "../domain/composerReplyQuote";
import { replyQuoteHasThumbnail } from "./timeline/ReplyQuoteThumbnail";
import { touchpadScrollResamplingEnabled } from "./timeline/touchpadScrollResampler";
import type { SettingsCategoryId } from "../domain/settingsNavigation";

const noopSearchSpaceInviteTargets = async (): Promise<InviteTargetCandidate[]> => [];
const noopResetSpaceInviteSearch = (): void => undefined;

const NO_MEDIA_DOWNLOADS: NonNullable<
  DesktopSnapshot["state"]["ui"]["timeline"]["media_downloads"]
> = {};

const DEFAULT_COMPOSER_SETTINGS: { math_mode: boolean; recent_emojis: string[] } = {
  math_mode: true,
  recent_emojis: []
};

/** A thread pane has no nested threads; one identity keeps TimelineView's memo. */
function ignoreOpenThread(): void {}

export function ContextualRightPanel({
  activeRoom,
  activeSpace,
  activeSpaceName,
  accountManagementUrl = null,
  settingsScope = "account",
  accountSettingsCategory = "account",
  sendingAccount = null,
  onSettingsScopeChange = () => undefined,
  displayDensity = "comfortable",
  composerReadOnly,
  isRecoveryBusy,
  mode,
  markdownDocument = null,
  markdownDocumentDiff = null,
  onReplyToMarkdownDocumentBlock,
  threadsListScope = { kind: "home" },
  peoplePanelScope = null,
  selectedProfileUserId = null,
  recoverySecretFilled,
  recoverySecretInputRef,
  snapshot,
  timelineTransport = null,
  searchIndexingPending = false,
  searchPending = false,
  searchTooShortMinChars = null,
  searchQuery,
  searchResults,
  onCloseThread,
  onClosePanel,
  onOpenThread,
  onOpenFiles,
  onOpenPinnedEvent = () => undefined,
  onUnpinPinnedEvent = () => undefined,
  onRefreshSavedMessages = () => undefined,
  onOpenSavedMessage = () => undefined,
  onUnsaveMessage = () => undefined,
  onOpenSpaceMembers,
  startSpaceMembersInInviteMode = false,
  onOpenContextMenu,
  onDiagnostic,
  onRequestMemberAvatarThumbnail,
  spaceInviteAvailabilityReason,
  onCancelInvite,
  canCancelInvite = false,
  cancelAvailabilityReason,
  cancelInviteFailure = false,
  roleUpdateFailure = false,
  onOpenPeople: _onOpenPeople,
  onOpenProfile,
  onBackToPeople,
  onRefreshFilesView,
  onPaginateThreadsList,
  onCancelScheduledSend = () => undefined,
  onRescheduleScheduledSend = () => undefined,
  scheduledSendNotice = null,
  onOpenRecovery,
  onManageAccount = () => undefined,
  onRefreshCurrentSessionStatus = () => undefined,
  accountTabs = null,
  selectedAccountTabId = null,
  onSelectAccountTab = () => undefined,
  onAddAccountTab = () => undefined,
  onRemoveSignedOutAccountTab = () => undefined,
  onAccountTabAction,
  canRestartSync = false,
  onRestartSync = () => undefined,
  runtimeAlerts = [],
  secureBackupNotice = null,
  runtimeAlertRetrying = false,
  onRetryRuntimeAlert = () => undefined,
  onRetrySecureBackupInspection,
  onRetrieveSessionAccessToken,
  sessionAccessTokenAvailable,
  onProbeLocalEncryption,
  onResetLocalData,
  onLogout = () => undefined,
  onInviteUser = () => undefined,
  onAcceptInvite,
  onJoinRoom,
  onReturnToInvite = () => undefined,
  onInviteUserToSpace = () => undefined,
  onInviteSearchCandidateToSpace = () => undefined,
  onSearchSpaceInviteTargets = noopSearchSpaceInviteTargets,
  onResetSpaceInviteSearch = noopResetSpaceInviteSearch,
  canInviteToSpace = false,
  onModerateMember = () => undefined,
  onResolveKnockRequest,
  onSetLocalUserAlias = () => undefined,
  onSetRoomNotificationMode = () => undefined,
  onOpenSenderProfile,
  onOpenSenderDeviceAdvisory,
  onStartDirectMessage = () => undefined,
  onUpdateMemberRole = () => undefined,
  onUpdateSpaceMemberRole = () => undefined,
  onReloadSpaceMemberRoles = () => undefined,
  onRecoverySecretPresenceChange,
  onReply,
  onOpenMatrixTarget,
  onOpenReplyQuote,
  onResultSelect,
  onSubmitRecovery,
  onAcceptVerification,
  onBootstrapCrossSigning,
  onCancelVerification,
  onConfirmSasVerification,
  onChooseRoomKeyExportDestination = async () => null,
  onChooseRoomKeyImportSource = async () => null,
  onExportRoomKeys,
  onImportRoomKeys,
  onBootstrapSecureBackup,
  onChangeSecureBackupPassphrase,
  onSaveSecureBackupRecoveryKey,
  onConfirmSecureBackupRecoveryKeySaved,
  onEnableKeyBackup,
  onResetIdentity,
  onCancelIdentityReset,
  onResolveComposerKeyAction = ignoreComposerKeyAction,
  onSetAvatar = () => undefined,
  onSetDisplayName = () => undefined,
  onSubmitIdentityResetOAuth,
  onSubmitIdentityResetPassword,
  onUpdateSettings = () => undefined,
  onRebuildSearchIndex = () => undefined,
  onSetRoomUrlPreviewOverride = () => undefined,
  onRepairRoomTimeline = () => undefined,
  onRequestHistoryKeys,
  onForceRotateOutboundSession = () => undefined,
  historyExportControls,
  onUpdateRoomSetting = () => undefined,
  roomAccessPreview = null,
  roomHistoryPreview = null,
  onSetRoomAccessDraft = () => undefined,
  roomInfoReveal = null,
  onRoomInfoRevealHandled,
  onUpdateSpaceJoinRule,
  onUpdateSpaceTopic,
  onSetSpaceChildSuggested,
  onIgnoreUser = () => undefined,
  onUnignoreUser = () => undefined,
  onReportUser = () => undefined,
  onLoadAccountManagementCapabilities = () => undefined,
  onChangePassword = () => undefined,
  accountNotificationActions,
  notificationDeliveryActions,
  notificationPermission,
  contactSecurityActions,
  onDeactivateAccount = () => undefined,
  onSignOutOtherSessions = () => undefined,
  onSubmitAccountManagementUia = () => undefined,
  onStartCrawlRoom = () => undefined,
  onStopCrawlRoom = () => undefined,
  onDisplayDensityChange = () => undefined,
  onSetSpaceLocalOverride = () => undefined,
  spaceLocalOverrides = {},
  onTimelineDiagnosticLogEntry,
  onThreadComposerDocumentChange,
  onThreadAttachFiles = () => undefined,
  onThreadClearUploadStaging = () => undefined,
  onThreadLoadStagedUploadPreview = async () => [],
  onThreadMentionQueryChange = () => undefined,
  onThreadRetryStagedUploadPreparation = () => undefined,
  onThreadReplySend,
  onThreadComposerReply = () => undefined,
  onThreadComposerCancelReply = () => undefined,
  onThreadScheduleSend,
  onThreadSelectStagedUploadOutput = () => undefined,
  onThreadSendStagedAttachments = () => undefined,
  onThreadUseOriginalStagedUpload = () => undefined,
  onThreadUpdateStagedUploadCaption = () => undefined,
  threadComposerDraftImeKey,
  threadComposerNotice = null,
  threadComposerDocumentOverride,
  onDismissThreadAssistantDraft
}: {
  activeRoom: DesktopSnapshot["state"]["domain"]["rooms"][number] | null;
  activeSpace: DesktopSnapshot["state"]["domain"]["spaces"][number] | null;
  activeSpaceName: string;
  displayDensity?: DisplayDensity;
  /**
   * #1748: Rust-projected send admission; the thread composer and the
   * scheduled-send editor are read-only. Required since #1983: a caller that
   * omits it would reopen an editable box whose save the runtime refuses.
   */
  composerReadOnly: boolean;
  isRecoveryBusy: boolean;
  mode: RightPanelMode;
  /** #2097: the Markdown attachment shown when `mode` is `document`. */
  markdownDocument?: MarkdownDocument | null;
  /** #2097: the version diff request shown when `mode` is `documentDiff`. */
  markdownDocumentDiff?: MarkdownDocumentDiffRequest | null;
  /** #2097: quote a selected rendered block into a thread reply on the file's message. */
  onReplyToMarkdownDocumentBlock?: (
    source: MarkdownDocumentSource,
    block: MarkdownDocumentBlockDto,
    formattedQuote: string
  ) => void;
  threadsListScope?: ThreadsListScope;
  peoplePanelScope?: PeoplePanelScope | null;
  roomInfoInitialSection?: "members" | null;
  selectedProfileUserId?: string | null;
  recoverySecretFilled: boolean;
  recoverySecretInputRef: RefObject<HTMLInputElement | null>;
  snapshot: DesktopSnapshot;
  timelineTransport?: TimelineTransport | null;
  searchIndexingPending?: boolean;
  searchPending?: boolean;
  searchTooShortMinChars?: number | null;
  searchQuery: string;
  searchResults: SearchResult[];
  /** @deprecated Account selection belongs to the persistent account tabs. */
  savedSessions?: SavedSessionInfo[];
  onCloseThread: () => void;
  onClosePanel: () => void;
  onOpenThread: (
    roomId: string,
    rootEventId: string,
    intent: ThreadOpenIntent
  ) => void;
  onOpenFiles: (scope: FilesViewScope) => void;
  onOpenPinnedEvent?: (roomId: string, eventId: string, threadRootEventId: string | null) => void;
  onUnpinPinnedEvent?: (roomId: string, eventId: string) => void;
  onRefreshSavedMessages?: () => void;
  onOpenSavedMessage?: (roomId: string, eventId: string) => void;
  onUnsaveMessage?: (roomId: string, eventId: string) => void;
  onOpenSpaceMembers?: (startInInviteMode?: boolean) => void;
  startSpaceMembersInInviteMode?: boolean;
  onOpenContextMenu?: OpenContextMenu;
  onDiagnostic?: (message: string) => void;
  spaceInviteAvailabilityReason?: SpaceInviteAvailabilityReason;
  onCancelInvite?: (userId: string) => void;
  canCancelInvite?: boolean;
  cancelAvailabilityReason?: SpaceInviteCancellationAvailabilityReason;
  cancelInviteFailure?: boolean;
  roleUpdateFailure?: boolean;
  onOpenPeople?: () => void;
  onOpenProfile?: (userId: string) => void;
  onBackToPeople?: () => void;
  onRefreshFilesView: (scope: AttachmentScope, filter: AttachmentFilter, sort: AttachmentSort) => void;
  onPaginateThreadsList: (scope: ThreadsListScope) => void;
  onCancelScheduledSend?: (scheduledId: string) => void;
  onRescheduleScheduledSend?: (
    scheduledId: string,
    document: ComposerDocument,
    sendAtMs: number
  ) => void;
  /** #2541: localized failure reported for a refused scheduled-send request. */
  scheduledSendNotice?: string | null;
  onOpenRecovery: () => void;
  onManageAccount?: () => void;
  onRefreshCurrentSessionStatus?: (trigger: SessionStatusRefreshCommandTrigger) => void;
  accountManagementUrl?: string | null;
  accountTabs?: AccountTabsSnapshot | null;
  selectedAccountTabId?: string | null;
  onSelectAccountTab?: (id: string) => void;
  onAddAccountTab?: () => void;
  onRemoveSignedOutAccountTab?: (id: string) => void;
  onAccountTabAction?: (tabId: string, action: AccountTabAction) => void;
  canRestartSync?: boolean;
  onRestartSync?: () => void;
  runtimeAlerts?: RuntimeAlert[];
  /**
   * #2086: the send-blocked notice element shared with the main composer, so
   * the thread and scheduled-send panes offer the same way out of the block.
   */
  secureBackupNotice?: ReactNode;
  runtimeAlertRetrying?: boolean;
  onRetryRuntimeAlert?: (kind: RuntimeAlert["kind"]) => void;
  /** #2086: Settings re-checks Secure Backup through the same typed command. */
  onRetrySecureBackupInspection?: () => void;
  settingsScope?: "account" | "app";
  /** The Account Settings page to open on (#1505 opens Sessions). */
  accountSettingsCategory?: SettingsCategoryId;
  sendingAccount?: ComposerSendingAccount | null;
  onSettingsScopeChange?: (scope: "account" | "app") => void;
  onRetrieveSessionAccessToken?: () => Promise<import("../backend/desktopApi").SessionAccessTokenReply>;
  sessionAccessTokenAvailable?: boolean;
  onProbeLocalEncryption: () => void;
  onResetLocalData: () => void;
  onLogout?: () => void;
  onInviteUser?: (roomId: string, title: string) => void;
  onReturnToInvite?: () => void;
  onInviteUserToSpace?: (userId: string) => void;
  onInviteSearchCandidateToSpace?: (userId: string) => void | Promise<void>;
  onSearchSpaceInviteTargets?: (query: string) => Promise<InviteTargetCandidate[]>;
  onResetSpaceInviteSearch?: () => void;
  canInviteToSpace?: boolean;
  onModerateMember?: (
    roomId: string,
    targetUserId: string,
    action: RoomModerationAction,
    reason: string | null
  ) => void;
  /** #1421: resolve a pending knock request (accept = invite, decline = kick). */
  onResolveKnockRequest?: (
    roomId: string,
    targetUserId: string,
    decision: "accept" | "decline"
  ) => void;
  onSetLocalUserAlias?: (userId: string, alias: string | null) => void;
  onRequestMemberAvatarThumbnail?: (mxcUri: string) => void | Promise<void | (() => void)>;
  onSetRoomNotificationMode?: (roomId: string, mode: RoomNotificationMode) => void;
  onAcceptInvite?: (roomId: string) => void;
  onJoinRoom?: (roomId: string) => void;
  onOpenSenderProfile?: TimelineRowActionHandlers["onOpenSenderProfile"];
  /** #1494: thread and focused rows read the room's sender device advisories. */
  onOpenSenderDeviceAdvisory?: OpenSenderDeviceAdvisory;
  onStartDirectMessage?: (userId: string, displayLabel: string) => void;
  onUpdateMemberRole?: (
    roomId: string,
    targetUserId: string,
    powerLevel: number
  ) => void;
  onUpdateSpaceMemberRole?: (userId: string, option: SpaceMemberRoleOption) => void;
  onReloadSpaceMemberRoles?: () => void;
  onRecoverySecretPresenceChange: (value: boolean) => void;
  onReply: TimelineRowActionHandlers["onReply"];
  onOpenMatrixTarget?: TimelineRowActionHandlers["onOpenMatrixTarget"];
  onOpenReplyQuote?: TimelineRowActionHandlers["onOpenReplyQuote"];
  onResultSelect: (roomId: string, eventId: string) => void;
  onSubmitRecovery: (event: FormEvent<HTMLFormElement>) => void;
  onAcceptVerification: (flowId: number) => void;
  onBootstrapCrossSigning: () => void;
  onCancelVerification: (flowId: number) => void;
  onConfirmSasVerification: (flowId: number) => void;
  onChooseRoomKeyExportDestination?: () => Promise<string | null>;
  onChooseRoomKeyImportSource?: () => Promise<string | null>;
  onExportRoomKeys: (destinationPath: string, passphrase: string) => void;
  onImportRoomKeys: (sourcePath: string, passphrase: string) => void;
  onBootstrapSecureBackup: (passphrase: string | null, intent: SecureBackupSetupIntent) => void;
  onChangeSecureBackupPassphrase: (oldSecret: string, newPassphrase: string) => void;
  onSaveSecureBackupRecoveryKey?: (revealRequestId: number) => Promise<void>;
  onConfirmSecureBackupRecoveryKeySaved?: (revealRequestId: number) => void | Promise<void>;
  onEnableKeyBackup: () => void;
  onResetIdentity: () => void;
  onCancelIdentityReset: (flowId: number) => void;
  onResolveComposerKeyAction?: ResolveComposerKeyAction;
  onSetAvatar?: (file: File) => void;
  onSetDisplayName?: (displayName: string | null) => void;
  onSubmitIdentityResetOAuth: (flowId: number) => void;
  onSubmitIdentityResetPassword: (flowId: number, password: string) => void;
  onUpdateSettings?: (patch: SettingsPatch) => void;
  onRebuildSearchIndex?: () => void;
  onSetRoomUrlPreviewOverride?: (roomId: string, enabled: boolean) => void;
  onRepairRoomTimeline?: (roomId: string) => void | Promise<void>;
  onRequestHistoryKeys?: (roomId: string, forceAll?: boolean) => void;
  onForceRotateOutboundSession?: (roomId: string) => void | Promise<void>;
  historyExportControls?: HistoryExportControls;
  onLoadAccountManagementCapabilities?: () => void;
  onChangePassword?: (newPassword: string) => void;
  accountNotificationActions?: AccountNotificationActions;
  notificationDeliveryActions?: NotificationDeliveryActions;
  notificationPermission?: NotificationPermission;
  contactSecurityActions?: ContactSecurityActions;
  onDeactivateAccount?: (eraseData: boolean, password: string) => void;
  onSignOutOtherSessions?: (deviceIds: string[], password?: string) => void;
  onSubmitAccountManagementUia?: (flowId: number, password: string) => void;
  onStartCrawlRoom?: (roomId: string) => void;
  onStopCrawlRoom?: (roomId: string) => void;
  onDisplayDensityChange?: (density: DisplayDensity) => void;
  onSetSpaceLocalOverride?: (
    spaceId: string,
    override: SpaceLocalPresentation | null
  ) => void | Promise<unknown>;
  spaceLocalOverrides?: Record<string, SpaceLocalPresentation>;
  onTimelineDiagnosticLogEntry?: (entry: TimelineDiagnosticLogEntry) => void;
  onUpdateRoomSetting?: (roomId: string, change: RoomSettingChange) => void;
  roomAccessPreview?: RoomAccessPreview | null;
  roomHistoryPreview?: RoomAccessPreview | null;
  onSetRoomAccessDraft?: (command: RoomAccessDraftCommand) => void;
  /** #1327: what another surface asked the open Room Info panel to reveal. */
  roomInfoReveal?: RoomInfoRevealRequest | null;
  onRoomInfoRevealHandled?: () => void;
  /** Issue #935: settles, or rejects when Rust refuses the change. */
  onUpdateSpaceJoinRule?: (spaceId: string, joinRule: RoomJoinRule) => Promise<void>;
  onUpdateSpaceTopic?: (spaceId: string, topic: string | null) => Promise<void>;
  /** Issue #1410: suggest (or stop suggesting) a Space child to its members. */
  onSetSpaceChildSuggested?: (spaceId: string, childRoomId: string, suggested: boolean) => void;
  onIgnoreUser?: (userId: string) => void;
  onUnignoreUser?: (userId: string) => void;
  onReportUser?: (userId: string) => void;
  onThreadComposerDocumentChange: (
    roomId: string,
    rootEventId: string,
    document: ComposerDocument
  ) => void;
  onThreadAttachFiles?: (roomId: string, rootEventId: string, files: File[]) => void;
  onThreadClearUploadStaging?: (roomId: string, rootEventId: string) => void;
  onThreadLoadStagedUploadPreview?: (
    roomId: string,
    rootEventId: string,
    stagedId: string,
    variantId: string
  ) => Promise<number[]>;
  onThreadMentionQueryChange?: (
    roomId: string,
    surface: MentionSurface,
    query: string | null
  ) => void;
  onThreadRetryStagedUploadPreparation?: (
    roomId: string,
    rootEventId: string,
    stagedId: string
  ) => void;
  onThreadReplySend: (
    roomId: string,
    rootEventId: string,
    document: ComposerDocument
  ) => void;
  /** #1643: put the open thread's composer into reply mode for `eventId`. */
  onThreadComposerReply?: (roomId: string, rootEventId: string, eventId: string) => void;
  onThreadComposerCancelReply?: (roomId: string, rootEventId: string) => void;
  onThreadScheduleSend?: (
    roomId: string,
    rootEventId: string,
    sendAtMs: number,
    document: ComposerDocument
  ) => void;
  onThreadSelectStagedUploadOutput?: (
    roomId: string,
    rootEventId: string,
    stagedId: string,
    selection: StagedUploadOutputSelection
  ) => void;
  onThreadSendStagedAttachments?: (roomId: string, rootEventId: string) => void;
  onThreadUseOriginalStagedUpload?: (
    roomId: string,
    rootEventId: string,
    stagedId: string
  ) => void;
  onThreadUpdateStagedUploadCaption?: (
    roomId: string,
    rootEventId: string,
    stagedId: string,
    document: ComposerDocument
  ) => void | Promise<void>;
  threadComposerDraftImeKey?: string;
  /** Localized transient notice for the open thread composer (#450). */
  threadComposerNotice?: string | null;
  threadComposerDocumentOverride?: ComposerDocument;
  /** #1644: removes the assistant marker of the open thread's draft. */
  onDismissThreadAssistantDraft?: () => void;
}) {
  const composerSettings =
    snapshot.state.domain.settings?.values.composer ?? DEFAULT_COMPOSER_SETTINGS;
  const mediaDownloads = snapshot.state.ui.timeline.media_downloads ?? NO_MEDIA_DOWNLOADS;
  const timelineStoreContext = useTimelineStoreContext();
  const loadThreadPreview = useStableEvent(onThreadLoadStagedUploadPreview);
  const onRecentEmojisChange = useStableEvent((recent_emojis: string[]) =>
    onUpdateSettings?.({ composer: { ...composerSettings, recent_emojis } })
  );
  const threadTarget = snapshot.state.ui.thread ?? { kind: "closed" as const };
  const threadPreviewRoomId =
    threadTarget.kind === "opening" || threadTarget.kind === "open" ? threadTarget.room_id : null;
  const threadPreviewRootEventId =
    threadTarget.kind === "opening" || threadTarget.kind === "open"
      ? threadTarget.root_event_id
      : null;
  // Issue #972: App recreates every handler it passes on each render. The
  // thread TimelineView and Composer are memoized, so they are handed stable
  // references and only re-render when thread data changes.
  const threadReplyTargetEventId =
    threadTarget.kind === "open" && threadTarget.composer.mode !== "Plain"
      ? threadTarget.composer.mode.Reply.in_reply_to_event_id
      : null;
  // The thread Composer is memoized; keep the mode identity stable per target.
  const threadComposerMode = useMemo<ComposerModeProp>(
    () =>
      threadReplyTargetEventId === null
        ? { kind: "plain" }
        : { kind: "reply", in_reply_to_event_id: threadReplyTargetEventId },
    [threadReplyTargetEventId]
  );
  // #1643: Reply on a thread-pane row targets the open thread's composer. Rows
  // of the open thread always share its room, so another room is a stale row.
  const threadReplyStable = useStableEvent((roomId: string, eventId: string) => {
    if (threadPreviewRoomId === roomId && threadPreviewRootEventId) {
      onThreadComposerReply(roomId, threadPreviewRootEventId, eventId);
    }
  });
  const threadCancelReplyStable = useStableEvent(() => {
    if (threadPreviewRoomId && threadPreviewRootEventId) {
      onThreadComposerCancelReply(threadPreviewRoomId, threadPreviewRootEventId);
    }
  });
  const threadOpenMatrixTargetStable = useStableEvent(
    (...args: Parameters<NonNullable<typeof onOpenMatrixTarget>>) => onOpenMatrixTarget?.(...args)
  );
  const threadOpenReplyQuoteStable = useStableEvent(
    (...args: Parameters<NonNullable<typeof onOpenReplyQuote>>) => onOpenReplyQuote?.(...args)
  );
  const threadOpenSenderProfileStable = useStableEvent(
    (...args: Parameters<NonNullable<typeof onOpenSenderProfile>>) =>
      onOpenSenderProfile?.(...args)
  );
  const threadStartDirectMessageStable = useStableEvent(onStartDirectMessage);
  const threadOpenSenderDeviceAdvisoryStable = useStableEvent(
    onOpenSenderDeviceAdvisory ?? (() => undefined)
  );
  const threadResolveComposerKeyActionStable = useStableEvent(onResolveComposerKeyAction);
  const threadSetLocalUserAliasStable = useStableEvent(onSetLocalUserAlias);
  const threadTimelineDiagnosticLogEntryStable = useStableEvent(
    (...args: Parameters<NonNullable<typeof onTimelineDiagnosticLogEntry>>) =>
      onTimelineDiagnosticLogEntry?.(...args)
  );
  const threadEditMentionQueryChangeStable = useStableEvent(onThreadMentionQueryChange);
  const composerMathModeChangeStable = useStableEvent((enabled: boolean) =>
    onUpdateSettings?.({
      // #1244: math mode is app-scoped, so the patch names its scope; otherwise
      // the closed Settings dialog would stamp it account-scoped and drop it.
      scope: "app",
      composer: { ...composerSettings, math_mode: enabled }
    })
  );
  const dismissThreadAssistantDraftStable = useStableEvent(() =>
    onDismissThreadAssistantDraft?.()
  );
  const threadSendStagedUploadsStable = useStableEvent(() => {
    if (threadPreviewRoomId && threadPreviewRootEventId) {
      onThreadSendStagedAttachments(threadPreviewRoomId, threadPreviewRootEventId);
    }
  });
  const threadDocumentChangeStable = useStableEvent((document: ComposerDocument) => {
    if (threadPreviewRoomId && threadPreviewRootEventId) {
      onThreadComposerDocumentChange(threadPreviewRoomId, threadPreviewRootEventId, document);
    }
  });
  const threadAttachFilesStable = useStableEvent(
    (files: Parameters<typeof onThreadAttachFiles>[2]) => {
      if (threadPreviewRoomId && threadPreviewRootEventId) {
        onThreadAttachFiles(threadPreviewRoomId, threadPreviewRootEventId, files);
      }
    }
  );
  const threadComposerMentionQueryChangeStable = useStableEvent((query: string | null) => {
    if (threadPreviewRoomId) {
      onThreadMentionQueryChange(threadPreviewRoomId, "thread", query);
    }
  });
  const threadScheduleSendStable = useStableEvent(
    (sendAtMs: number, document: ComposerDocument) => {
      if (threadPreviewRoomId && threadPreviewRootEventId) {
        return onThreadScheduleSend?.(
          threadPreviewRoomId,
          threadPreviewRootEventId,
          sendAtMs,
          document
        );
      }
    }
  );
  const threadSendStable = useStableEvent((document: ComposerDocument) => {
    if (threadPreviewRoomId && threadPreviewRootEventId) {
      onThreadReplySend(threadPreviewRoomId, threadPreviewRootEventId, document);
    }
  });
  const threadCurrentUserId = snapshot.state.domain.session.user_id ?? null;
  const threadTimelineKeyValue = useMemo(
    () =>
      threadCurrentUserId && timelineTransport && threadPreviewRoomId && threadPreviewRootEventId
        ? threadTimelineKey(threadCurrentUserId, threadPreviewRoomId, threadPreviewRootEventId)
        : null,
    [threadCurrentUserId, timelineTransport, threadPreviewRoomId, threadPreviewRootEventId]
  );
  const threadComposerReplyQuote = useMemo(
    () =>
      threadReplyTargetEventId === null
        ? null
        : composerReplyQuote(
            timelineStoreContext?.store,
            threadTimelineKeyValue,
            threadReplyTargetEventId
          ),
    [threadReplyTargetEventId, threadTimelineKeyValue, timelineStoreContext?.store]
  );
  useEffect(() => {
    const quote = threadComposerReplyQuote;
    if (
      !quote ||
      !timelineTransport ||
      !threadPreviewRoomId ||
      !replyQuoteHasThumbnail(quote)
    ) {
      return;
    }
    const state =
      snapshot.state.ui.timeline.reply_quote_thumbnails?.[quote.event_id];
    if (
      state?.kind === "ready" ||
      state?.kind === "pending" ||
      state?.kind === "failed"
    ) {
      return;
    }
    void timelineTransport
      .requestReplyQuoteThumbnail?.(
        threadPreviewRoomId,
        quote.event_id,
        threadTimelineKeyValue ?? undefined
      )
      .catch(() => undefined);
  }, [
    snapshot.state.ui.timeline.reply_quote_thumbnails,
    threadComposerReplyQuote,
    threadPreviewRoomId,
    threadTimelineKeyValue,
    timelineTransport
  ]);
  const threadPreviewLoader = useMemo(() => {
    return (stagedId: string, variantId: string) =>
      threadPreviewRoomId && threadPreviewRootEventId
        ? loadThreadPreview(threadPreviewRoomId, threadPreviewRootEventId, stagedId, variantId)
        : Promise.resolve([]);
  }, [loadThreadPreview, threadPreviewRoomId, threadPreviewRootEventId]);
  const searchHighlightsByEventId = useMemo(
    () =>
      Object.fromEntries(
        searchResults
          .filter((result) => result.match_field === "messageBody")
          .map((result) => [
            result.event_id,
            { snippet: result.snippet, ranges: result.highlights }
          ])
      ),
    [searchResults]
  );

  if (mode === "closed") {
    return <aside className="thread-pane" aria-label={t("panel.context")} />;
  }

  if (mode === "recovery") {
    return (
      <aside className="thread-pane" aria-label={t("panel.context")}>
        <PanelHeader title={t("panel.recovery")} onClose={onClosePanel} showClose={false} />
        <RecoveryPanel
          isBusy={isRecoveryBusy}
          secretFilled={recoverySecretFilled}
          secretInputRef={recoverySecretInputRef}
          snapshot={snapshot}
          onSecretPresenceChange={onRecoverySecretPresenceChange}
          onSubmit={onSubmitRecovery}
        />
      </aside>
    );
  }

  if (mode === "userSettings" || mode === "keyboardSettings") {
    return (
      <ModalDialog
        title={t(settingsScope === "app" ? "settings.appSettings" : "settings.accountSettings")}
        className="user-settings-modal"
        headerContent={settingsScope === "account" ? (
          <AccountTabStrip
            tabs={accountTabs?.tabs ?? []}
            selectedTabId={selectedAccountTabId ?? accountTabs?.selectedTabId ?? null}
            onSelect={onSelectAccountTab}
            onAdd={onAddAccountTab}
            onRemove={onRemoveSignedOutAccountTab}
            onAccountTabAction={onAccountTabAction}
            showActivity={false}
          />
        ) : null}
        onClose={onClosePanel}
      >
        <UserSettingsPanel
          key={accountSettingsCategory}
          settingsScope={settingsScope}
          onSettingsScopeChange={onSettingsScopeChange}
          initialCategory={mode === "keyboardSettings" ? "keyboard" : settingsScope === "app" ? "appearance" : accountSettingsCategory}
          currentSession={currentSavedSession(snapshot)}
          currentSessionStatus={snapshot.state.domain.current_session_status}
          displayDensity={displayDensity}
          e2eeTrust={snapshot.state.domain.e2ee_trust}
          secureBackupGate={snapshot.state.domain.secure_backup_gate}
          localEncryption={snapshot.state.domain.local_encryption}
          keyboardLabelProfile={shortcutLabelProfileFromLocaleProfile(snapshot.state.domain.locale_profile)}
          platform={snapshot.state.domain.locale_profile.platform}
          catalogLocale={snapshot.state.domain.locale_profile.catalog_locale}
          profile={snapshot.state.domain.profile}
          searchCrawlerState={snapshot.state.domain.search_crawler}
          settings={snapshot.state.domain.settings}
          onAcceptVerification={onAcceptVerification}
          onBootstrapCrossSigning={onBootstrapCrossSigning}
          onCancelVerification={onCancelVerification}
          onConfirmSasVerification={onConfirmSasVerification}
          onChooseRoomKeyExportDestination={onChooseRoomKeyExportDestination}
          onChooseRoomKeyImportSource={onChooseRoomKeyImportSource}
          onSaveSecureBackupRecoveryKey={onSaveSecureBackupRecoveryKey}
          onConfirmSecureBackupRecoveryKeySaved={onConfirmSecureBackupRecoveryKeySaved}
          onExportRoomKeys={onExportRoomKeys}
          onImportRoomKeys={onImportRoomKeys}
          onBootstrapSecureBackup={onBootstrapSecureBackup}
          onChangeSecureBackupPassphrase={onChangeSecureBackupPassphrase}
          onEnableKeyBackup={onEnableKeyBackup}
          onOpenRecovery={onOpenRecovery}
          onRetrieveSessionAccessToken={onRetrieveSessionAccessToken}
          sessionAccessTokenAvailable={sessionAccessTokenAvailable}
          sessionAccessTokenEpoch={snapshot.state.domain.session_epoch ?? 0}
          onProbeLocalEncryption={onProbeLocalEncryption}
          onResetLocalData={onResetLocalData}
          onLogout={onLogout}
          onResetIdentity={onResetIdentity}
          onCancelIdentityReset={onCancelIdentityReset}
          onSetAvatar={onSetAvatar}
          onSetDisplayName={onSetDisplayName}
          onSubmitIdentityResetOAuth={onSubmitIdentityResetOAuth}
          onSubmitIdentityResetPassword={onSubmitIdentityResetPassword}
          onUpdateSettings={onUpdateSettings}
          onRebuildSearchIndex={onRebuildSearchIndex}
          accountManagement={snapshot.state.domain.account_management}
          accountManagementCapabilities={snapshot.state.domain.account_management_capabilities}
          accountManagementUrl={accountManagementUrl}
          onManageAccount={onManageAccount}
          onRefreshCurrentSessionStatus={onRefreshCurrentSessionStatus}
          canRestartSync={canRestartSync}
          onRestartSync={onRestartSync}
          settingsBusy={isRecoveryBusy}
          runtimeAlerts={runtimeAlerts}
          runtimeAlertRetrying={runtimeAlertRetrying}
          onRetryRuntimeAlert={onRetryRuntimeAlert}
          onRetrySecureBackupInspection={onRetrySecureBackupInspection}
          onLoadAccountManagementCapabilities={
            onLoadAccountManagementCapabilities ?? (() => undefined)
          }
          onChangePassword={onChangePassword ?? (() => undefined)}
          accountNotifications={snapshot.state.domain.account_notifications}
          accountNotificationActions={accountNotificationActions}
          notificationDelivery={snapshot.state.domain.notification_delivery}
          notificationDeliveryActions={notificationDeliveryActions}
          notificationPermission={notificationPermission}
          onDeactivateAccount={onDeactivateAccount ?? (() => undefined)}
          onSignOutOtherSessions={onSignOutOtherSessions}
          onSubmitAccountManagementUia={onSubmitAccountManagementUia ?? (() => undefined)}
          onStartCrawlRoom={onStartCrawlRoom}
          onStopCrawlRoom={onStopCrawlRoom}
          onDisplayDensityChange={onDisplayDensityChange}
          rooms={snapshot.state.domain.rooms}
          spaces={snapshot.state.domain.spaces}
        />
      </ModalDialog>
    );
  }

  if (mode === "roomInfo") {
    return (
      <aside className="thread-pane" aria-label={t("panel.context")}>
        <PanelHeader title={t("panel.roomInfo")} onClose={onClosePanel} />
        <RoomInfoPanel
          room={activeRoom}
          roomManagement={snapshot.state.domain.room_management}
          roomNotificationSettings={
            activeRoom ? snapshot.state.domain.room_notification_settings[activeRoom.room_id] : undefined
          }
          appSettings={snapshot.state.domain.settings}
          linkPreviewSettings={snapshot.state.domain.link_preview_settings}
          spaces={snapshot.state.domain.spaces}
          access={
            activeRoom ? sidebarRoomAccess(snapshot.sidebar, activeRoom.room_id) : null
          }
          onInvitePeople={
            activeRoom
              ? () =>
                  onInviteUser(
                    activeRoom.room_id,
                    t("dialog.invitePeopleTitle", { name: roomDisplayLabel(activeRoom) })
                  )
              : undefined
          }
          onOpenFiles={
            activeRoom
              ? () => onOpenFiles({ kind: "room", room_id: activeRoom.room_id })
              : undefined
          }
          onSetRoomNotificationMode={onSetRoomNotificationMode}
          onUpdateRoomSetting={onUpdateRoomSetting}
          accessPreview={roomAccessPreview}
          historyPreview={roomHistoryPreview}
          onSetAccessDraft={onSetRoomAccessDraft}
          revealSetting={roomInfoReveal}
          onRevealSettingHandled={onRoomInfoRevealHandled}
          inviteHistoryPolicy={
            snapshot.state.domain.invite_workflow?.query.room_id === activeRoom?.room_id
              ? snapshot.state.domain.invite_workflow?.history_policy ?? null
              : null
          }
          onOpenRecovery={
            snapshot.state.domain.invite_workflow?.query.room_id === activeRoom?.room_id
              ? onOpenRecovery
              : undefined
          }
          onReturnToInvite={
            snapshot.state.domain.invite_workflow?.query.room_id === activeRoom?.room_id
              ? onReturnToInvite
              : undefined
          }
          onSetRoomUrlPreviewOverride={(roomId, enabled) => {
            void onSetRoomUrlPreviewOverride(roomId, enabled);
          }}
          onRepairRoomTimeline={onRepairRoomTimeline}
          onForceRotateOutboundSession={onForceRotateOutboundSession}
          onRequestHistoryKeys={onRequestHistoryKeys}
          historyExport={snapshot.state.ui.history_export}
          historyExportControls={historyExportControls}
          onOpenPeople={() => {
            void _onOpenPeople?.();
          }}
        />
      </aside>
    );
  }

  if (mode === "people" || mode === "profile") {
    const roomOrSpace = roomOrSpaceForPeoplePanelScope(
      peoplePanelScope,
      activeRoom,
      activeSpace,
      snapshot.state.domain.rooms,
      snapshot.state.domain.spaces
    );
    const childRoomLabels = new Map<string, string>();
    for (const room of snapshot.state.domain.rooms) {
      const label = [roomDisplayLabel(room), room.display_name]
        .map((value) => value.trim())
        .find((value) => value.length > 0 && value !== room.room_id);
      if (label) {
        childRoomLabels.set(room.room_id, label);
      }
    }
    return (
      <aside className="thread-pane" aria-label={t("panel.context")}>
        {mode === "profile" && selectedProfileUserId ? (
          <ProfilePanel
            userId={selectedProfileUserId}
            currentUserId={snapshot.state.domain.session.user_id ?? null}
            ignoredUserIds={snapshot.state.domain.profile.ignored_user_ids}
            roomOrSpace={roomOrSpace}
            roomManagement={snapshot.state.domain.room_management}
            profileUsers={snapshot.state.domain.profile.users}
            contactSecurity={snapshot.state.domain.contact_security}
            verification={snapshot.state.domain.e2ee_trust.verification}
            contactSecurityActions={contactSecurityActions}
            onBack={onBackToPeople ?? onClosePanel}
            onClose={onClosePanel}
            onIgnoreUser={onIgnoreUser}
            onModerateMember={onModerateMember}
            onReportUser={onReportUser}
            onRequestAvatarThumbnail={onRequestMemberAvatarThumbnail}
            onStartDirectMessage={onStartDirectMessage}
            startDirectMessagePending={
              snapshot.state.ui.basic_operation.kind === "startingDirectMessage" &&
              snapshot.state.ui.basic_operation.user_id === selectedProfileUserId
            }
            onSetLocalUserAlias={onSetLocalUserAlias}
            onUnignoreUser={onUnignoreUser}
            onUpdateMemberRole={onUpdateMemberRole}
          />
        ) : mode === "people" && peoplePanelScope?.kind === "space" ? (
          <SpaceMembersPanel
            state={snapshot.state.domain.space_members}
            inviteOperation={snapshot.state.domain.invite_workflow?.operation}
            canInvite={canInviteToSpace}
            spaceName={roomOrSpace && "space_id" in roomOrSpace ? roomOrSpace.display_name : undefined}
            startInInviteMode={startSpaceMembersInInviteMode}
            onClose={onClosePanel}
            profileUsers={snapshot.state.domain.profile.users}
            onRequestAvatarThumbnail={onRequestMemberAvatarThumbnail}
            childRoomLabels={childRoomLabels}
            onInviteUser={onInviteUserToSpace}
            onInviteSearchCandidate={onInviteSearchCandidateToSpace}
            onSearchInviteTargets={onSearchSpaceInviteTargets}
            onResetInviteSearch={onResetSpaceInviteSearch}
            onCancelInvite={onCancelInvite}
            onUpdateRole={onUpdateSpaceMemberRole}
            onReloadRoles={onReloadSpaceMemberRoles}
            canCancelInvite={canCancelInvite}
            onOpenProfile={onOpenProfile ?? (() => undefined)}
            onOpenContextMenu={onOpenContextMenu}
            onDiagnostic={onDiagnostic}
            inviteAvailabilityReason={spaceInviteAvailabilityReason}
            cancelAvailabilityReason={cancelAvailabilityReason}
            cancelInviteFailure={cancelInviteFailure}
            roleUpdateFailure={roleUpdateFailure}
          />
        ) : (
          <PeoplePanel
            currentUserId={snapshot.state.domain.session.user_id ?? null}
            roomOrSpace={roomOrSpace}
            roomManagement={snapshot.state.domain.room_management}
            onOpenProfile={onOpenProfile ?? (() => undefined)}
            onClose={onClosePanel}
            onInvitePeople={
              roomOrSpace
                ? () =>
                    onInviteUser(
                      "room_id" in roomOrSpace ? roomOrSpace.room_id : roomOrSpace.space_id,
                      t("dialog.invitePeopleTitle", {
                        name:
                          "display_label" in roomOrSpace
                            ? roomDisplayLabel(roomOrSpace)
                            : roomOrSpace.display_name
                      })
                    )
                : undefined
            }
            onResolveKnockRequest={onResolveKnockRequest}
            onStartDirectMessage={onStartDirectMessage}
          />
        )}
      </aside>
    );
  }

  if (mode === "spaceInfo") {
    return (
      <aside className="thread-pane" aria-label={t("panel.context")}>
        <PanelHeader title={t("panel.spaceInfo")} onClose={onClosePanel} />
        <SpaceInfoPanel
          fallbackName={activeSpaceName}
          localIcon={activeSpace ? spaceLocalOverrides[activeSpace.space_id]?.icon ?? "" : ""}
          localName={activeSpace ? spaceLocalOverrides[activeSpace.space_id]?.name ?? "" : ""}
          roomManagement={snapshot.state.domain.room_management}
          rooms={snapshot.state.domain.rooms}
          roomNotificationSettings={snapshot.state.domain.room_notification_settings}
          space={activeSpace}
          historyExport={snapshot.state.ui.history_export}
          historyExportControls={historyExportControls}
          spaceChildren={
            activeSpace &&
            snapshot.state.domain.space_children.selected_space_id === activeSpace.space_id
              ? snapshot.state.domain.space_children.children
              : []
          }
          canEditSuggested={
            activeSpace !== null &&
            snapshot.state.domain.space_children.selected_space_id === activeSpace.space_id &&
            snapshot.state.domain.space_children.can_edit_suggested === true
          }
          suggestedEdit={snapshot.state.domain.space_children.suggested_edit}
          onSetChildSuggested={
            activeSpace && onSetSpaceChildSuggested
              ? (childRoomId, suggested) =>
                  onSetSpaceChildSuggested(activeSpace.space_id, childRoomId, suggested)
              : undefined
          }
          onAcceptInvite={onAcceptInvite}
          onJoinRoom={onJoinRoom}
          onInvitePeople={
            activeSpace
              ? () => onOpenSpaceMembers?.(true)
              : undefined
          }
          onOpenFiles={
            activeSpace
              ? () => onOpenFiles({ kind: "space", space_id: activeSpace.space_id })
              : undefined
          }
          onOpenMembers={
            activeSpace
              ? onOpenSpaceMembers
              : undefined
          }
          onSetLocalPresentation={
            activeSpace
              ? (override) => onSetSpaceLocalOverride(activeSpace.space_id, override)
              : undefined
          }
          onUpdateJoinRule={activeSpace ? onUpdateSpaceJoinRule : undefined}
          onUpdateTopic={activeSpace ? onUpdateSpaceTopic : undefined}
        />
      </aside>
    );
  }

  if (mode === "document") {
    return (
      <aside className="thread-pane" aria-label={t("panel.context")}>
        <PanelHeader title={markdownDocument?.filename ?? ""} onClose={onClosePanel} />
        {markdownDocument ? (
          <MarkdownDocumentPanel
            document={markdownDocument}
            onCopyText={(text) => void writeClipboardText(text).catch(() => undefined)}
            onReplyToBlock={composerReadOnly ? undefined : onReplyToMarkdownDocumentBlock}
          />
        ) : null}
      </aside>
    );
  }

  if (mode === "documentDiff") {
    return (
      <aside className="thread-pane" aria-label={t("panel.context")}>
        <PanelHeader title={markdownDocumentDiff?.filename ?? ""} onClose={onClosePanel} />
        {markdownDocumentDiff ? (
          <MarkdownDocumentDiffPanel
            request={markdownDocumentDiff}
            mediaDownloads={mediaDownloads}
            onDownloadMedia={
              timelineTransport
                ? (roomId, eventId) => timelineTransport.downloadMedia(roomId, eventId)
                : undefined
            }
            onReadMediaMarkdownDiff={timelineTransport?.readMediaMarkdownDiff}
          />
        ) : null}
      </aside>
    );
  }

  if (mode === "files") {
    return (
      <aside className="thread-pane" aria-label={t("panel.context")}>
        <PanelHeader title={t("files.title")} onClose={onClosePanel} />
        <FilesView
          filesView={snapshot.state.ui.files_view}
          onChangeFilterSort={onRefreshFilesView}
        />
      </aside>
    );
  }

  if (mode === "pinned") {
    const pinnedRoomId = activeRoom?.room_id ?? snapshot.state.ui.timeline.room_id;
    const pinnedEvents = pinnedRoomId
      ? snapshot.state.domain.room_interactions[pinnedRoomId]?.pinned_events ?? []
      : [];
    return (
      <aside className="thread-pane" aria-label={t("panel.context")}>
        <PanelHeader title={t("timeline.pinnedMessages")} onClose={onClosePanel} />
        {pinnedRoomId && pinnedEvents.length > 0 ? (
          <PinnedEventsList
            roomId={pinnedRoomId}
            pinnedEvents={pinnedEvents}
            profileUsers={snapshot.state.domain.profile.users}
            canWrite={!composerReadOnly}
            onOpen={onOpenPinnedEvent}
            onUnpin={onUnpinPinnedEvent}
          />
        ) : (
          <p className="panel-empty-state">{t("timeline.pinnedMessagesEmpty")}</p>
        )}
      </aside>
    );
  }

  if (mode === "threads") {
    return (
      <aside className="thread-pane" aria-label={t("panel.context")}>
        <PanelHeader title={t("threads.title")} onClose={onClosePanel} />
        <ThreadsListView
          threadsList={snapshot.state.ui.threads_list}
          scope={threadsListScope}
          onClose={onClosePanel}
          onOpenThread={onOpenThread}
          onPaginate={onPaginateThreadsList}
        />
      </aside>
    );
  }

  if (mode === "savedMessages") {
    return (
      <aside className="thread-pane" aria-label={t("panel.context")}>
        <PanelHeader title={t("savedMessages.title")} onClose={onClosePanel} />
        <SavedMessagesView
          savedMessages={snapshot.state.domain.saved_messages}
          rooms={snapshot.state.domain.rooms}
          onRefresh={onRefreshSavedMessages}
          onJumpToMessage={onOpenSavedMessage}
          onUnsave={onUnsaveMessage}
        />
      </aside>
    );
  }

  if (mode === "scheduledMessages") {
    const scheduledSends =
      snapshot.state.ui.scheduled_sends_list.kind === "open"
        ? snapshot.state.ui.scheduled_sends_list
        : null;
    const scheduledItems = scheduledSends?.items ?? [];
    return (
      <aside className="thread-pane" aria-label={t("panel.context")}>
        <PanelHeader title={t("scheduled.title")} onClose={onClosePanel} />
        {composerReadOnly
          ? // #1983: this panel edits a pending send, so it is locked by the same
            // admission as the composer and says why. The selected-room pane does
            // not repeat it: its composer notice sits beside the same list.
            (secureBackupNotice ?? (
              <div className="composer-read-only-notice" role="status">
                {t("composer.sendBlockedSecureBackup")}
              </div>
            ))
          : null}
        {scheduledItems.length === 0 ? (
          <p className="panel-empty-state">{t("scheduled.panelEmpty")}</p>
        ) : (
          <ScheduledMessagesList
            items={scheduledItems}
            onCancel={onCancelScheduledSend}
            onReschedule={onRescheduleScheduledSend}
            canEdit={!composerReadOnly}
            // #1903: the editor's math switch reads the app-scoped setting; a
            // mount without it falls back to "on" with a no-op handler.
            mathModeEnabled={composerSettings.math_mode}
            onMathModeChange={composerMathModeChangeStable}
            notice={scheduledSendNotice}
            renderItemMeta={(item) => {
              const destination = snapshot.state.domain.rooms.find(
                (room) => room.room_id === item.room_id
              );
              return (
                <span className="scheduled-message-context">
                  {/* Remote/user text: direction is isolated per the i18n
                      contract, and the name may be long or an address
                      fallback. */}
                  <span className="scheduled-message-room" dir="auto">
                    {destination ? roomDisplayLabel(destination) : item.room_id}
                  </span>
                  {item.thread_root_event_id ? (
                    <>
                      <span className="scheduled-message-separator" aria-hidden="true">
                        ·
                      </span>
                      <span className="scheduled-message-thread">
                        {t("scheduled.threadReply")}
                      </span>
                    </>
                  ) : null}
                </span>
              );
            }}
          />
        )}
      </aside>
    );
  }

  if (mode === "search" || mode === "focusedContext") {
    const focusedContext = snapshot.state.ui.focused_context;
    const currentUserId = snapshot.state.domain.session.user_id ?? null;
    const focusedTimelineKeyValue =
      currentUserId &&
      timelineTransport &&
      (focusedContext.kind === "opening" || focusedContext.kind === "open")
        ? focusedTimelineKey(currentUserId, focusedContext.room_id, focusedContext.event_id)
        : null;
    const focusedRoomId =
      focusedContext.kind === "opening" || focusedContext.kind === "open"
        ? focusedContext.room_id
        : null;
    // #1465: a Search navigation renders its target in the main pane, which
    // owns the focused build's projection. Search mode must not mount a second
    // focused TimelineView for that same key; the explicit focused-context
    // surface keeps rendering it.
    const navigation = snapshot.state.ui.navigation;
    const focusedContextOwnedByMainPane =
      (focusedContext.kind === "opening" || focusedContext.kind === "open") &&
      (navigation.main_timeline_anchor?.event_id === focusedContext.event_id ||
        navigation.event_navigation.kind === "opening");
    const focusedTimelineTransport =
      mode === "search" && focusedContextOwnedByMainPane ? null : timelineTransport;
    const focusedPinnedEventIds = pinnedEventsForRoom(snapshot, focusedRoomId).map(
      (event) => event.event_id
    );
    const focusedSavedEventIds = savedEventIdsForRoom(snapshot, focusedRoomId);
    const focusedEditMentionCandidates = selectMentionCandidates(
      { snapshot },
      focusedRoomId,
      "edit"
    );
    const focusedEditMentionCandidateTarget = snapshot.state.domain.mention_candidates.targets.find(
      (target) => target.room_id === focusedRoomId && target.surface === "edit"
    );
    const focusedEditMentionCandidatesLoading =
      focusedEditMentionCandidateTarget?.completeness === "loading" ||
      focusedEditMentionCandidateTarget?.completeness === "partial";

    return (
      <aside
        className={mode === "search" ? "thread-pane search-panel" : "thread-pane"}
        aria-label={t("panel.context")}
      >
        <PanelHeader
          title={mode === "search" ? t("panel.search") : t("panel.focusedContext")}
          onClose={onClosePanel}
        />
        {focusedTimelineKeyValue && focusedRoomId && focusedTimelineTransport ? (
          <section className="focused-context-panel" aria-label={t("panel.focusedContext")}>
            {mode === "search" ? (
              <div className="search-results-header">
                <span>{t("panel.focusedContext")}</span>
              </div>
            ) : null}
            <TimelineView
              touchpadScrollResampling={touchpadScrollResamplingEnabled(snapshot.state.domain.locale_profile?.platform, navigator.userAgent)}
              canWrite={!composerReadOnly}
              roomId={focusedRoomId}
              onRequestHistoryKeys={onRequestHistoryKeys}
              historyKeyRecovery={snapshot.state.domain.room_management.history_keys?.[focusedRoomId]}
              timelineKey={focusedTimelineKeyValue}
              accountTabId={selectedAccountTabId ?? undefined}
              transport={focusedTimelineTransport}
              suppressPaginationUi={true}
              senderDeviceAdvisoryUserIds={
                snapshot.state.domain.sender_device_advisories.rooms[focusedRoomId]
              }
              onOpenSenderDeviceAdvisory={
                onOpenSenderDeviceAdvisory ? threadOpenSenderDeviceAdvisoryStable : undefined
              }
              onReply={onReply}
              onOpenMatrixTarget={onOpenMatrixTarget}
              onOpenReplyQuote={onOpenReplyQuote}
              resolveComposerKeyAction={onResolveComposerKeyAction}
              liveSignals={snapshot.state.domain.live_signals}
              profileUsers={snapshot.state.domain.profile.users}
              ownAvatar={snapshot.state.domain.profile.own.avatar}
              pinnedEventIds={focusedPinnedEventIds}
              savedEventIds={focusedSavedEventIds}
              forwardDestinations={forwardDestinationsFromSnapshot(snapshot)}
              onSetLocalUserAlias={onSetLocalUserAlias}
              codeBlockWrap={snapshot.state.domain.settings.values.display.code_block_wrap}
              density={snapshot.state.domain.settings.values.appearance.density}
              recentEmojis={composerSettings.recent_emojis}
              onRecentEmojisChange={onRecentEmojisChange}
              mathModeEnabled={composerSettings.math_mode}
              onMathModeChange={composerMathModeChangeStable}
              searchHighlightsByEventId={searchHighlightsByEventId}
              mediaDownloads={mediaDownloads}
              replyQuoteThumbnails={
                snapshot.state.ui.timeline.reply_quote_thumbnails ?? {}
              }
              editMentionCandidates={focusedEditMentionCandidates}
              editMentionCandidatesLoading={focusedEditMentionCandidatesLoading}
              onMentionQueryChange={onThreadMentionQueryChange}
            />
          </section>
        ) : null}
        {mode === "search" ? (
          <SearchResults
            indexingPending={searchIndexingPending}
            pending={searchPending}
            tooShortMinChars={searchTooShortMinChars}
            query={searchQuery}
            results={searchResults}
            rooms={snapshot.state.domain.rooms}
            onResultSelect={onResultSelect}
          />
        ) : null}
      </aside>
    );
  }

  const threadState = snapshot.state.ui.thread;
  if (threadState.kind === "failed") {
    // #1473: a failed open stays visible with Retry/Close instead of closing silently.
    const rootWithheld =
      threadState.failure_kind === "forbidden" || threadState.failure_kind === "notFound";
    return (
      <aside className="thread-pane" aria-label={t("panel.context")}>
        <PanelHeader title={t("panel.thread")} onClose={onCloseThread} />
        <section className="thread-scroll thread-timeline-panel">
          <div className="thread-root-placeholder" role="alert">
            <p>{t(rootWithheld ? "timeline.threadRootNotVisible" : "timeline.threadLoadFailed")}</p>
            <button
              type="button"
              onClick={() =>
                onOpenThread(threadState.room_id, threadState.root_event_id, threadState.intent)
              }
            >
              {t("timeline.threadRetry")}
            </button>
          </div>
        </section>
      </aside>
    );
  }
  if (threadState.kind !== "opening" && threadState.kind !== "open") {
    return <aside className="thread-pane" aria-label={t("panel.context")} />;
  }

  const currentUserId = snapshot.state.domain.session.user_id ?? null;
  const threadRoomId = threadState.room_id;
  const rootEventId = threadState.root_event_id;
  const threadComposer = threadState.kind === "open" ? threadState.composer : undefined;
  const threadDocument =
    threadComposerDocumentOverride ??
    threadComposer?.document ??
    documentFromText(threadComposer?.draft ?? "");
  const threadSendPending = Boolean(threadComposer?.pending_transaction_id);
  const threadStagedUploads = threadState.kind === "open" ? threadState.staged_uploads ?? [] : [];
  const threadMentionCandidates = selectMentionCandidates(
    { snapshot },
    threadRoomId ?? null,
    "thread"
  );
  const threadMentionCandidateTarget = snapshot.state.domain.mention_candidates.targets.find(
    (target) => target.room_id === threadRoomId && target.surface === "thread"
  );
  const threadMentionCandidatesLoading =
    threadMentionCandidateTarget?.completeness === "loading" ||
    threadMentionCandidateTarget?.completeness === "partial";
  const threadEditMentionCandidates = selectMentionCandidates(
    { snapshot },
    threadRoomId ?? null,
    "edit"
  );
  const threadEditMentionCandidateTarget = snapshot.state.domain.mention_candidates.targets.find(
    (target) => target.room_id === threadRoomId && target.surface === "edit"
  );
  const threadEditMentionCandidatesLoading =
    threadEditMentionCandidateTarget?.completeness === "loading" ||
    threadEditMentionCandidateTarget?.completeness === "partial";
  const fixtureThreadSnapshot = snapshot.thread;
  const browserThreadSnapshot =
    !timelineTransport &&
    fixtureThreadSnapshot &&
    fixtureThreadSnapshot.room_id === threadRoomId &&
    fixtureThreadSnapshot.root_event_id === rootEventId
      ? fixtureThreadSnapshot
      : null;
  const threadPinnedEventIds = pinnedEventIdsForRoom(snapshot, threadRoomId);
  const threadSavedEventIds = savedEventIdsForRoom(snapshot, threadRoomId);

  return (
    <aside className="thread-pane" aria-label={t("panel.context")}>
      <PanelHeader title={t("panel.thread")} onClose={onCloseThread} />
      <section className="thread-scroll thread-timeline-panel" aria-busy={threadState.kind === "opening"}>
        {threadState.kind === "opening" && threadTimelineKeyValue && timelineTransport ? (
          <div className="thread-root-placeholder" role="status">{t("timeline.openingThread")}</div>
        ) : null}
        {threadTimelineKeyValue && threadRoomId && timelineTransport ? (
          <TimelineView
            touchpadScrollResampling={touchpadScrollResamplingEnabled(snapshot.state.domain.locale_profile?.platform, navigator.userAgent)}
            key={`${threadRoomId}:${rootEventId}`}
            canWrite={!composerReadOnly}
            accountTabId={selectedAccountTabId ?? undefined}
            presentationContext="thread"
            roomId={threadRoomId}
            onRequestHistoryKeys={onRequestHistoryKeys}
            historyKeyRecovery={snapshot.state.domain.room_management.history_keys?.[threadRoomId]}
            timelineKey={threadTimelineKeyValue}
            transport={timelineTransport}
            onReply={threadReplyStable}
            onOpenContextMenu={onOpenContextMenu}
            currentUserId={currentUserId ?? undefined}
            ignoredUserIds={snapshot.state.domain.profile.ignored_user_ids}
            onOpenMatrixTarget={onOpenMatrixTarget ? threadOpenMatrixTargetStable : undefined}
            onOpenReplyQuote={
              onOpenReplyQuote ? threadOpenReplyQuoteStable : undefined
            }
            onOpenSenderProfile={onOpenSenderProfile ? threadOpenSenderProfileStable : undefined}
            senderDeviceAdvisoryUserIds={
              snapshot.state.domain.sender_device_advisories.rooms[threadRoomId]
            }
            onOpenSenderDeviceAdvisory={
              onOpenSenderDeviceAdvisory ? threadOpenSenderDeviceAdvisoryStable : undefined
            }
            onStartDirectMessage={threadStartDirectMessageStable}
            onOpenThread={ignoreOpenThread}
            resolveComposerKeyAction={threadResolveComposerKeyActionStable}
            liveSignals={snapshot.state.domain.live_signals}
            profileUsers={snapshot.state.domain.profile.users}
            ownAvatar={snapshot.state.domain.profile.own.avatar}
            pinnedEventIds={threadPinnedEventIds}
            savedEventIds={threadSavedEventIds}
            forwardDestinations={forwardDestinationsFromSnapshot(snapshot)}
            onSetLocalUserAlias={threadSetLocalUserAliasStable}
            automaticBackfillEligible={
              threadState.intent === "existingThread" ||
              (typeof threadState.intent === "object" && "pinnedReply" in threadState.intent)
            }
            initialTargetEventId={
              typeof threadState.intent === "object" && "pinnedReply" in threadState.intent
                ? threadState.intent.pinnedReply.event_id
                : null
            }
            codeBlockWrap={snapshot.state.domain.settings.values.display.code_block_wrap}
            density={snapshot.state.domain.settings.values.appearance.density}
            recentEmojis={composerSettings.recent_emojis}
            onRecentEmojisChange={onRecentEmojisChange}
            mathModeEnabled={composerSettings.math_mode}
            onMathModeChange={composerMathModeChangeStable}
            searchHighlightsByEventId={searchHighlightsByEventId}
            mediaDownloads={mediaDownloads}
            replyQuoteThumbnails={
              snapshot.state.ui.timeline.reply_quote_thumbnails ?? {}
            }
            editMentionCandidates={threadEditMentionCandidates}
            editMentionCandidatesLoading={threadEditMentionCandidatesLoading}
            onMentionQueryChange={threadEditMentionQueryChangeStable}
            onDiagnosticLogEntry={
              onTimelineDiagnosticLogEntry ? threadTimelineDiagnosticLogEntryStable : undefined
            }
          />
        ) : browserThreadSnapshot ? (
          <div className="message-fixture-list thread-fixture-list">
            {browserThreadSnapshot.replies.map((reply) => (
              <MessageArticle
                key={reply.event_id}
                message={threadReplyToTimelineMessage(reply)}
                highlights={
                  searchHighlightsByEventId[reply.event_id]?.snippet === reply.body
                    ? searchHighlightsByEventId[reply.event_id]?.ranges ?? []
                    : []
                }
                currentUserId={currentUserId}
                onOpenThread={() => undefined}
                onRedactMessage={() => undefined}
                profileUsers={snapshot.state.domain.profile.users}
                isIgnored={snapshot.state.domain.profile.ignored_user_ids.includes(reply.sender)}
              />
            ))}
          </div>
        ) : (
          <div className="thread-root-placeholder">{t("timeline.openingThread")}</div>
        )}
      </section>
      {threadStagedUploads.length > 0 && threadRoomId && rootEventId ? (
        <UploadStagingDialog
          items={threadStagedUploads}
          onClear={() => onThreadClearUploadStaging(threadRoomId, rootEventId)}
          onUpdateCaption={(stagedId, document) =>
            onThreadUpdateStagedUploadCaption(
              threadRoomId,
              rootEventId,
              stagedId,
              document
            )
          }
          onSendAttachments={() =>
            onThreadSendStagedAttachments(threadRoomId, rootEventId)
          }
          onSelectOutput={(stagedId, selection) =>
            onThreadSelectStagedUploadOutput(
              threadRoomId,
              rootEventId,
              stagedId,
              selection
            )
          }
          onRetryPreparation={(stagedId) =>
            onThreadRetryStagedUploadPreparation(threadRoomId, rootEventId, stagedId)
          }
          onUseOriginal={(stagedId) =>
            onThreadUseOriginalStagedUpload(threadRoomId, rootEventId, stagedId)
          }
          loadPreview={threadPreviewLoader}
          surface="thread"
          canEdit={!composerReadOnly}
          resolveComposerKeyAction={onResolveComposerKeyAction}
          mentionCandidates={threadMentionCandidates}
          mentionCandidatesLoading={threadMentionCandidatesLoading}
          onMentionQueryChange={(query) => {
            if (threadRoomId) onThreadMentionQueryChange(threadRoomId, "thread", query);
          }}
          mathModeEnabled={composerSettings.math_mode}
          recentEmojis={composerSettings.recent_emojis}
          onMathModeChange={composerMathModeChangeStable}
          onRecentEmojisChange={onRecentEmojisChange}
          roomName={t("panel.thread")}
        />
      ) : null}
      {composerReadOnly
        ? (secureBackupNotice ?? (
            <div className="composer-read-only-notice" role="status">
              {t("composer.sendBlockedSecureBackup")}
            </div>
          ))
        : null}
      <ThreadComposer
        sendingAccount={sendingAccount}
        composerMode={threadComposerMode}
        replyQuote={threadComposerReplyQuote}
        replyQuoteThumbnail={
          threadComposerReplyQuote
            ? snapshot.state.ui.timeline.reply_quote_thumbnails?.[
                threadComposerReplyQuote.event_id
              ]
            : undefined
        }
        onCancelReply={threadCancelReplyStable}
        stagedUploadsReady={uploadStagingItemsAreSendable(threadStagedUploads)}
        onSendStagedUploads={threadSendStagedUploadsStable}
        notice={threadComposerNotice}
        scheduledSendPersistenceFailed={hasScheduledSendPersistenceFailure(
          snapshot.state.ui.errors
        )}
        document={threadDocument}
        draftKey={
          threadComposerDraftImeKey ??
          `${threadRoomId ?? "no-room"}\u0000${rootEventId ?? "no-root"}\u00000`
        }
        isSending={threadSendPending}
        assistantDraft={threadComposer?.assistant_draft ?? null}
        onDismissAssistantDraft={dismissThreadAssistantDraftStable}
        hasStagedUploads={threadStagedUploads.length > 0}
        mathModeEnabled={composerSettings.math_mode}
        codeBlockWrap={snapshot.state.domain.settings.values.display.code_block_wrap}
        roomId={threadRoomId}
        recentEmojis={composerSettings.recent_emojis}
        onMathModeChange={composerMathModeChangeStable}
        onRecentEmojisChange={onRecentEmojisChange}
        mentionCandidates={threadMentionCandidates}
        mentionCandidatesLoading={threadMentionCandidatesLoading}
        resolveComposerKeyAction={threadResolveComposerKeyActionStable}
        canEdit={
          !composerReadOnly &&
          threadState.kind === "open" &&
          Boolean(threadRoomId && rootEventId && threadComposer)
        }
        onDocumentChange={threadDocumentChangeStable}
        onAttachFiles={threadAttachFilesStable}
        onMentionQueryChange={threadComposerMentionQueryChangeStable}
        onOpenMatrixTarget={onOpenMatrixTarget ? threadOpenMatrixTargetStable : undefined}
        onScheduleSend={
          onThreadScheduleSend && threadRoomId && rootEventId ? threadScheduleSendStable : undefined
        }
        onSend={threadSendStable}
        onDiagnosticLogEntry={
          onTimelineDiagnosticLogEntry ? threadTimelineDiagnosticLogEntryStable : undefined
        }
      />
    </aside>
  );
}


export function PanelHeader({
  title,
  onClose,
  showClose = true
}: {
  title: string;
  onClose: () => void;
  showClose?: boolean;
}) {
  return (
    <header className="thread-header">
      <div className="thread-title">{title}</div>
      {showClose ? (
        <Tooltip
          label={t("action.close", { title })}
          placement="below"
          align="end"
        >
          {(tooltipProps) => (
            <button
              className="icon-button"
              type="button"
              aria-label={t("action.close", { title })}
              onClick={onClose}
              {...tooltipProps}
            >
              <X size={ICON_SIZE.panel} />
            </button>
          )}
        </Tooltip>
      ) : null}
    </header>
  );
}
