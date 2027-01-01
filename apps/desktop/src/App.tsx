import { startNativeEditorHistoryBridge } from "./backend/tauri/nativeEditorHistory";
import { runFocusedEditorHistory } from "./domain/editorHistory";
import { HelpDialog } from "./components/HelpDialog";
import { McpApprovalDialog } from "./components/McpApprovalDialog";
import { DesktopUpdates } from "./components/DesktopUpdates";
import { Tooltip } from "./components/Tooltip";
import { ModalDialog, useModalFocusTracking } from "./components/ModalDialog";
import { AddExistingRoomDialog } from "./components/AddExistingRoomDialog";
import {
  type FormEvent,
  type CSSProperties,
  type MouseEvent,
  type PointerEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState
} from "react";

import { api as desktopApi } from "./backend/appRuntime";
import { setRendererSelectedAccountTabId } from "./backend/client";
import { desktopEventPort } from "./backend/desktopEventRuntime";
import { desktopAttentionPortForAccount } from "./backend/desktopAttentionRuntime";
import { openExternalHttpUrl } from "./backend/linkMediaRuntime";
import { isTauriRuntime } from "./backend/runtimeEnvironment";
import { windowDialogPort } from "./backend/windowDialogRuntime";
import { createTauriTimelineTransport } from "./backend/tauriTimelineTransport";
import {
  classifySubmissionFailure,
  createComposerSubmissionControllerRegistry,
  mainSubmissionTarget,
  threadSubmissionTarget,
  type ComposerSubmissionControllerRegistry
} from "./domain/composerSubmission";
import {
  COMPOSER_DRAFT_REVISION_ZERO,
  compareComposerDraftRevisions
} from "./domain/composerDraftRevision";
import {
  createComposerDraftLifecycleRegistry,
  type ComposerDraftLifecycleRegistry,
  type ComposerDraftOperationCapture,
  type ComposerDraftScope
} from "./domain/composerDraftLifecycle";
import {
  createWebviewRecreateRequester,
  parseWebviewRecreateEnded,
  parseWebviewRecreateMenuAction,
  serializeViewportMemory,
  type WebviewRecreateDeferReason,
  type WebviewRecreateHandoff,
  type WebviewRecreateReadiness
} from "./domain/webviewRecreate";
import { webviewRecreateBoot, webviewRecreatePort } from "./backend/tauri/webviewRecreatePort";
import { timelineViewportSessionMemory } from "./components/timeline/TimelineViewportAnchors";
import type {
  AdvisoryDirectMessageSettlement,
  ComposerDocument,
  ComposerDraftRevision,
  CreateRoomAccessPreviewInput,
  OperationFailureKind,
  RoomAccessDraft,
  RoomAccessDraftScope,
  TimelinePaneState
} from "./domain/types";
import {
  documentFromText,
  plainBodyFromDocument
} from "./domain/composerDocument";
import {
  assistantDraftOverlayDecision,
  overlayIsShown,
  type AssistantDraftOverlayDecision
} from "./domain/assistantDraftAdoption";
import type { MatrixPermalinkTarget } from "./domain/matrixPermalink";
import { resolveDirectorySubmission } from "./domain/directorySubmission";
import { requestRemoteGifMedia } from "./domain/remoteGifMedia";
import { serverNameFromMatrixId } from "./domain/matrixPermalink";
import { ActiveLocaleContext, activeLocaleKey } from "./i18n/activeLocaleContext";
import { setActiveLocaleProfile, t, type MessageId } from "./i18n/messages";

export function reconcileComposerSubmissionSnapshot(
  registry: ComposerSubmissionControllerRegistry,
  timeline: TimelinePaneState
): void {
  registry.reconcile(
    timeline.submission_registry.accepted_submission_ids,
    timeline.submission_registry.settled_submission_ids,
    timeline.submission_registry.queued_submission_ids ?? []
  );
}

type InviteActionFailureKind = "invalidInvite" | "forbidden" | "generic";

const WEBVIEW_RECREATE_DEFER_NOTICES: Record<WebviewRecreateDeferReason, MessageId> = {
  draft_persistence_pending: "webviewRecreate.deferredDraft",
  send_in_flight: "webviewRecreate.deferredSend",
  attachment_staging: "webviewRecreate.deferredAttachment",
  not_ready: "webviewRecreate.deferredNotReady"
};

function inviteActionFailureKind(error: unknown): InviteActionFailureKind {
  const message = error instanceof Error ? error.message : String(error);
  if (message.includes("kind: InvalidInvite")) {
    return "invalidInvite";
  }
  if (message.includes("kind: Forbidden")) {
    return "forbidden";
  }
  return "generic";
}

import { ContextMenuSurface } from "./components/ContextMenuSurface";
import {
  SessionVerificationGate,
  secureBackupFailurePresentation,
  secureBackupFocusRecheckDue,
  secureBackupGateFailure,
  secureBackupGateFailureDetail,
  secureBackupRecheckCanHelp
} from "./components/SessionVerificationGate";
import { SecureBackupSendNotice } from "./components/SecureBackupSendNotice";
import {
  type TimelineDiagnosticLogEntry,
  type TimelineDiagnostics,
  type TimelineTransport,
  roomLatestDisplayEventId
} from "./components/TimelineView";
import {
  type CoreEventPayload,
  type TimelineKey,
  focusedTimelineKey,
  isInvalidSendStateRefusal,
  isSecureBackupSendRefusal,
  isUnsupportedSlashCommandRejection,
  noticeMatchesMainComposer,
  noticeMatchesThreadComposer,
  roomTimelineKey,
  threadTimelineKey
} from "./domain/coreEvents";
import {
  applyGlobalResync,
  applyRoomKeyRequestStateChanged,
  applyTimelineEventWithProjectionResultAndRetention,
  createTimelineStore,
  pruneTimelineStore,
  timelineStoreInitialItemsDiagnosticMessage,
  threadTimelineStoreDiagnosticMessage,
  timelineStoreKeyId,
  type TimelineStoreState
} from "./domain/timelineStore";
import { TimelineStoreContext } from "./components/timelineStoreContext";
import {
  MarkdownDocumentDiffOpenerContext,
  MarkdownDocumentOpenerContext,
  type MarkdownDocument,
  type MarkdownDocumentDiffRequest,
  type MarkdownDocumentSource
} from "./components/timeline/MarkdownDocumentContext";
import { mergeDocumentQuoteIntoDraft } from "./components/timeline/markdownDocumentQuote";
import type { MarkdownDocumentBlockDto } from "./backend/linkMediaPort";
import {
  ComposerPreviewRendererContext,
  type RenderComposerPreview
} from "./components/ComposerPreviewPane";
import {
  ImagePacksRuntimeContext,
  type ImagePacksRuntimeContextValue
} from "./components/CustomEmojiImage";
import {
  GifPickerRuntimeContext,
  type GifPickerRuntimeContextValue
} from "./components/GifPickerRuntimeContext";
import { writeClipboardText } from "./components/timeline/TimelineMessageBody";
import { SenderDeviceAdvisoryDialog } from "./components/timeline/SenderDeviceAdvisoryDialog";
import { StartDirectMessageDialog } from "./components/StartDirectMessageDialog";
import { toExternalHttpUrl, webSearchUrl } from "./domain/externalLinks";
import {
  type ContextMenuActionId,
  type ContextMenuItem
} from "./domain/contextMenus";
import { shortcutActionFromMenuPayload } from "./domain/shortcuts";
import { createLatestShortcutHandler, listenForAppShortcuts } from "./app/keyboardShortcuts";
import { effectiveLoginServer } from "./app/loginServer";
import { syncNativeMenuLabels } from "./backend/tauri/nativeMenuLabels";
import {
  accountResetIdentityConfirmation,
  accountSignOutConfirmation,
  signedInAccountLabel,
  targetAccountTab
} from "./components/accountSignOut";
import type { AccountTabAction } from "./components/Shell";
import {
  effectiveRightPanelModeForSnapshot,
  type PeoplePanelScope,
  type RightPanelContextMenuTarget,
  type RightPanelMode,
  rightPanelIntentForContextMenuAction,
  rightPanelModeForEventNavigation,
  rightPanelModeForSearchQuery,
  threadPaneIdentityForActiveRoom
} from "./domain/rightPanel";
import {
  desktopAttentionSummary,
  desktopAttentionWindowTitle
} from "./domain/desktopAttention";
import {
  desktopNotificationActivationPlan,
  type DesktopNotificationActivation
} from "./domain/desktopNotification";
import {
  qaDomDiagnosticTokens,
  qaTimelineDiagnosticTokens,
  qaWindowTitle,
  type QaTimelineDiagnostics
} from "./domain/qaTitle";
import {
  INITIAL_TIMELINE_DIAGNOSTICS,
  qaRendererContextDiagnostics,
  qaRenderedDomDiagnostics,
  qaSecurityDiagnostics,
  timelineDiagnosticsEqual,
  timelineDiagnosticsLogMessage
} from "./app/qaDiagnostics";
import { useAccountTabAvatarDemands } from "./app/useAccountTabAvatarDemands";
import { useDesktopAttentionEffects } from "./app/useDesktopAttentionEffects";
import {
  claimLaunchNotificationRequest,
  useNotificationPermission
} from "./app/useNotificationPermission";
import { useUiLatencyDiagnostics } from "./app/useUiLatencyDiagnostics";
import { useRoomAddressPreview } from "./app/useRoomAddressPreview";
import {
  useCreateRoomAccessPreview,
  useRoomAccessPreview
} from "./app/useRoomAccessPreview";
import {
  createDiagnosticLogBuffer,
  diagnosticReport,
  schemaMismatchDiagnosticEntry,
  type DiagnosticLogSnapshot,
  type RendererContextDiagnostics
} from "./domain/diagnostics";
import { e2eeSendDiagnosticMessage } from "./domain/e2eeSendDiagnostics";
import {
  type QaSendSmokeStatus,
  qaSendCompletionStatusFromCoreEvent,
  qaSendSmokeCanStart,
  qaSendSmokeCompletionStatus,
  qaSendSmokeMessageFromEnv,
  qaSendSmokeTargetDiagnosticTokens,
  qaSendSmokeTargetRoom,
  qaSendSmokeTargetUserIdFromEnv
} from "./domain/qaSendSmoke";
import {
  AVATAR_THUMBNAIL_DOWNLOADS_ENABLED,
  planSnapshotAvatarThumbnailRequests
} from "./domain/avatarThumbnails";
import type {
  AccountTabsSnapshot,
  ActivityMarkReadTarget,
  ActivityTab,
  AttachmentFilter,
  AttachmentScope,
  AttachmentSort,
  ComposerTarget,
  CommandReceipt,
  CreateRoomDefaults,
  CreateRoomRequest,
  DesktopSnapshot,
  DirectoryRoomSummary,
  FilesViewScope,
  InviteScopeSelection,
  InviteWorkflowState,
  StagedUploadOutputSelection,
  ResolveComposerKeyAction,
  RoomModerationAction,
  RoomNotificationMode,
  RoomSettingChange,
  SearchScopeKind,
  SecureBackupSetupIntent,
  DisplayDensity,
  DelegatedAuthMethod,
  HomeSelection,
  SpaceLocalPresentation,
  SettingsPatch,
  SpaceMemberRoleOption,
  ThreadOpenIntent,
  ThreadsListScope,
  ScheduledSendsScope
} from "./domain/types";
import {
  attachmentTransferHasFiles,
  stageAttachmentFiles
} from "./domain/attachmentIngestion";
import { createLatestMutationOperationQueue } from "./domain/latestAsyncResult";
import { createOrderedEventBatcher } from "./domain/orderedEventBatcher";
import { createStateUpdateConsumer } from "./domain/stateUpdateConsumer";
import { createCommandReceiptReconciler } from "./domain/commandWatermark";
import { SNAPSHOT_SCHEMA_VERSION } from "./domain/types";
import { selectJoinedRoomIfPresent } from "./domain/joinedRoomNavigation";
import { createViewportSyncReporter } from "./app/viewportSyncReporter";
import { useLegacyEmojiVocabulary } from "./app/useLegacyEmojiVocabulary";
import {
  LEGACY_NAVIGATION_KEYS,
  LEGACY_PREFERENCE_KEYS,
  LEGACY_SETTINGS_KEYS,
  LEGACY_SETTINGS_KEYS_WITHOUT_RECENT_EMOJIS,
  browserHasLegacyRecentEmojis,
  keysPresentInMigration,
  legacyRecentEmojiFollowUp,
  legacyNavigationImportMatches,
  legacySettingsPatchMatches,
  readBrowserLegacyPreferenceMigration,
  removeBrowserLegacyPreferenceKeys
} from "./app/legacyPreferenceMigration";
import {
  applyAppStoreDelta,
  clearAppStoreSnapshot,
  getAppStoreDeltaStats,
  getAppStoreSnapshot,
  selectSnapshot,
  setAppStoreSnapshot,
  useAppStore
} from "./domain/appStore";
import { X } from "lucide-react";
import { getRecentJsErrors } from "./domain/jsErrorLog";
import { getTimelineTransportStats } from "./domain/timelineTransportStats";

import {
  ICON_SIZE,
  composerModeProp,
  operationFailureLabel,
  roomDisplayLabel,
  roomSpaceLabelsByRoomId,
  syncStatePresentation,
  type ActiveContextMenu,
  type ContextMenuTarget,
  currentSavedSession,
  type PrimaryView
} from "./app/uiShared";
import {
  ActivityPane,
  ExplorePane,
  InvitesPane,
  NoRoomPane,
  TimelinePane
} from "./components/panes";
import { AuthScreen, SlidingSyncCapabilityBlockedScreen } from "./components/auth";
import {
  CreateEntityDialog,
  type CreateRoomAddressConflict,
  type CreateRoomDialogOptions,
  DiagnosticDialog,
  DirectoryPreviewDialog,
  InviteTargetsDialog,
  ReportReasonDialog,
  ResetLocalDataConfirmationDialog,
  LeaveSpaceDialog,
  SuggestedRoomsDialog,
  uploadStagingItemsAreSendable,
  UserIdDialog
} from "./components/dialogs";
import {
  PersistentAccountShell,
  TopBar,
  WorkspaceRail,
  Sidebar,
  composerSendingAccount,
  type RuntimeAlert
} from "./components/Shell";
import { ContextualRightPanel } from "./components/rightPanel";
import type { RoomInfoRevealRequest } from "./components/RoomInfoPanel";
import { AppSettingsDialog } from "./components/UserSettingsPanel";
import type { AccountNotificationActions } from "./components/user-settings/AccountNotificationsSections";
import type { NotificationDeliveryActions } from "./components/user-settings/NotificationDeliverySection";
import type { ContactSecurityActions } from "./components/ContactSecurityDetails";
import type { HistoryExportControls } from "./components/HistoryExportDialog";
import { historyExportLabels } from "./domain/historyExportLabels";
import { UnverifiedOwnSessionsDialog, ownSessionsSignOutRoute } from "./components/ownSessions";
import type { SettingsCategoryId } from "./domain/settingsNavigation";
import type {
  SpaceInviteAvailabilityReason,
  SpaceInviteCancellationAvailabilityReason
} from "./components/SpaceMembersPanel";
import {
  exactRoomSettingsForRoom,
  spaceInviteAvailabilityReasonForSnapshot,
  spaceInviteCancellationAvailabilityReasonForSnapshot
} from "./domain/spaceInviteAvailability";

type ActivityOpenTrigger = "home_rail" | "activity_sidebar" | "initial_home" | "other";
type SpaceMembersOpenTrigger = "sidebar" | "space_info";
type SpaceMemberInviteTrigger = "inline" | "context" | "search";
type SpaceMemberCancelTrigger = "inline";
type SpaceMemberFence = {
  accountOwnerKey: string;
  spaceId: string;
  generation: number;
};
type SpaceMembersLoadDemand = {
  key: string;
  promise: Promise<DesktopSnapshot | null> | null;
};

function spaceMembersFenceForSnapshot(snapshot: DesktopSnapshot | null): SpaceMemberFence | null {
  const account = readyComposerDraftAccountOwner(snapshot);
  const spaceId = snapshot?.state.ui.navigation.active_space_id;
  const members = snapshot?.state.domain.space_members;
  if (!account || !spaceId || !members || members.selected_space_id !== spaceId) {
    return null;
  }
  return {
    accountOwnerKey: composerDraftAccountOwnerKey(account),
    spaceId,
    generation: members.generation
  };
}

function spaceMembersSnapshotMatches(
  snapshot: DesktopSnapshot | null,
  fence: SpaceMemberFence
): boolean {
  const account = readyComposerDraftAccountOwner(snapshot);
  return (
    account !== null &&
    composerDraftAccountOwnerKey(account) === fence.accountOwnerKey &&
    snapshot?.state.ui.navigation.active_space_id === fence.spaceId &&
    snapshot.state.domain.space_members.selected_space_id === fence.spaceId &&
    snapshot.state.domain.space_members.generation === fence.generation
  );
}

function spaceMembersLoadDemandKey(fence: SpaceMemberFence): string {
  return `${fence.accountOwnerKey}\u0000${fence.spaceId}\u0000${fence.generation}`;
}

declare global {
  interface Window {
    __matrixDesktopQaErrorCaptureInstalled?: boolean;
    __matrixDesktopQaLastError?: string;
  }
}

if (
  typeof window !== "undefined" &&
  import.meta.env.VITE_KOUSHI_QA_TITLE === "1" &&
  !window.__matrixDesktopQaErrorCaptureInstalled
) {
  window.__matrixDesktopQaErrorCaptureInstalled = true;
  window.addEventListener("error", (event) => {
    window.__matrixDesktopQaLastError = event.message;
  });
  window.addEventListener("unhandledrejection", (event) => {
    window.__matrixDesktopQaLastError =
      event.reason instanceof Error ? event.reason.message : String(event.reason);
  });
}

type ReportDialogState =
  | { kind: "user"; userId: string }
  | { kind: "content"; roomId: string; eventId: string }
  | { kind: "room"; roomId: string };
/**
 * Right-panel modes whose content belongs to the selected room (#373). Leaving
 * that room makes them stale, so they close once the Rust snapshot confirms the
 * room is gone.
 */
const ROOM_BOUND_RIGHT_PANEL_MODES = new Set<RightPanelMode>([
  "thread",
  "threads",
  "focusedContext",
  "search",
  "files",
  "pinned",
  "people",
  "profile",
  "roomInfo",
  "document",
  "documentDiff"
]);

const DEFAULT_CREATE_ROOM_OPTIONS: CreateRoomDialogOptions = {
  aliasLocalpart: "",
  encrypted: true,
  invitedOnly: false,
  topic: "",
  visibility: "private"
};
const DEFAULT_SIDEBAR_WIDTH = 318;
const LOGIN_DISCOVERY_DEBOUNCE_MS = 400;
const MIN_SIDEBAR_WIDTH = 260;
const MAX_SIDEBAR_WIDTH = 440;
const DEFAULT_RIGHT_PANEL_WIDTH = 390;
const MIN_RIGHT_PANEL_WIDTH = 320;
const MAX_RIGHT_PANEL_WIDTH = 680;
// Keep these shell thresholds aligned with the matching grid tracks in styles.css.
const COMPACT_LAYOUT_MAX_WIDTH = 760;
const INLINE_RIGHT_PANEL_MIN_WIDTH = 1200;
const WIDE_RAIL_WIDTH = 72;
const OVERLAY_TIMELINE_MIN_WIDTH = 360;
const INLINE_TIMELINE_MIN_WIDTH = 420;
const DEFAULT_HOME_SELECTION: HomeSelection = { kind: "activity" };

/** Seed the dialog from the Rust-projected defaults for the active scope
 * (#1023); the constant only covers a snapshot that has not arrived yet. */
function defaultCreateRoomDialogOptions(defaults?: CreateRoomDefaults | null): CreateRoomDialogOptions {
  if (!defaults) return { ...DEFAULT_CREATE_ROOM_OPTIONS };
  return {
    ...DEFAULT_CREATE_ROOM_OPTIONS,
    visibility: defaults.visibility,
    encrypted: defaults.encrypted,
    invitedOnly: defaults.invited_only
  };
}

/** Pause after the last address edit before the advisory lookup (#1006). */
const ROOM_ADDRESS_CHECK_DEBOUNCE_MS = 400;

export function createRoomRequestFromDraft(
  name: string,
  options: CreateRoomDialogOptions,
  activeSpaceId: string | null,
  accessDraft: RoomAccessDraft | null
): CreateRoomRequest {
  const visibility = options.visibility;
  // #1177: the access/history selections are Rust-owned; the request carries
  // the draft's rule with its canonical allow list only once the user has made
  // an explicit choice. An untouched create draft keeps the legacy preset path
  // (including its room-version pin). A public selection still strips encryption
  // and invitation mode for the submitted values.
  const rule = accessDraft?.touched ? (accessDraft.rule ?? null) : null;
  return {
    name,
    topic: options.topic.trim() || null,
    aliasLocalpart: visibility === "public" ? options.aliasLocalpart.trim() || null : null,
    encrypted: visibility === "private" ? options.encrypted : false,
    invitedOnly: visibility === "private" ? options.invitedOnly : false,
    visibility,
    accessPolicy: rule
      ? {
          rule,
          // A rule that carries a membership allow list sends it; every other
          // rule carries none and the writer rejects one (#1177, #1421).
          allowTargets:
            rule === "restricted" || rule === "knockRestricted"
              ? accessDraft?.allowTargets ?? []
              : []
        }
      : null,
    history: accessDraft?.history ?? null,
    // Core derives the relationship routing (#1007); a room version 12 Space
    // ID has no server name to extract here.
    parentSpace: activeSpaceId ? { spaceId: activeSpaceId } : null
  };
}

function clampSidebarWidth(width: number): number {
  return Math.min(MAX_SIDEBAR_WIDTH, Math.max(MIN_SIDEBAR_WIDTH, Math.round(width)));
}

function clampRightPanelWidth(width: number): number {
  return Math.min(MAX_RIGHT_PANEL_WIDTH, Math.max(MIN_RIGHT_PANEL_WIDTH, Math.round(width)));
}

// Invariant: fitted shell tracks never exceed the viewport's inline-layout budget.
function fitShellWidths(
  preferredSidebarWidth: number,
  preferredRightPanelWidth: number,
  viewportWidth: number,
  rightPanelOpen: boolean
): { sidebarWidth: number; rightPanelWidth: number } {
  let sidebarWidth = clampSidebarWidth(preferredSidebarWidth);
  let rightPanelWidth = clampRightPanelWidth(preferredRightPanelWidth);

  if (viewportWidth <= COMPACT_LAYOUT_MAX_WIDTH) {
    return { sidebarWidth, rightPanelWidth };
  }
  if (viewportWidth < INLINE_RIGHT_PANEL_MIN_WIDTH) {
    sidebarWidth = Math.min(
      sidebarWidth,
      viewportWidth - WIDE_RAIL_WIDTH - OVERLAY_TIMELINE_MIN_WIDTH
    );
    return { sidebarWidth, rightPanelWidth };
  }
  if (!rightPanelOpen) {
    return { sidebarWidth, rightPanelWidth };
  }

  const paneWidthBudget = viewportWidth - WIDE_RAIL_WIDTH - INLINE_TIMELINE_MIN_WIDTH;
  rightPanelWidth = Math.min(
    rightPanelWidth,
    Math.max(MIN_RIGHT_PANEL_WIDTH, paneWidthBudget - sidebarWidth)
  );
  sidebarWidth = Math.min(sidebarWidth, paneWidthBudget - rightPanelWidth);
  return { sidebarWidth, rightPanelWidth };
}
type InviteUserDialogState = {
  roomId: string;
  title: string;
} | null;

const DEFAULT_INVITE_SCOPE: InviteScopeSelection = { kind: "roomOnly" };
const DEFAULT_INVITE_WORKFLOW: InviteWorkflowState = {
  query: {
    room_id: null,
    query: "",
    candidates: [],
    explicit_user_id: null
  },
  selected_targets: [],
  scope_plan: null,
  selected_scope: null,
  history_policy: null,
  operation: { kind: "idle" }
};

function inviteScopeFromWorkflow(workflow: InviteWorkflowState): InviteScopeSelection {
  return workflow.selected_scope ?? workflow.scope_plan?.default_scope ?? DEFAULT_INVITE_SCOPE;
}

function threadsListScopeFromKey(key: string): ThreadsListScope {
  if (key === "home") {
    return { kind: "home" };
  }
  if (key.startsWith("space:")) {
    return { kind: "space", space_id: key.slice("space:".length) };
  }
  return { kind: "room", room_id: key };
}

function createStagedUploadId(index: number): string {
  const random =
    typeof crypto !== "undefined" && "randomUUID" in crypto
      ? crypto.randomUUID()
      : `${Date.now()}-${Math.random().toString(36).slice(2)}`;
  return `staged-upload-${index}-${random}`;
}

function rightPanelTargetFromContextMenuTarget(
  target: ContextMenuTarget
): RightPanelContextMenuTarget {
  if (target.kind === "message") {
    return {
      kind: "message",
      roomId: target.message.room_id,
      eventId: target.message.event_id
    };
  }
  return target;
}

function initialSearchQuery(): string {
  return new URLSearchParams(window.location.search).get("q") ?? "";
}

function correlatedSearchState(
  search: DesktopSnapshot["state"]["domain"]["search"],
  query: string,
  scope: SearchScopeKind
): DesktopSnapshot["state"]["domain"]["search"] | null {
  if (search.kind === "closed" || !query.trim()) {
    return null;
  }
  return search.query === query.trim() && search.scope === scope ? search : null;
}

function searchCrawlerHasPendingIndexing(
  crawler: DesktopSnapshot["state"]["domain"]["search_crawler"]
): boolean {
  return Object.values(crawler.rooms).some(
    (room) =>
      room.kind === "queued" ||
      room.kind === "running" ||
      room.kind === "waitingForLiveSearch"
  );
}

function qaTitleEnabled(): boolean {
  return import.meta.env.VITE_KOUSHI_QA_TITLE === "1";
}

function qaSendSmokeMessage(): string | null {
  return qaSendSmokeMessageFromEnv(import.meta.env.VITE_KOUSHI_QA_SEND_SMOKE_MESSAGE);
}

function qaSendSmokeTargetUserId(): string | null {
  return qaSendSmokeTargetUserIdFromEnv(
    import.meta.env.VITE_KOUSHI_QA_SEND_SMOKE_USER_ID
  );
}

function timelineStoreSessionKey(snapshot: DesktopSnapshot | null): string {
  const session = snapshot?.state.domain.session;
  if (!session || session.kind !== "ready" || !session.user_id) {
    return "signed-out";
  }
  return [
    session.homeserver ?? "",
    session.user_id,
    session.device_id ?? ""
  ].join("\u0000");
}

export function retainedTimelineStoreKeyIds(snapshot: DesktopSnapshot | null): Set<string> {
  const userId =
    snapshot?.state.domain.session.kind === "ready"
      ? snapshot.state.domain.session.user_id ?? null
      : null;
  if (!snapshot || !userId) {
    return new Set();
  }

  const retained = new Set<string>();
  const roomId = snapshot.state.ui.timeline.room_id;
  if (roomId) {
    retained.add(timelineStoreKeyId(roomTimelineKey(userId, roomId)));
    const mainTimelineAnchorEventId =
      snapshot.state.ui.navigation.main_timeline_anchor?.event_id ?? null;
    if (mainTimelineAnchorEventId) {
      retained.add(
        timelineStoreKeyId(
          focusedTimelineKey(userId, roomId, mainTimelineAnchorEventId)
        )
      );
    }
  }

  const focusedContext = snapshot.state.ui.focused_context;
  if (focusedContext.kind === "opening" || focusedContext.kind === "open") {
    retained.add(
      timelineStoreKeyId(
        focusedTimelineKey(userId, focusedContext.room_id, focusedContext.event_id)
      )
    );
  }

  const thread = snapshot.state.ui.thread;
  if (
    (thread.kind === "opening" || thread.kind === "open") &&
    thread.room_id &&
    thread.root_event_id
  ) {
    retained.add(
      timelineStoreKeyId(threadTimelineKey(userId, thread.room_id, thread.root_event_id))
    );
  }

  return retained;
}

function currentSessionStatusFailureLabel(
  kind:
    | "sdk"
    | "timed_out"
    | "unavailable"
    | "connectivity_unavailable"
    | "authentication"
    | "network"
    | "server"
): string {
  switch (kind) {
    case "sdk":
      return t("sessionStatus.failureSdk");
    case "timed_out":
      return t("sessionStatus.failureTimedOut");
    case "unavailable":
      return t("sessionStatus.failureUnavailable");
    case "connectivity_unavailable":
      return t("sessionStatus.failureConnectivityUnavailable");
    case "authentication":
      return t("sessionStatus.failureAuthentication");
    case "network":
      return t("sessionStatus.failureNetwork");
    case "server":
      return t("sessionStatus.failureServer");
  }
}

export async function settleLoginTransport(
  login: Promise<CommandReceipt>,
  reconcile: (receipt: CommandReceipt) => Promise<void>,
  refresh: () => Promise<DesktopSnapshot>,
  apply: (snapshot: DesktopSnapshot) => void
): Promise<string | null> {
  try {
    await reconcile(await login);
    return null;
  } catch {
    try {
      const snapshot = await refresh();
      apply(snapshot);
      const hasProjectedLoginFailure = snapshot.state.ui.errors.some((error) =>
        error.code === "login_failed" || error.code === "sync_auth_required"
      );
      return hasProjectedLoginFailure || snapshot.state.domain.session.gate?.failureKind || snapshot.state.domain.session.kind === "rejecting"
        ? null
        : "Sign-in failed. Please try again.";
    } catch {
      return "Sign-in failed. Please try again.";
    }
  }
}

function composerDraftAccountOwnerKey(account: {
  homeserver: string;
  userId: string;
  deviceId: string;
}): string {
  return JSON.stringify([account.homeserver, account.userId, account.deviceId]);
}

function readyComposerDraftAccountOwner(snapshot: DesktopSnapshot | null): {
  homeserver: string;
  userId: string;
  deviceId: string;
} | null {
  const session = snapshot?.state.domain.session;
  return session?.kind === "ready" &&
    session.homeserver &&
    session.user_id &&
    session.device_id
    ? {
        homeserver: session.homeserver,
        userId: session.user_id,
        deviceId: session.device_id
      }
    : null;
}

function readyAccountOwnerKey(snapshot: DesktopSnapshot | null): string | null {
  const account = readyComposerDraftAccountOwner(snapshot);
  return account ? composerDraftAccountOwnerKey(account) : null;
}

function composerDraftScope(
  account: { homeserver: string; userId: string; deviceId: string },
  target: ComposerTarget
): ComposerDraftScope {
  return {
    account: {
      homeserver: account.homeserver,
      user_id: account.userId,
      device_id: account.deviceId
    },
    target
  };
}

function composerDraftScopesEqual(
  left: ComposerDraftScope,
  right: ComposerDraftScope
): boolean {
  const targetsEqual =
    left.target.kind === right.target.kind &&
    left.target.room_id === right.target.room_id &&
    (left.target.kind === "main" ||
      (right.target.kind === "thread" &&
        left.target.root_event_id === right.target.root_event_id));
  return (
    left.account.homeserver === right.account.homeserver &&
    left.account.user_id === right.account.user_id &&
    left.account.device_id === right.account.device_id &&
    targetsEqual
  );
}

function composerDraftApiAccount(scope: ComposerDraftScope): {
  homeserver: string;
  userId: string;
  deviceId: string;
} {
  return {
    homeserver: scope.account.homeserver,
    userId: scope.account.user_id,
    deviceId: scope.account.device_id
  };
}


/** The renderer's not-yet-acknowledged composer text for one draft scope. */
type ComposerDraftOverlay = {
  scope: ComposerDraftScope;
  document: ComposerDocument;
  revision: ComposerDraftRevision | null;
};

/**
 * #450 / #2066: Rust answers a refused command with a keyless
 * `OperationFailed`. These are the failures that earn a sentence beside the
 * composer; everything else is either handled by its own keyed event or is not
 * the reader's business. Returns the catalog id, so the wording stays in the
 * catalogs and the routing stays in one place.
 */
export function composerRefusalNoticeId(payload: CoreEventPayload): MessageId | null {
  if (isUnsupportedSlashCommandRejection(payload)) {
    return "composer.slashCommandUnavailable";
  }
  if (isSecureBackupSendRefusal(payload)) {
    return "composer.sendRefusedSecureBackup";
  }
  return null;
}

export function scheduledSendRequestIdKey(requestId: {
  connection_id: number;
  sequence: number;
}): string {
  return `${requestId.connection_id}:${requestId.sequence}`;
}

/**
 * #2541: route an `InvalidSendState` refusal to the scheduled-send notice only
 * when it belongs to a scheduled-send cancel/reschedule request this renderer
 * issued. Other commands (cancel a pending timeline send, retry, ...) share
 * the same failure kind and must not be mislabeled.
 */
export function scheduledSendRefusalNoticeId(
  payload: CoreEventPayload,
  scheduledRequestIds: ReadonlySet<string>
): MessageId | null {
  if (!isInvalidSendStateRefusal(payload) || payload.kind !== "OperationFailed") {
    return null;
  }
  const requestId = payload.request_id;
  if (requestId === null || !scheduledRequestIds.has(scheduledSendRequestIdKey(requestId))) {
    return null;
  }
  return "composer.sendRefusedInvalidSendState";
}

export function App() {
  useModalFocusTracking();
  const [helpOpen, setHelpOpen] = useState(false);
  const showHelp = useCallback(() => setHelpOpen(true), []);
  return <>
    <AppContent onShowHelp={showHelp} />
    {helpOpen ? <HelpDialog onClose={() => setHelpOpen(false)} /> : null}
    <DesktopUpdates />
  </>;
}

function AppContent({ onShowHelp }: { onShowHelp: () => void }) {
  const [accountTabs, setAccountTabs] = useState<AccountTabsSnapshot | null>(null);
  const [pendingNotificationActivation, setPendingNotificationActivation] =
    useState<DesktopNotificationActivation | null>(null);
  const [settingsScope, setSettingsScope] = useState<"account" | "app" | null>(null);
  const [appSettingsInitialCategory, setAppSettingsInitialCategory] = useState<
    "appearance" | "preferences"
  >("appearance");
  const [accountScopedContentReady, setAccountScopedContentReady] = useState(false);
  const selectedSnapshot = useAppStore(selectSnapshot);
  const openDiagnosticsRef = useRef<() => void>(() => undefined);
  const appSettingsUpdateRef = useRef<(patch: SettingsPatch) => Promise<void>>(async () => undefined);
  const gifPickerCommandRunnerRef = useRef<
    (<T extends CommandReceipt>(operation: Promise<T>) => Promise<T>) | null
  >(null);
  const requestedRemoteGifUrlsRef = useRef<Map<string, Promise<void>>>(new Map());
  const beforeAccountSwitchRef = useRef<() => Promise<boolean>>(async () => true);
  const registerOpenDiagnostics = useCallback((handler: (() => void) | null) => {
    openDiagnosticsRef.current = handler ?? (() => undefined);
  }, []);
  const registerAppSettingsUpdater = useCallback((handler: ((patch: SettingsPatch) => Promise<void>) | null) => {
    appSettingsUpdateRef.current = handler ?? (async () => undefined);
  }, []);
  const registerGifPickerCommandRunner = useCallback(
    (handler: (<T extends CommandReceipt>(operation: Promise<T>) => Promise<T>) | null) => {
      gifPickerCommandRunnerRef.current = handler;
    },
    []
  );
  const gifPickerRuntime = useMemo<GifPickerRuntimeContextValue>(
    () => ({
      async setGifProviderApiKey(provider, apiKey) {
        const op = desktopApi.setGifProviderApiKey(provider, apiKey);
        if (gifPickerCommandRunnerRef.current) {
          await gifPickerCommandRunnerRef.current(op);
        } else {
          await op;
        }
      },
      async clearGifProviderApiKey(provider) {
        const op = desktopApi.clearGifProviderApiKey(provider);
        if (gifPickerCommandRunnerRef.current) {
          await gifPickerCommandRunnerRef.current(op);
        } else {
          await op;
        }
      },
      async queryGifPicker(kind, query, offset, limit) {
        const op = desktopApi.queryGifPicker(kind, query, offset, limit);
        if (gifPickerCommandRunnerRef.current) {
          await gifPickerCommandRunnerRef.current(op);
        } else {
          await op;
        }
      },
      async fetchRemoteGifMedia(url) {
        await requestRemoteGifMedia(url, {
          requestedUrls: requestedRemoteGifUrlsRef.current,
          existingMedia:
            useAppStore.getState().snapshot?.state.domain.gif_picker?.media_cache?.[url],
          dispatch: (target) => desktopApi.fetchRemoteGifMedia(target),
          runCommand: gifPickerCommandRunnerRef.current ?? undefined
        });
      },
      async resetGifPickerSearch() {
        const op = desktopApi.resetGifPickerSearch();
        if (gifPickerCommandRunnerRef.current) {
          await gifPickerCommandRunnerRef.current(op);
        } else {
          await op;
        }
      },
      openGifSettings() {
        setAppSettingsInitialCategory("preferences");
        setSettingsScope("app");
      }
    }),
    []
  );
  const registerBeforeAccountSwitch = useCallback((handler: (() => Promise<boolean>) | null) => {
    beforeAccountSwitchRef.current = handler ?? (async () => true);
  }, []);
  const consumeNotificationActivation = useCallback((target: DesktopNotificationActivation) => {
    setPendingNotificationActivation((pending) => pending === target ? null : pending);
  }, []);
  const accountTabsRef = useRef<AccountTabsSnapshot | null>(null);
  const selectionEpochRef = useRef(0);
  const selectionPendingRef = useRef(false);
  const selectedTabIntentRef = useRef<string | null>(null);
  const tabEventRevisionRef = useRef(0);
  const applyAccountTabs = useCallback((next: AccountTabsSnapshot) => {
    const previous = accountTabsRef.current;
    accountTabsRef.current = next;
    if (!selectionPendingRef.current) selectedTabIntentRef.current = next.selectedTabId;
    setRendererSelectedAccountTabId(next.selectedTabId);
    if (previous?.selectedTabId !== next.selectedTabId) {
      clearAppStoreSnapshot();
      setAccountScopedContentReady(false);
    }
    setAccountTabs(next);
  }, []);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    const listening = desktopEventPort.listenAccountTabs((next) => {
      tabEventRevisionRef.current += 1;
      if (!disposed) applyAccountTabs(next);
    });
    void listening.then((dispose) => {
      if (disposed) dispose();
      else unlisten = dispose;
    });
    if (!isTauriRuntime()) {
      applyAccountTabs({
        selectedTabId: "add:1",
        tabs: [{
          id: "add:1",
          accountKey: null,
          homeserver: null,
          displayName: null,
          avatarSourceRef: null,
          avatarMxcUri: null,
          status: "addAccount",
          unreadCount: 0
        }],
        badgeCount: 0
      });
    } else {
      void listening.then(async () => {
        const eventRevision = tabEventRevisionRef.current;
        try {
          const next = await desktopApi.listAccountTabs();
          if (!disposed && eventRevision === tabEventRevisionRef.current) applyAccountTabs(next);
        } catch {
          // The state-update recovery path remains responsible for backend startup failures.
        }
      });
    }
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [applyAccountTabs]);

  /**
   * #1953: an explicit account selection is newer than any notification
   * activation still waiting for its tab, so retire that activation first. The
   * activation's own tab switch goes through {@link selectAccountTab} directly.
   */
  async function selectAccountTabFromUser(tabId: string): Promise<void> {
    setPendingNotificationActivation(null);
    await selectAccountTab(tabId);
  }

  async function drainBeforeAccountSwitch(previous: string | null, next: string | null): Promise<boolean> {
    if (previous === null || previous === next) return true;
    return beforeAccountSwitchRef.current();
  }

  async function selectAccountTab(tabId: string): Promise<void> {
    const epoch = ++selectionEpochRef.current;
    const previous = accountTabsRef.current?.selectedTabId ?? null;
    selectionPendingRef.current = true;
    selectedTabIntentRef.current = tabId;
    try {
      if (!(await drainBeforeAccountSwitch(previous, tabId))) {
        if (epoch === selectionEpochRef.current) {
          selectionPendingRef.current = false;
          selectedTabIntentRef.current = previous;
        }
        return;
      }
      if (epoch !== selectionEpochRef.current) return;
      setRendererSelectedAccountTabId(tabId);
      const next = await desktopApi.selectAccountTab(tabId);
      if (epoch === selectionEpochRef.current) {
        selectionPendingRef.current = false;
        selectedTabIntentRef.current = next.selectedTabId;
        applyAccountTabs(next);
      }
    } catch {
      if (epoch === selectionEpochRef.current) {
        selectionPendingRef.current = false;
        selectedTabIntentRef.current = previous;
        setRendererSelectedAccountTabId(previous);
      }
    }
  }

  async function addAccountTab(): Promise<void> {
    const epoch = ++selectionEpochRef.current;
    const previous = accountTabsRef.current?.selectedTabId ?? null;
    selectionPendingRef.current = true;
    selectedTabIntentRef.current = null;
    try {
      if (!(await drainBeforeAccountSwitch(previous, null))) {
        if (epoch === selectionEpochRef.current) {
          selectionPendingRef.current = false;
          selectedTabIntentRef.current = previous;
        }
        return;
      }
      if (epoch !== selectionEpochRef.current) return;
      setRendererSelectedAccountTabId(null);
      const next = await desktopApi.addAccountTab();
      if (epoch === selectionEpochRef.current) {
        selectionPendingRef.current = false;
        selectedTabIntentRef.current = next.selectedTabId;
        applyAccountTabs(next);
      }
    } catch {
      if (epoch === selectionEpochRef.current) {
        selectionPendingRef.current = false;
        selectedTabIntentRef.current = previous;
        setRendererSelectedAccountTabId(previous);
      }
    }
  }

  function receiveNotificationActivation(target: DesktopNotificationActivation): void {
    const targetTabId = desktopNotificationActivationPlan(target).accountTabId;
    setPendingNotificationActivation(target);
    if (accountTabsRef.current?.selectedTabId === targetTabId) return;
    void selectAccountTab(targetTabId).then(() => {
      if (!accountTabsRef.current?.tabs.some((tab) => tab.id === targetTabId)) {
        consumeNotificationActivation(target);
      }
    });
  }

  const accountTabSignOutInFlightRef = useRef(false);

  /**
   * #1504: an account tab's context menu acts on that tab's account, which need
   * not be the selected tab. Sign-out names the account in the confirmation.
   */
  async function runAccountTabAction(tabId: string, action: AccountTabAction): Promise<void> {
    const tabs = accountTabsRef.current?.tabs ?? [];
    const tab = tabs.find((candidate) => candidate.id === tabId);
    if (!tab) return;
    switch (action) {
      case "accountTabSettings":
        if (accountTabsRef.current?.selectedTabId !== tabId) await selectAccountTab(tabId);
        if (accountTabsRef.current?.selectedTabId === tabId) setSettingsScope("account");
        return;
      case "accountTabSignInAgain":
        await selectAccountTab(tabId);
        return;
      case "accountTabRemove":
        await removeSignedOutAccountTab(tabId);
        return;
      case "accountTabSignOut":
      case "accountTabSignOutAndRemove": {
        if (accountTabSignOutInFlightRef.current) return;
        accountTabSignOutInFlightRef.current = true;
        try {
          const removeTab = action === "accountTabSignOutAndRemove";
          const { message, options } = accountSignOutConfirmation(tab, tabs, { removeTab });
          if (!(await windowDialogPort.confirm(message, options))) return;
          await desktopApi.logoutAccountTab(tabId);
          if (accountTabsRef.current?.selectedTabId === tabId) setSettingsScope(null);
          if (removeTab) await removeSignedOutAccountTab(tabId);
        } finally {
          accountTabSignOutInFlightRef.current = false;
        }
        return;
      }
    }
  }

  function handleAccountTabAction(tabId: string, action: AccountTabAction): void {
    void runAccountTabAction(tabId, action).catch(() => undefined);
  }

  async function removeSignedOutAccountTab(tabId: string): Promise<void> {
    // #1101: closing an unfinished add-account tab cancels it and returns to
    // the previous account; it never signs out or removes a bound account.
    const cancelling =
      accountTabsRef.current?.tabs.find((tab) => tab.id === tabId)?.status === "addAccount";
    const epoch = ++selectionEpochRef.current;
    const previous = accountTabsRef.current?.selectedTabId ?? null;
    selectionPendingRef.current = true;
    selectedTabIntentRef.current = previous === tabId ? null : previous;
    if (previous === tabId) setRendererSelectedAccountTabId(null);
    try {
      const next = cancelling
        ? await desktopApi.cancelAddAccountTab(tabId)
        : await desktopApi.removeSignedOutAccountTab(tabId);
      if (epoch === selectionEpochRef.current) {
        selectionPendingRef.current = false;
        selectedTabIntentRef.current = next.selectedTabId;
        applyAccountTabs(next);
      }
    } catch {
      if (epoch === selectionEpochRef.current) {
        selectionPendingRef.current = false;
        selectedTabIntentRef.current = previous;
        setRendererSelectedAccountTabId(previous);
      }
    }
  }

  // #2059: every tab shows its account's avatar, including the background ones.
  useAccountTabAvatarDemands(accountTabs);

  const selectedTabId = accountTabs?.selectedTabId ?? null;
  return (
    <GifPickerRuntimeContext.Provider value={gifPickerRuntime}>
    <PersistentAccountShell
      accountTabs={accountTabs}
      selectedAccountTabId={selectedTabId}
      accountScopedContentReady={accountScopedContentReady}
      platform={selectedSnapshot?.state.domain.locale_profile.platform}
      onSelectAccountTab={selectAccountTabFromUser}
      onAddAccountTab={addAccountTab}
      onRemoveSignedOutAccountTab={removeSignedOutAccountTab}
      onAccountTabAction={handleAccountTabAction}
      onOpenAppSettings={() => {
        setAppSettingsInitialCategory("appearance");
        setSettingsScope("app");
      }}
      onOpenDiagnostics={() => openDiagnosticsRef.current()}
    >
      <>
        {selectedTabId !== null ? <AccountContent
          key={selectedTabId}
          accountTabId={selectedTabId}
          accountTabs={accountTabs}
          pendingNotificationActivation={pendingNotificationActivation}
          onNotificationActivationConsumed={consumeNotificationActivation}
          onNotificationActivated={receiveNotificationActivation}
          onRegisterBeforeAccountSwitch={registerBeforeAccountSwitch}
          onSelectAccountTab={selectAccountTabFromUser}
          onAddAccountTab={addAccountTab}
          onRemoveSignedOutAccountTab={removeSignedOutAccountTab}
          onAccountTabAction={handleAccountTabAction}
          onSettingsScopeChange={(scope) => {
            if (scope === null && selectedTabIntentRef.current !== selectedTabId) return;
            setSettingsScope(scope);
          }}
          settingsScope={settingsScope}
          onShowHelp={onShowHelp}
          onRegisterOpenDiagnostics={registerOpenDiagnostics}
          onRegisterAppSettingsUpdater={registerAppSettingsUpdater}
          onRegisterGifPickerCommandRunner={registerGifPickerCommandRunner}
          onAccountScopedContentReadyChange={setAccountScopedContentReady}
        /> : null}
        {settingsScope === "app" && selectedSnapshot ? (
          <AppSettingsDialog
            snapshot={selectedSnapshot}
            initialCategory={appSettingsInitialCategory}
            accountTabs={accountTabs?.tabs ?? []}
            onSettingsScopeChange={(scope) => setSettingsScope(scope)}
            onOpenAccountSettings={(tabId) => {
              void selectAccountTabFromUser(tabId).then(() => setSettingsScope("account"));
            }}
            onUpdateSettings={(patch) => {
              const promise = appSettingsUpdateRef.current(patch);
              void promise.catch(() => undefined);
              return promise;
            }}
            onClose={() => setSettingsScope(null)}
          />
        ) : null}
        <McpApprovalDialog accountTabs={accountTabs?.tabs ?? []} />
      </>
    </PersistentAccountShell>
    </GifPickerRuntimeContext.Provider>
  );
}

function AccountContent({
  accountTabId,
  accountTabs,
  pendingNotificationActivation,
  onNotificationActivationConsumed,
  onNotificationActivated,
  onRegisterBeforeAccountSwitch,
  onSelectAccountTab,
  onAddAccountTab,
  onRemoveSignedOutAccountTab,
  onAccountTabAction,
  onSettingsScopeChange,
  settingsScope,
  onShowHelp,
  onRegisterOpenDiagnostics,
  onRegisterAppSettingsUpdater,
  onRegisterGifPickerCommandRunner,
  onAccountScopedContentReadyChange
}: {
  accountTabId: string | null;
  accountTabs: AccountTabsSnapshot | null;
  pendingNotificationActivation: DesktopNotificationActivation | null;
  onNotificationActivationConsumed: (target: DesktopNotificationActivation) => void;
  onNotificationActivated: (target: DesktopNotificationActivation) => void;
  onRegisterBeforeAccountSwitch: (handler: (() => Promise<boolean>) | null) => void;
  onSelectAccountTab: (id: string) => void | Promise<void>;
  onAddAccountTab: () => void;
  onRemoveSignedOutAccountTab: (id: string) => void;
  onAccountTabAction: (tabId: string, action: AccountTabAction) => void;
  onSettingsScopeChange: (scope: "account" | "app" | null) => void;
  settingsScope: "account" | "app" | null;
  onShowHelp: () => void;
  onRegisterOpenDiagnostics: (handler: (() => void) | null) => void;
  onRegisterAppSettingsUpdater: (
    handler: ((patch: SettingsPatch) => Promise<void>) | null
  ) => void;
  onRegisterGifPickerCommandRunner: (
    handler: (<T extends CommandReceipt>(operation: Promise<T>) => Promise<T>) | null
  ) => void;
  onAccountScopedContentReadyChange: (ready: boolean) => void;
}) {
  const api = useMemo(
    () => accountTabId === null ? desktopApi : desktopApi.forAccountTab?.(accountTabId) ?? desktopApi,
    [accountTabId]
  );
  const accountTimelineTransport = useMemo(
    () => createTauriTimelineTransport(accountTabId ?? undefined),
    [accountTabId]
  );
  const snapshot = useAppStore(selectSnapshot);
  const sendingAccount = composerSendingAccount(accountTabs?.tabs, accountTabId);
  // #1868: the stored switch cannot prove the OS will show a banner, so the
  // account's OS grant is read here and shown beside that switch.
  const notificationPermission = useNotificationPermission({
    accountTabId,
    desktopNotificationsEnabled:
      snapshot?.state.domain.settings.values.notifications.desktop_notifications === true,
    settingsOpen: settingsScope === "account"
  });
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);
  const snapshotRef = useRef(snapshot);
  const openDiagnosticsActionRef = useRef(openDiagnostics);
  openDiagnosticsActionRef.current = openDiagnostics;
  const appSettingsUpdateRef = useRef(updateSettings);
  appSettingsUpdateRef.current = updateSettings;
  const diagnosticLogBufferRef = useRef<ReturnType<typeof createDiagnosticLogBuffer> | null>(null);
  const diagnosticLogBuffer =
    diagnosticLogBufferRef.current ?? (diagnosticLogBufferRef.current = createDiagnosticLogBuffer());
  snapshotRef.current = snapshot;
  const initialAccount = readyComposerDraftAccountOwner(snapshot);
  // #1748: reading cached conversations is Rust's admission, not a renderer
  // latch. The startup gate below renders `conversation_access.readable`, so no
  // timer, ref, shell history, or backup copy decides whether the shell opens.
  const accountScopedContentReady = Boolean(
    snapshot?.state.domain.session.kind === "ready" &&
      snapshot.state.domain.conversation_access.readable
  );
  useEffect(() => {
    onAccountScopedContentReadyChange(accountScopedContentReady);
  }, [accountScopedContentReady, onAccountScopedContentReadyChange]);
  const submissionAccountOwnerRef = useRef<string | null>(
    initialAccount ? composerDraftAccountOwnerKey(initialAccount) : null
  );
  const composerDraftLifecycleOwnerRef = useRef<string | null>(
    submissionAccountOwnerRef.current
  );
  const [schemaMismatchVersion, setSchemaMismatchVersion] = useState<number | null>(null);
  // #87 Phase 4 IPC contract guard (fail-closed at the data boundary): every snapshot enters
  // render state through this setter, so we reject one whose schema_version does not match the
  // renderer's SNAPSHOT_SCHEMA_VERSION — a stale flat (v1) snapshot or a mismatched Rust/TS
  // build. Such a snapshot may be missing the `domain`/`ui` sections entirely, so it must never
  // reach the render body's `snapshot.state.domain|ui.*` reads (which would throw before any
  // render gate could run); instead it records the offending version, which drives an explicit
  // recovery screen below. A later compatible snapshot clears the mismatch, so the guard is
  // self-healing rather than latching the app into the recovery screen.
  const setSnapshot = useCallback((next: DesktopSnapshot | null) => {
    if (!mountedRef.current) return;
    if (next && accountTabId !== null && next.account_tab_id && next.account_tab_id !== accountTabId) {
      return;
    }
    if (next && next.state.schema_version !== SNAPSHOT_SCHEMA_VERSION) {
      diagnosticLogBuffer.append(schemaMismatchDiagnosticEntry(Date.now()));
      setSchemaMismatchVersion(next.state.schema_version ?? -1);
      return;
    }
    const account = readyComposerDraftAccountOwner(next);
    submissionAccountOwnerRef.current = account
      ? composerDraftAccountOwnerKey(account)
      : null;
    setSchemaMismatchVersion(null);
    setAppStoreSnapshot(next);
  }, [accountTabId, diagnosticLogBuffer]);
  const commandReceiptReconcilerRef = useRef<
    ReturnType<typeof createCommandReceiptReconciler> | null
  >(null);
  commandReceiptReconcilerRef.current ??= createCommandReceiptReconciler({
    currentGeneration: () => getAppStoreSnapshot()?.state_generation ?? null,
    settlementSnapshot: () => api.settlementSnapshot(accountTabId ?? undefined),
    applySnapshot: setSnapshot
  });

  const applyCommandReceipt = useCallback(async (receipt: CommandReceipt): Promise<void> => {
    await commandReceiptReconcilerRef.current!(receipt);
  }, []);

  const settleCommand = useCallback(async <T extends CommandReceipt>(
    operation: Promise<T>
  ): Promise<T> => {
    const receipt = await operation;
    await applyCommandReceipt(receipt);
    return receipt;
  }, [applyCommandReceipt]);

  function runInBackground(operation: Promise<unknown>): void {
    void operation.catch(() => undefined);
  }

  function settleCommandInBackground(operation: Promise<CommandReceipt>): void {
    runInBackground(settleCommand(operation));
  }

  async function settleCommandSnapshot(
    operation: Promise<CommandReceipt>
  ): Promise<DesktopSnapshot> {
    await settleCommand(operation);
    const current = getAppStoreSnapshot();
    if (!current) throw new Error("command settled without an application snapshot");
    return current;
  }

  const latestTextMutationQueueRef = useRef(createLatestMutationOperationQueue<string>());

  async function applyLatestTextMutationReceipt(
    key: string,
    operation: () => Promise<CommandReceipt>
  ): Promise<void> {
    const result = await latestTextMutationQueueRef.current.run(key, operation);
    if (result.kind === "applied") await applyCommandReceipt(result.value);
  }
  const [searchQuery, setSearchQuery] = useState(() => initialSearchQuery());
  const [searchScope, setSearchScope] = useState<SearchScopeKind>("currentRoom");
  // #373: the room/DM leave confirmation. React owns only dialog visibility and
  // the in-flight guard; membership and the resulting room list stay Rust-owned.
  const [pendingRoomLeave, setPendingRoomLeave] = useState<{
    roomId: string;
    isDm: boolean;
  } | null>(null);
  const [roomLeaveInFlight, setRoomLeaveInFlight] = useState(false);
  // Space leave with an optional subset of its joined child rooms. React owns
  // only dialog visibility, the choice, and the in-flight guard; the candidate
  // rooms are `SpaceRailItem.leave_candidates` and Rust re-admits the choice.
  const [pendingSpaceLeave, setPendingSpaceLeave] = useState<{ spaceId: string } | null>(null);
  const [spaceLeaveInFlight, setSpaceLeaveInFlight] = useState(false);
  useEffect(() => {
    if (
      pendingSpaceLeave &&
      snapshot &&
      !snapshot.sidebar.space_rail.some((space) => space.space_id === pendingSpaceLeave.spaceId)
    ) {
      setPendingSpaceLeave(null);
    }
  }, [pendingSpaceLeave, snapshot]);
  const mainComposerOverlayRef = useRef<ComposerDraftOverlay | null>(null);
  const threadComposerOverlayRef = useRef<ComposerDraftOverlay | null>(null);
  const windowResizeDragCleanupRef = useRef<(() => void) | null>(null);
  useEffect(
    () => () => {
      windowResizeDragCleanupRef.current?.();
      windowResizeDragCleanupRef.current = null;
    },
    []
  );

  const drainComposerForAccountSwitchRef = useRef<() => Promise<boolean>>(async () => true);
  const openedNotificationActivationRef = useRef<DesktopNotificationActivation | null>(null);
  // The composer documents below are derived from these refs during render, so
  // dropping an overlay has to ask for a render itself. Typing does not: the
  // composer echoes keystrokes locally and must not re-render App (#969).
  const [, setComposerOverlayResetCount] = useState(0);
  const renderAfterComposerOverlayReset = useCallback(
    () => setComposerOverlayResetCount((count) => count + 1),
    []
  );
  const composerDraftLifecycleRegistryRef = useRef<ComposerDraftLifecycleRegistry | null>(null);
  if (composerDraftLifecycleRegistryRef.current === null) {
    composerDraftLifecycleRegistryRef.current = createComposerDraftLifecycleRegistry({
      begin: () => api.beginComposerDraftRendererGeneration(),
      acquire: (scope, rendererGeneration) =>
        api.acquireComposerDraftLease(scope, rendererGeneration),
      release: (lease) =>
        api.releaseComposerDraftLease(lease.leaseId, lease.rendererGeneration)
    });
  }
  const submissionRegistryRef = useRef<ComposerSubmissionControllerRegistry | null>(null);
  if (submissionRegistryRef.current === null) {
    submissionRegistryRef.current = createComposerSubmissionControllerRegistry();
  }
  const requestWebviewRecreate = useMemo(
    () => createWebviewRecreateRequester(webviewRecreatePort),
    []
  );
  /** #2626: Core keeps drafts, uploads and the outbox; only unsettled work defers. */
  function webviewRecreateReadiness(): WebviewRecreateReadiness {
    const timeline = snapshot?.state.ui.timeline;
    const thread = snapshot?.state.ui.thread;
    return {
      ready: snapshot !== null && snapshot !== undefined,
      draftPersistencePending:
        composerDraftLifecycleRegistryRef.current!.hasPendingPersistence(),
      sendInFlight: submissionRegistryRef.current?.hasActive() ?? false,
      attachmentStaging:
        (timeline?.staged_uploads.length ?? 0) > 0 ||
        (thread?.kind === "open" && (thread.staged_uploads?.length ?? 0) > 0)
    };
  }
  function captureWebviewRecreateHandoff(): WebviewRecreateHandoff {
    const thread = snapshot?.state.ui.thread;
    return {
      accountTabId,
      roomId: snapshot?.state.ui.timeline.room_id ?? null,
      threadRootEventId: thread?.kind === "open" ? thread.root_event_id : null,
      viewport: serializeViewportMemory(timelineViewportSessionMemory)
    };
  }
  /** #2626: Rust claimed one attempt from the app-menu pick; prepare or defer it. */
  function answerWebviewRecreateMenuPick(attempt: number): void {
    runInBackground(
      requestWebviewRecreate({
        attempt,
        readiness: webviewRecreateReadiness(),
        captureHandoff: captureWebviewRecreateHandoff,
        notice: (reason) => t(WEBVIEW_RECREATE_DEFER_NOTICES[reason]),
        recovery: () => ({
          title: t("webviewRecreate.recoveryTitle"),
          message: t("webviewRecreate.recoveryMessage"),
          retry: t("webviewRecreate.retry"),
          quit: t("webviewRecreate.quit")
        })
      }).then(() => undefined)
    );
  }
  const answerWebviewRecreateMenuPickRef = useRef(answerWebviewRecreateMenuPick);
  answerWebviewRecreateMenuPickRef.current = answerWebviewRecreateMenuPick;
  function retireComposerRendererGeneration(): void {
    clearAllComposerDraftPersistTimers();
    composerDraftLifecycleRegistryRef.current!.revokeRendererGeneration();
    submissionRegistryRef.current?.reset();
    mainComposerOverlayRef.current = null;
    threadComposerOverlayRef.current = null;
    renderAfterComposerOverlayReset();
  }

  useEffect(() => {
    const account = readyComposerDraftAccountOwner(snapshot);
    const owner = account ? composerDraftAccountOwnerKey(account) : null;
    const ownerChanged = composerDraftLifecycleOwnerRef.current !== owner;
    if (ownerChanged) {
      retireComposerRendererGeneration();
      avatarOwnerResetRef.current = true;
    }
    submissionAccountOwnerRef.current = owner;
    composerDraftLifecycleOwnerRef.current = owner;
  }, [
    snapshot?.state.domain.session.homeserver,
    snapshot?.state.domain.session.user_id,
    snapshot?.state.domain.session.device_id,
    snapshot?.state.domain.session.kind
  ]);
  useEffect(() => {
    const account = readyComposerDraftAccountOwner(snapshot);
    const timeline = snapshot?.state.ui.timeline;
    if (account && timeline?.room_id) {
      const scope = composerDraftScope(account, {
        kind: "main",
        room_id: timeline.room_id
      });
      composerDraftLifecycleRegistryRef.current!.observe(
        scope,
        timeline.composer.draft_revision,
        timeline.composer.last_accepted_clear_revision,
        timeline.composer.draft.length > 0
      );
      void composerDraftLifecycleRegistryRef.current!
        .activate(scope)
        .then(() => {
          const overlay = mainComposerOverlayRef.current;
          if (overlay && overlay.revision === null && composerDraftScopesEqual(overlay.scope, scope)) {
            overlay.revision = composerDraftLifecycleRegistryRef.current!.nextDraft(scope);
            composerDraftLifecycleRegistryRef.current!.setActiveOverlay(
              scope,
              overlay.document,
              overlay.revision
            );
            queueComposerDraftPersist(scope, overlay.document, overlay.revision);
          }
        })
        .catch(() => undefined);
    }
    const thread = snapshot?.state.ui.thread;
    if (
      account &&
      thread?.kind === "open" &&
      thread.room_id &&
      thread.root_event_id &&
      thread.composer
    ) {
      const scope = composerDraftScope(account, {
          kind: "thread",
          room_id: thread.room_id,
          root_event_id: thread.root_event_id
      });
      composerDraftLifecycleRegistryRef.current!.observe(
        scope,
        thread.composer.draft_revision,
        thread.composer.last_accepted_clear_revision,
        thread.composer.draft.length > 0
      );
      void composerDraftLifecycleRegistryRef.current!
        .activate(scope)
        .then(() => {
          const overlay = threadComposerOverlayRef.current;
          if (overlay && overlay.revision === null && composerDraftScopesEqual(overlay.scope, scope)) {
            overlay.revision = composerDraftLifecycleRegistryRef.current!.nextDraft(scope);
            composerDraftLifecycleRegistryRef.current!.setActiveOverlay(
              scope,
              overlay.document,
              overlay.revision
            );
            queueThreadComposerDraftPersist(scope, overlay.document, overlay.revision);
          }
        })
        .catch(() => undefined);
    }
  }, [snapshot]);
  const loginAccount = accountTabs?.tabs.find((tab) => tab.id === accountTabId);
  const [loginUsername, setLoginUsername] = useState(() => loginAccount?.accountKey ?? "");
  const [loginServerOverride, setLoginServerOverride] = useState<string | null>(
    () => loginAccount?.accountKey ? loginAccount.homeserver : null
  );
  // #1267: a browser (OAuth/SSO) attempt is retired when the user cancels or
  // changes the Matrix ID / homeserver, so a stale authorization is never
  // silently reused for a different target.
  const [browserAttemptPending, setBrowserAttemptPending] = useState(false);
  const loginServer = effectiveLoginServer(loginUsername, loginServerOverride);
  const loginSessionKind = snapshot?.state.domain.session.kind;
  const loginAuth = snapshot?.state.domain.auth;
  const loginAuthHomeserver = loginAuth && loginAuth.kind !== "unknown" ? loginAuth.homeserver : null;
  // #1101: login methods follow the server derived from the Matrix ID, so the
  // single sign-on entry appears without a separate "check" step. Core keeps
  // only the result for the latest requested server.
  useEffect(() => {
    if (loginSessionKind !== "signedOut" || !loginServer || loginAuthHomeserver === loginServer) {
      return;
    }
    const timer = window.setTimeout(() => {
      void settleCommand(api.discoverLoginMethods(loginServer)).catch(() => undefined);
    }, LOGIN_DISCOVERY_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [api, loginAuthHomeserver, loginServer, loginSessionKind, settleCommand]);
  const addAccountTabCancellable =
    (accountTabs?.tabs.length ?? 0) > 1 &&
    accountTabs?.tabs.find((tab) => tab.id === accountTabId)?.status === "addAccount";
  const [loginDeviceName, setLoginDeviceName] = useState("");
  const [loginPasswordFilled, setLoginPasswordFilled] = useState(false);
  const [recoverySecretFilled, setRecoverySecretFilled] = useState(false);
  const [rightPanelMode, setRightPanelModeState] = useState<RightPanelMode>(
    settingsScope === "account" ? "userSettings" : "closed"
  );
  // #1327: the conversation header's access pill opens Room Info at the property
  // it summarizes. The request is one-shot presentation intent, scoped to the
  // room it was made for, and cleared once the panel has revealed it.
  const [roomInfoReveal, setRoomInfoReveal] = useState<RoomInfoRevealRequest | null>(null);
  // #1160: the scheduled-messages projection is Rust-owned and body-bearing, so
  // every transition away from its panel closes the Rust projection while this
  // account still owns the bound API. `effectiveRightPanelModeForSnapshot` then
  // drops the items, so a closed projection can never keep rendering them.
  // #2097: the Markdown attachment the right panel shows. Renderer-only view
  // state: the rendered body is Core's DTO and nothing here reaches Rust.
  const [markdownDocument, setMarkdownDocument] = useState<MarkdownDocument | null>(null);
  const [markdownDocumentDiff, setMarkdownDocumentDiff] =
    useState<MarkdownDocumentDiffRequest | null>(null);
  const [pendingDocumentQuote, setPendingDocumentQuote] = useState<{
    roomId: string;
    rootEventId: string;
    replyToEventId: string;
    quoteText: string;
    navigationEpoch: number;
    rightPanelEpoch: number;
  } | null>(null);
  const [, setComposerPrefillEpoch] = useState(0);
  const rightPanelModeRef = useRef<RightPanelMode>(rightPanelMode);
  rightPanelModeRef.current = rightPanelMode;
  // Renderer-only right-panel transition intent. Every explicit mode change,
  // every navigation invalidation and the before-account-switch drain bump it,
  // so a delayed scheduled-messages open whose receipt lands after a newer
  // intent retires the projection it created instead of resurrecting the panel.
  const rightPanelIntentEpochRef = useRef(0);
  // True while this renderer has an admitted `open_scheduled_sends_list` whose
  // panel mode has not settled. The attach reconcile must not close a
  // projection this renderer is legitimately opening.
  const scheduledSendsOpenInFlightRef = useRef(false);
  // The pending scheduled-panel open, so the before-account-switch drain can
  // settle it (and the stale completion retires its projection) while the
  // previous bound API is still selected.
  const scheduledSendsOpenPromiseRef = useRef<Promise<void> | null>(null);
  // True while an unattached `Open` projection is being retired; keeps the
  // reconcile effect from re-dispatching if a rejected close returns `Open`.
  const scheduledSendsReconcileInFlightRef = useRef(false);
  function setRightPanelMode(nextMode: RightPanelMode): void {
    rightPanelIntentEpochRef.current += 1;
    if (
      rightPanelModeRef.current === "scheduledMessages" &&
      nextMode !== "scheduledMessages"
    ) {
      settleCommandInBackground(api.closeScheduledSendsList());
    }
    if (nextMode !== "thread") {
      setPendingDocumentQuote(null);
    }
    rightPanelModeRef.current = nextMode;
    setRightPanelModeState(nextMode);
  }
  function updateRightPanelMode(updater: (mode: RightPanelMode) => RightPanelMode): void {
    setRightPanelMode(updater(rightPanelModeRef.current));
  }
  const shortcutHandler = useRef(createLatestShortcutHandler()).current;
  const [selectedProfileUserId, setSelectedProfileUserId] = useState<string | null>(null);
  const [peoplePanelScope, setPeoplePanelScope] = useState<PeoplePanelScope | null>(null);
  const [startSpaceMembersInInviteMode, setStartSpaceMembersInInviteMode] = useState(false);
  const [sidebarWidth, setSidebarWidth] = useState(DEFAULT_SIDEBAR_WIDTH);
  const [rightPanelWidth, setRightPanelWidth] = useState(DEFAULT_RIGHT_PANEL_WIDTH);
  useEffect(() => {
    setRightPanelMode(settingsScope === "account" ? "userSettings" : "closed");
  }, [settingsScope]);
  // #1160: a Rust projection can outlive the renderer that opened it. A fresh
  // mount or reattach starts with the panel closed while the runtime still
  // holds a body-bearing `Open` list, and a delayed open whose receipt lands
  // after a newer panel intent must not adopt the panel. Whenever the
  // projection is Open but this renderer does not own the scheduled panel, the
  // account-bound close is submitted and the resulting `Closed` replacement
  // drops the bodies; `effectiveRightPanelModeForSnapshot` additionally gates
  // rendering on the projection itself. A legitimate in-flight open sets
  // `scheduledSendsOpenInFlightRef` before its first await, so its own `Open`
  // does not read as unattached.
  useEffect(() => {
    if (!snapshot) return;
    if (snapshot.state.ui.scheduled_sends_list.kind !== "open") return;
    if (rightPanelMode === "scheduledMessages") return;
    if (scheduledSendsOpenInFlightRef.current) return;
    if (scheduledSendsReconcileInFlightRef.current) return;
    scheduledSendsReconcileInFlightRef.current = true;
    runInBackground(
      settleCommand(api.closeScheduledSendsList()).finally(() => {
        scheduledSendsReconcileInFlightRef.current = false;
      })
    );
  }, [api, rightPanelMode, settleCommand, snapshot]);
  // Opening Account Settings awaits focused-context cleanup before it sets the
  // panel mode. A later scope choice must invalidate that in-flight open, or a
  // settled cleanup would resurrect `userSettings` over the destination the
  // user actually selected. Track the latest requested scope, not the prop
  // captured when the open started.
  const settingsScopeIntentRef = useRef(settingsScope);
  settingsScopeIntentRef.current = settingsScope;
  const [viewportWidth, setViewportWidth] = useState(() => window.innerWidth);
  const [qaSendStatus, setQaSendStatus] = useState<QaSendSmokeStatus>("idle");
  // Issue #450: transient localized notice for recognized-but-unavailable
  // slash commands (e.g. /join, /invite), rendered above the composer that
  // owns the rejected target (main vs thread, keyed by the event's key).
  const [composerNotice, setComposerNotice] = useState<{
    key: TimelineKey;
    message: string;
  } | null>(null);
  const composerNoticeTimerRef = useRef<number | null>(null);
  const showComposerNotice = useCallback((key: TimelineKey, message: string) => {
    setComposerNotice({ key, message });
    if (composerNoticeTimerRef.current !== null) {
      window.clearTimeout(composerNoticeTimerRef.current);
    }
    composerNoticeTimerRef.current = window.setTimeout(() => {
      setComposerNotice(null);
      composerNoticeTimerRef.current = null;
    }, 4000);
  }, []);

  // #2541: the scheduled-sends panel can be open without an active room (Home
  // or Space scope), where the composer notice has nowhere to render. This
  // transient notice rides the scheduled list itself instead.
  const [scheduledSendNotice, setScheduledSendNotice] = useState<string | null>(null);
  const scheduledSendNoticeTimerRef = useRef<number | null>(null);
  const scheduledSendRequestIdsRef = useRef<Set<string>>(new Set());
  const scheduledSendRequestCleanupRef = useRef<Map<string, number>>(new Map());
  const scheduledSendCommandsInFlightRef = useRef(0);
  const bufferedInvalidSendStateIdsRef = useRef<Set<string>>(new Set());
  const showScheduledSendNotice = useCallback((message: string) => {
    setScheduledSendNotice(message);
    if (scheduledSendNoticeTimerRef.current !== null) {
      window.clearTimeout(scheduledSendNoticeTimerRef.current);
    }
    scheduledSendNoticeTimerRef.current = window.setTimeout(() => {
      setScheduledSendNotice(null);
      scheduledSendNoticeTimerRef.current = null;
    }, 6000);
  }, []);
  const rememberScheduledSendRequest = useCallback(
    (requestId: { connection_id: number; sequence: number } | undefined) => {
      if (!requestId) return;
      const key = scheduledSendRequestIdKey(requestId);
      if (bufferedInvalidSendStateIdsRef.current.delete(key)) {
        showScheduledSendNotice(t("composer.sendRefusedInvalidSendState"));
        return;
      }
      scheduledSendRequestIdsRef.current.add(key);
      const existing = scheduledSendRequestCleanupRef.current.get(key);
      if (existing !== undefined) window.clearTimeout(existing);
      const timer = window.setTimeout(() => {
        scheduledSendRequestIdsRef.current.delete(key);
        scheduledSendRequestCleanupRef.current.delete(key);
      }, 10000);
      scheduledSendRequestCleanupRef.current.set(key, timer);
    },
    [showScheduledSendNotice]
  );

  useEffect(() => {
    return () => {
      if (composerNoticeTimerRef.current !== null) {
        window.clearTimeout(composerNoticeTimerRef.current);
      }
      if (scheduledSendNoticeTimerRef.current !== null) {
        window.clearTimeout(scheduledSendNoticeTimerRef.current);
      }
      for (const timer of scheduledSendRequestCleanupRef.current.values()) {
        window.clearTimeout(timer);
      }
      scheduledSendRequestCleanupRef.current.clear();
      scheduledSendRequestIdsRef.current.clear();
      bufferedInvalidSendStateIdsRef.current.clear();
    };
  }, []);
  const [timelineDiagnostics, setTimelineDiagnostics] =
    useState<QaTimelineDiagnostics>(INITIAL_TIMELINE_DIAGNOSTICS);
  const timelineDiagnosticsRef = useRef<QaTimelineDiagnostics>(INITIAL_TIMELINE_DIAGNOSTICS);
  const [spaceMembersCancelFailure, setSpaceMembersCancelFailure] =
    useState<SpaceMemberFence | null>(null);
  const [spaceMembersRoleTransportFailure, setSpaceMembersRoleTransportFailure] =
    useState<SpaceMemberFence | null>(null);
  const [contextMenu, setContextMenu] = useState<ActiveContextMenu | null>(null);
  const [isBusy, setIsBusy] = useState(false);
  const [loginTransportError, setLoginTransportError] = useState<string | null>(null);
  const [primaryView, setPrimaryView] = useState<PrimaryView>("timeline");
  // #161: while the main pane is anchored to a jump-to-date event, the focused
  // timeline renders in the MAIN pane, so a focused-context right panel must be
  // closed. Search keeps its results panel open while the main pane anchors the
  // selected hit.
  const mainTimelineAnchorEventId =
    snapshot?.state.ui.navigation.main_timeline_anchor?.event_id ?? null;
  const eventNavigation = snapshot?.state.ui.navigation.event_navigation;
  useEffect(() => {
    // #1981: an in-place settle scrolls the live room timeline, so that view
    // must be the one on screen; the right panel keeps whatever it shows.
    if (eventNavigation?.kind === "inPlace") {
      setPrimaryView("timeline");
      return;
    }
    if (eventNavigation?.kind !== "anchored" && eventNavigation?.kind !== "liveFallback") {
      return;
    }
    setPrimaryView("timeline");
    updateRightPanelMode((current) =>
      rightPanelModeForEventNavigation(eventNavigation.source, current)
    );
  }, [eventNavigation]);
  // #1854: Core routes a navigation target that is a reply inside a thread into
  // the thread pane and settles that navigation as `idle`, so no anchored
  // event-navigation terminal reveals it. Reveal the pane Rust opened for the
  // active room, once per room/root, whatever source produced the navigation;
  // the renderer never classifies the target itself.
  const threadPaneIdentity = snapshot ? threadPaneIdentityForActiveRoom(snapshot) : null;
  const revealedThreadPaneRef = useRef<string | null>(null);
  useEffect(() => {
    if (!threadPaneIdentity) {
      // #1853: a closed pane forgets it was revealed, so the next opener (an
      // agent reply in this room, or a second navigation to the same thread)
      // reveals it again instead of staying silent.
      revealedThreadPaneRef.current = null;
      return;
    }
    if (threadPaneIdentity === revealedThreadPaneRef.current) {
      return;
    }
    revealedThreadPaneRef.current = threadPaneIdentity;
    setRightPanelMode("thread");
  }, [threadPaneIdentity]);
  useEffect(() => {
    const eventNavigationOwnsPresentation =
      eventNavigation?.kind === "anchored" || eventNavigation?.kind === "liveFallback";
    if (
      mainTimelineAnchorEventId &&
      rightPanelMode === "focusedContext" &&
      !eventNavigationOwnsPresentation
    ) {
      setRightPanelMode("closed");
    }
  }, [eventNavigation?.kind, mainTimelineAnchorEventId, rightPanelMode]);
  const homeSelection =
    snapshot?.state.ui.navigation.home_selection ?? DEFAULT_HOME_SELECTION;
  const [directorySearchDraft, setDirectorySearchDraft] = useState("");
  // Blank means the user's own homeserver directory.
  const [directoryServerDraft, setDirectoryServerDraft] = useState("");
  // #330: joining by address is its own Explore section, so it has its own
  // draft. Preview and join state stay Rust-owned; this notice only explains
  // input that never became a target.
  const [directoryAddressDraft, setDirectoryAddressDraft] = useState("");
  const [directoryAddressNotice, setDirectoryAddressNotice] = useState<
    "user" | "notRecognized" | null
  >(null);
  const [inviteActionError, setInviteActionError] = useState<{
    roomId: string;
    action: "accept" | "decline";
    kind: InviteActionFailureKind;
  } | null>(null);
  const [newDmDialogOpen, setNewDmDialogOpen] = useState(false);
  // #1494: the sender whose advisory dialog is open; the dialog owns its steps.
  const [senderDeviceAdvisoryTarget, setSenderDeviceAdvisoryTarget] = useState<{
    roomId: string;
    userId: string;
    senderDisplayLabel: string;
  } | null>(null);
  // #1702: the person a direct-message start found no chat with; React owns
  // only this confirmation's visibility, Core decides whether a chat exists.
  const [directMessageConfirmation, setDirectMessageConfirmation] = useState<{
    userId: string;
    name: string;
  } | null>(null);
  const [directMessageConfirmBusy, setDirectMessageConfirmBusy] = useState(false);
  const directMessageConfirmPendingRef = useRef(false);
  // Only the latest person-targeted lookup may open its chat or confirmation.
  const directMessageLookupRef = useRef(0);
  const [resetLocalDataConfirmOpen, setResetLocalDataConfirmOpen] = useState(false);
  const logoutConfirmationInFlightRef = useRef(false);
  const [diagnosticsOpen, setDiagnosticsOpen] = useState(false);
  const [secureBackupInspectionRetrying, setSecureBackupInspectionRetrying] = useState(false);
  const secureBackupInspectionRetryInFlightRef = useRef(false);
  const [diagnosticSample, setDiagnosticSample] = useState<{
    runtime: DiagnosticLogSnapshot;
    renderer: RendererContextDiagnostics;
  } | null>(null);
  // #2086: regaining the window is the moment a user expects the notice to be
  // gone. While Rust still reports a retryable blocking failure, ask it to
  // re-check — at most once per 15 seconds, and never more often than Rust's own
  // backoff. Rust still decides admission; a focus event cannot open sending.
  const secureBackupFocusRecheckAtRef = useRef(0);
  useEffect(() => {
    const recheckOnReturn = () => {
      if (document.visibilityState === "hidden") return;
      const domain = snapshotRef.current?.state.domain;
      if (!domain || domain.session.kind !== "ready") return;
      if (!domain.conversation_access.readable) return;
      if (!api.retrySecureBackupInspection) return;
      // A manual re-check is already running; a second command would make Rust
      // discard the settling inspection and look again.
      if (secureBackupInspectionRetryInFlightRef.current) return;
      const now = Date.now();
      if (
        !secureBackupFocusRecheckDue(
          domain.secure_backup_gate,
          secureBackupFocusRecheckAtRef.current,
          now
        )
      ) {
        return;
      }
      secureBackupFocusRecheckAtRef.current = now;
      void settleCommand(api.retrySecureBackupInspection()).catch(() => undefined);
    };
    window.addEventListener("focus", recheckOnReturn);
    document.addEventListener("visibilitychange", recheckOnReturn);
    return () => {
      window.removeEventListener("focus", recheckOnReturn);
      document.removeEventListener("visibilitychange", recheckOnReturn);
    };
    // `settleCommand` is a stable useCallback over `api`; both are the effect's
    // only inputs, so the listeners are not re-registered on every render.
  }, [api, settleCommand]);
  const displayDensity: DisplayDensity =
    snapshot?.state.domain.settings.values.appearance.density ?? "compact";
  const viewportSyncReporter = useMemo(() => createViewportSyncReporter(api), []);
  useEffect(() => {
    runInBackground(viewportSyncReporter("density_commit", displayDensity));
  }, [displayDensity, viewportSyncReporter]);
  useEffect(() => {
    const reportBrowserResize = () => {
      setViewportWidth(window.innerWidth);
      runInBackground(viewportSyncReporter("browser_resize", displayDensity));
    };
    window.addEventListener("resize", reportBrowserResize);
    return () => window.removeEventListener("resize", reportBrowserResize);
  }, [displayDensity, viewportSyncReporter]);
  const spaceLocalOverrides =
    snapshot?.state.ui.navigation.space_local_presentations ?? {};
  const [newDmDraftUserId, setNewDmDraftUserId] = useState("");
  const [inviteUserDialog, setInviteUserDialog] = useState<InviteUserDialogState>(null);
  const [inviteUserDialogVisible, setInviteUserDialogVisible] = useState(false);
  const [inviteUserDraftQuery, setInviteUserDraftQuery] = useState("");
  // Renderer-only lifetime across the room dialog and Space-panel views of the shared
  // Rust invite workflow. Newer open/query/reset intent invalidates older returned promises;
  // Rust remains the candidate/scope/operation owner.
  const inviteWorkflowLifetimeEpochRef = useRef(0);
  // React-local ephemeral state only: which create dialog is open and the
  // unsent name draft. The pending op status comes from the snapshot
  // (basic_operation); the created room/space identity comes from the API.
  const [createDialog, setCreateDialog] = useState<"room" | "space" | null>(null);
  const [createDraftName, setCreateDraftName] = useState("");
  const createDialogEpochRef = useRef(0);
  // A distinct access-editor lifetime per open create dialog (#1177); never 0.
  const createAccessSessionRef = useRef(0);
  const [createAccessSessionId, setCreateAccessSessionId] = useState(0);
  // The attempted address of a create that failed with AliasInUse (#1006),
  // kept with the localpart it applies to so an edit retires it.
  const [createRoomAliasCollision, setCreateRoomAliasCollision] = useState<
    (CreateRoomAddressConflict & { localpart: string }) | null
  >(null);
  const [createRoomDraftOptions, setCreateRoomDraftOptions] =
    useState<CreateRoomDialogOptions>(defaultCreateRoomDialogOptions);
  const [createRoomManualAlias, setCreateRoomManualAlias] = useState<string | null>(null);
  // #1007: which Space the Add existing room dialog targets, and the notice
  // for a room whose creation settled but whose Space link failed (both
  // presentation-only; the rows and outcomes are Rust-projected).
  const [addExistingRoomSpaceId, setAddExistingRoomSpaceId] = useState<string | null>(null);
  const [createdRoomLinkFailure, setCreatedRoomLinkFailure] = useState<{
    spaceId: string;
    spaceName: string;
    roomName: string;
    reason: OperationFailureKind;
  } | null>(null);
  // The add-rooms projection exists only for the active Space; leaving that
  // Space closes the dialog instead of showing another Space's rows.
  const activeSpaceIdForAddRooms = snapshot?.state.ui.navigation.active_space_id ?? null;
  useEffect(() => {
    setAddExistingRoomSpaceId((open) => (open && open !== activeSpaceIdForAddRooms ? null : open));
  }, [activeSpaceIdForAddRooms]);
  // #1416: the default address is the create session's random default, which
  // Rust holds on that session's draft; the room name never feeds it.
  const createRoomAddressDraftReady =
    snapshot?.state.domain.room_management.draft?.scope.kind === "create" &&
    snapshot.state.domain.room_management.draft.scope.sessionId === createAccessSessionId;
  const createRoomAddressPreview = useRoomAddressPreview(
    api, createAccessSessionId, createRoomManualAlias,
    snapshot?.state.domain.session.user_id ?? null, createRoomAddressDraftReady,
    createDialog === "room" && createAccessSessionId !== 0
  );
  // #1006: the advisory check follows the shown address after a short pause
  // in typing. Rust owns the lookup, its cancellation and stale-result
  // fencing; this effect only picks when to ask.
  const createRoomAvailabilityTarget =
    createDialog === "room" &&
    createRoomDraftOptions.visibility === "public" &&
    createRoomAddressPreview?.error === null &&
    createRoomAddressPreview.full_alias
      ? createRoomAddressPreview.localpart
      : null;
  const roomAddressAvailability = snapshot?.state.ui.room_address_availability ?? null;
  const previousRoomAddressCheckTargetRef = useRef<string | null>(null);
  useEffect(() => {
    const previousTarget = previousRoomAddressCheckTargetRef.current;
    previousRoomAddressCheckTargetRef.current = createRoomAvailabilityTarget;
    if (createRoomAvailabilityTarget === null) {
      // The dialog closed or the address stopped being checkable: always
      // cancel, so no lookup keeps running (Rust ignores a clear when idle).
      if (previousTarget !== null) {
        void api.clearRoomAddressAvailability().catch(() => undefined);
      }
      return;
    }
    const timer = window.setTimeout(() => {
      void api.checkRoomAddressAvailability(createRoomAvailabilityTarget).catch(() => undefined);
    }, ROOM_ADDRESS_CHECK_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
    // Only a new target (or leaving the check) starts a request.
  }, [api, createRoomAvailabilityTarget]);
  const shownRoomAddressAvailability =
    roomAddressAvailability &&
    roomAddressAvailability.kind !== "idle" &&
    createRoomAvailabilityTarget !== null &&
    roomAddressAvailability.full_alias === createRoomAddressPreview?.full_alias
      ? roomAddressAvailability
      : null;
  const displayedCreateRoomOptions = {
    ...createRoomDraftOptions,
    aliasLocalpart: createRoomManualAlias ?? createRoomAddressPreview?.localpart ?? ""
  };
  // #1177: the create dialog's access/history choices live in the Rust-owned
  // draft; the preview is the effective proposed tuple after Create's own
  // normalization. `invitedOnly` is no longer a separate control: the private
  // choices carry an explicit policy, so the effective submitted value is
  // always not-invite-only.
  const createRoomAccessScope = useMemo<RoomAccessDraftScope | null>(
    () =>
      createDialog === "room" && createAccessSessionId !== 0
        ? { kind: "create", sessionId: createAccessSessionId }
        : null,
    [createDialog, createAccessSessionId]
  );
  const createRoomAccessInput = useMemo<CreateRoomAccessPreviewInput>(
    () => ({
      visibility: createRoomDraftOptions.visibility,
      invitedOnly: false,
      encrypted: createRoomDraftOptions.encrypted,
      parentSpaceId: snapshot?.state.ui.navigation.active_space_id ?? null
    }),
    [
      createRoomDraftOptions.visibility,
      createRoomDraftOptions.encrypted,
      snapshot?.state.ui.navigation.active_space_id
    ]
  );
  // #1177: only this open dialog's own create session may show or consume its
  // draft; a stale draft from a previous lifetime is never rendered.
  const createRoomAccessDraft = useMemo(() => {
    const draft = snapshot?.state.domain.room_management.draft;
    return draft?.scope.kind === "create" && draft.scope.sessionId === createAccessSessionId
      ? draft
      : null;
  }, [snapshot?.state.domain.room_management.draft, createAccessSessionId]);
  // #1417: the draft revision is the create preview's selection key, so an
  // unrelated snapshot advance never blanks the shown details.
  const createRoomAccessPreview = useCreateRoomAccessPreview(
    api,
    createRoomAccessScope,
    createRoomAccessInput,
    `draft:${createRoomAccessDraft?.revision ?? "none"}`,
    snapshot?.state_generation,
    createDialog === "room"
  );
  const createRoomJoinedSpaces = useMemo(
    () => (snapshot?.state.domain.spaces ?? []).map((space) => ({
      id: space.space_id,
      name: space.display_name
    })),
    [snapshot?.state.domain.spaces]
  );
  const [reportDialog, setReportDialog] = useState<ReportDialogState | null>(null);
  const [reportReasonDraft, setReportReasonDraft] = useState("");
  const [timelineStore, setTimelineStore] = useState<TimelineStoreState>(createTimelineStore);
  const threadStoreDiagnosticSignaturesRef = useRef<Map<string, string>>(new Map());
  const focusedStoreDiagnosticSignaturesRef = useRef<Map<string, string>>(new Map());
  // QA lanes read DOM tokens from the window title, and those are computed
  // during an App render, so QA-title mode keeps the once-per-second render it
  // has always had. Normal sessions only pay for it while the dialog is open.
  const readUiLatencyDiagnostics = useUiLatencyDiagnostics({
    live: diagnosticsOpen || qaTitleEnabled()
  });
  const searchTimer = useRef<number | null>(null);
  const qaSendStarted = useRef(false);
  const qaSendPending = useRef(false);
  // #500: the send shortcut and the staging button share this path; one
  // staged-upload send in flight must not be re-entered (double Enter).
  const stagedUploadSendInFlightRef = useRef(false);
  const qaSendTargetRequested = useRef(false);
  const qaSendTargetSelectionRequested = useRef<string | null>(null);
  const qaSendBaselineErrorCount = useRef(0);
  const initialHomeSelectionApplied = useRef(false);
  const requestedAvatarMxcsRef = useRef<Set<string>>(new Set());
  const avatarOwnerResetRef = useRef(false);
  const avatarDemandsRef = useRef(
    new Map<
      string,
      {
        consumers: number;
        request: Promise<string | void>;
        requestSequence: string | null;
      }
    >()
  );
  const settingsMigrationInFlightRef = useRef(false);
  const navigationMigrationInFlightRef = useRef<Set<string>>(new Set());
  const legacyEmojiVocabulary = useLegacyEmojiVocabulary();

  useEffect(() => {
    if (!snapshot) return;
    const values = snapshot.state.domain.settings.values;
    const navigation = snapshot.state.ui.navigation;
    // #1035: only the settings import (which carries the legacy recent-emoji
    // list) waits for the emoji vocabulary; navigation never does. An
    // unavailable vocabulary imports the other settings without the emoji
    // list and keeps its storage key, so a later launch can still import it.
    const validEmojis =
      legacyEmojiVocabulary.kind === "ready" ? legacyEmojiVocabulary.emojis : null;
    const migration = readBrowserLegacyPreferenceMigration(validEmojis, values);
    if (!migration) return;

    if (legacyEmojiVocabulary.kind === "loading") {
      // Settings import waits; the navigation import below does not.
    } else if (
      values.legacy_frontend_preferences_imported &&
      !settingsMigrationInFlightRef.current
    ) {
      removeBrowserLegacyPreferenceKeys(LEGACY_SETTINGS_KEYS_WITHOUT_RECENT_EMOJIS);
      if (browserHasLegacyRecentEmojis()) {
        const followUp = legacyRecentEmojiFollowUp(migration, validEmojis, values.composer);
        if (followUp.kind === "remove") {
          removeBrowserLegacyPreferenceKeys([LEGACY_PREFERENCE_KEYS.recentEmojis]);
        } else if (followUp.kind === "import") {
          // Rust's legacy import is one-shot and already recorded, so the
          // deferred list goes through an ordinary settings update.
          settingsMigrationInFlightRef.current = true;
          void settleCommandSnapshot(api.updateSettings({ composer: followUp.composer }))
            .then((next) => {
              const confirmed = next.state.domain.settings.values.composer.recent_emojis;
              if (
                JSON.stringify(confirmed) === JSON.stringify(followUp.composer.recent_emojis)
              ) {
                removeBrowserLegacyPreferenceKeys([LEGACY_PREFERENCE_KEYS.recentEmojis]);
              }
            })
            .finally(() => {
              settingsMigrationInFlightRef.current = false;
            });
        }
      }
    } else {
      const keys = keysPresentInMigration(migration, LEGACY_SETTINGS_KEYS);
      if (keys.length > 0 && !settingsMigrationInFlightRef.current) {
        settingsMigrationInFlightRef.current = true;
        void settleCommandSnapshot(api.importLegacySettings(migration.settingsPatch))
          .then((next) => {
            const confirmed = next.state.domain.settings.values;
            if (
              confirmed.legacy_frontend_preferences_imported &&
              legacySettingsPatchMatches(confirmed, migration.settingsPatch)
            ) {
              removeBrowserLegacyPreferenceKeys(keys);
            }
          })
          .finally(() => {
            settingsMigrationInFlightRef.current = false;
          });
      }
    }

    const account = readyComposerDraftAccountOwner(snapshot);
    if (!account) return;
    const accountKey = composerDraftAccountOwnerKey(account);
    if (
      navigation.legacy_frontend_preferences_imported &&
      !navigationMigrationInFlightRef.current.has(accountKey)
    ) {
      removeBrowserLegacyPreferenceKeys(LEGACY_NAVIGATION_KEYS);
    } else if (
      migration.navigationImport &&
      !navigationMigrationInFlightRef.current.has(accountKey)
    ) {
      const keys = keysPresentInMigration(migration, LEGACY_NAVIGATION_KEYS);
      if (keys.length === 0) return;
      navigationMigrationInFlightRef.current.add(accountKey);
      void settleCommandSnapshot(api.updateNavigationPreference(migration.navigationImport))
        .then((next) => {
          const confirmed = next.state.ui.navigation;
          if (
            confirmed.legacy_frontend_preferences_imported &&
            legacyNavigationImportMatches(confirmed, migration.navigationImport!)
          ) {
            removeBrowserLegacyPreferenceKeys(keys);
          }
        })
        .finally(() => {
          navigationMigrationInFlightRef.current.delete(accountKey);
        });
    }
  }, [snapshot, legacyEmojiVocabulary]);

  function setDisplayDensity(density: DisplayDensity) {
    const appearance = snapshotRef.current?.state.domain.settings.values.appearance;
    if (!appearance) return;
    settleCommandInBackground(api.updateSettings({ appearance: { ...appearance, density } }));
  }

  function updateSpaceLocalOverride(
    spaceId: string,
    presentation: SpaceLocalPresentation | null
  ) {
    // Returned so Space info can show this change's admission result in place (#1008).
    return settleCommand(
      api.updateNavigationPreference({
        kind: "setSpacePresentation",
        space_id: spaceId,
        presentation
      })
    );
  }
  const qaSendBaselineTimelineItems = useRef(0);
  const panelDiagnosticRef = useRef<string | null>(null);
  // Page-lifetime renderer intent only: Rust owns privacy-safe diagnostic content, while this
  // epoch orders overlapping requests to open the one dialog. It deliberately survives account
  // replacement because the diagnostic DTO is global/runtime and composes with current AppState.
  const diagnosticsOpenIntentEpochRef = useRef(0);
  const typingSignalRef = useRef<{ roomId: string | null; isTyping: boolean }>({
    roomId: null,
    isTyping: false
  });
  const searchInputRef = useRef<HTMLInputElement>(null);
  const loginPasswordRef = useRef<HTMLInputElement>(null);
  const recoverySecretRef = useRef<HTMLInputElement>(null);
  // Renderer-only demand ownership: load refs dedupe mount-effect dispatch while Rust has no
  // settings-load Pending projection; request epochs fence same-target panel/profile intents.
  // Rust remains the settings/request-terminal owner. A current rejection releases only its
  // matching target marker so a later panel transition can retry without duplicate in-flight work.
  const roomSettingsLoadRef = useRef<string | null>(null);
  const roomSettingsRequestRef = useRef(0);
  const spaceSettingsLoadRef = useRef<string | null>(null);
  const spaceSettingsRequestRef = useRef(0);
  // Renderer-only navigation intent begins before async composer draining and command submission.
  // These epochs stop an older drain/result/view continuation after a newer click; Rust owns every
  // submitted SelectRoom/SelectSpace command and projected terminal.
  const roomNavigationIntentEpochRef = useRef(0);
  const spaceNavigationIntentEpochRef = useRef(0);
  // Renderer-only Space-members demand: Rust owns the projection and request/generation
  // admission; this epoch owns same-target panel intent and the single record coalesces the gap
  // before Rust's Loading projection arrives. The record is bounded and full-account scoped.
  const spaceMembersPanelOpenIntentEpochRef = useRef(0);
  const spaceMembersLoadDemandRef = useRef<SpaceMembersLoadDemand | null>(null);
  // Renderer-only latest transport-failure presentation. Rust owns cancellation request
  // admission/settlement; success is gated by the separate Space navigation epoch.
  const spaceMembersCancelFailureEpochRef = useRef(0);
  const spaceMembersRoleFailureEpochRef = useRef(0);
  const appTimelineTransport = useMemo<TimelineTransport | null>(() => {
    if (!accountTimelineTransport) {
      return null;
    }
    return {
      ...accountTimelineTransport,
      async pinEvent(roomId: string, eventId: string) {
        await settleCommand(api.pinEvent(roomId, eventId));
      },
      async unpinEvent(roomId: string, eventId: string) {
        await settleCommand(api.unpinEvent(roomId, eventId));
      },
      async saveMessage(roomId: string, eventId: string) {
        await settleCommand(api.saveMessage(roomId, eventId));
      },
      async unsaveMessage(roomId: string, eventId: string) {
        await settleCommand(api.unsaveMessage(roomId, eventId));
      },
      async openAtTimestamp(roomId: string, timestampMs: number) {
        await settleCommand(api.openTimelineAtTimestamp(roomId, timestampMs));
        // #161: jump-to-date renders the focused timeline in the MAIN pane
        // (via navigation.main_timeline_anchor), not the right panel. Explicitly
        // close the right panel so an already-open focused-context/search panel
        // does not linger over the anchored main timeline.
        setPrimaryView("timeline");
        setRightPanelMode("closed");
      }
    };
  }, [accountTimelineTransport, api, settleCommand]);
  const appendDiagnosticLog = useCallback((entry: TimelineDiagnosticLogEntry) => {
    diagnosticLogBuffer.append(entry);
  }, [diagnosticLogBuffer]);
  /**
   * #1953: a room, Space, account, or Home surface the user picks now is newer
   * than an activation still waiting for its account's ready snapshot. Retire
   * the activation so a late snapshot cannot navigate away from the selection.
   *
   * Only an input the user produced counts for a room or Space selection: a
   * programmatic one is a restored or settled projection (the initial Home
   * restore), not a newer intent.
   *
   * shortcut: event-navigation commands (activity rows, search results, pinned
   * events, reply quotes) do not retire it; #1953 scopes retirement to the
   * selection surface. Add them here when a stale click overrides one of them.
   */
  function retireDeferredNotificationActivation(
    input: import("./backend/desktopApi").NavigationInput
  ): void {
    if (input === "programmatic" || !pendingNotificationActivation) {
      return;
    }
    appendDiagnosticLog({
      timestampMs: Date.now(),
      source: "attention.notification_activation",
      message: "stage=retired reason=newer_navigation"
    });
    onNotificationActivationConsumed(pendingNotificationActivation);
  }
  const appendComposerSubmitDiagnostic = useCallback(
    (surface: "main" | "thread", stage: string, details: string) => {
      appendDiagnosticLog({
        timestampMs: Date.now(),
        source: "composer.submit",
        message: `stage=${stage} surface=${surface} layer=app ${details}`
      });
    },
    [appendDiagnosticLog]
  );
  const updateTimelineDiagnostics = useCallback((diagnostics: TimelineDiagnostics) => {
    if (timelineDiagnosticsEqual(timelineDiagnosticsRef.current, diagnostics)) {
      return;
    }
    timelineDiagnosticsRef.current = diagnostics;
    appendDiagnosticLog({
      timestampMs: Date.now(),
      source: "timeline",
      message: timelineDiagnosticsLogMessage(diagnostics)
    });
    setTimelineDiagnostics(diagnostics);
  }, [appendDiagnosticLog]);
  const appendPanelDiagnosticLog = useCallback((message: string) => {
    appendDiagnosticLog({
      timestampMs: Date.now(),
      source: "panel",
      message
    });
  }, [appendDiagnosticLog]);
  const appendSpaceMembersDiagnosticLog = useCallback((message: string) => {
    appendDiagnosticLog({
      timestampMs: Date.now(),
      source: "ui.space_members_panel",
      message
    });
  }, [appendDiagnosticLog]);
  const ensureSpaceMembersLoaded = useCallback(
    (fence: SpaceMemberFence): Promise<DesktopSnapshot | null> => {
      if (!spaceMembersSnapshotMatches(snapshotRef.current, fence)) {
        return Promise.resolve(null);
      }

      const key = spaceMembersLoadDemandKey(fence);
      const current = spaceMembersLoadDemandRef.current;
      if (current?.key === key) {
        return current.promise ?? Promise.resolve(snapshotRef.current);
      }

      let demand: SpaceMembersLoadDemand;
      const request = settleCommandSnapshot(
        api.loadSpaceMembers(fence.spaceId, fence.generation)
      ).then((nextSnapshot) => {
        if (
          spaceMembersLoadDemandRef.current !== demand ||
          !spaceMembersSnapshotMatches(snapshotRef.current, fence) ||
          !spaceMembersSnapshotMatches(nextSnapshot, fence)
        ) {
          return null;
        }
        return nextSnapshot;
      });
      demand = { key, promise: request };
      spaceMembersLoadDemandRef.current = demand;
      request.then(
        (nextSnapshot) => {
          if (spaceMembersLoadDemandRef.current === demand) {
            spaceMembersLoadDemandRef.current = nextSnapshot ? { key, promise: null } : null;
          }
        },
        () => {
          if (spaceMembersLoadDemandRef.current === demand) {
            spaceMembersLoadDemandRef.current = null;
          }
        }
      );
      return request;
    },
    [setSnapshot]
  );
  const attentionSummary = snapshot
    ? desktopAttentionSummary(snapshot.state.domain.native_attention)
    : null;
  const safeAttentionSummary =
    attentionSummary ?? {
      unreadTotal: 0,
      badgeCount: 0,
      notificationKind: "none" as const,
      titleHint: null,
      qaTitleToken: "unread=0 badge=0 notify=none"
    };
  const timelineRoomId = snapshot?.state.ui.timeline.room_id ?? null;
  const snapshotComposerDocument =
    snapshot?.state.ui.timeline.composer.document ??
    documentFromText(snapshot?.state.ui.timeline.composer.draft ?? "");
  const currentComposerAccount = readyComposerDraftAccountOwner(snapshot);
  const accountOwnerKey = currentComposerAccount
    ? composerDraftAccountOwnerKey(currentComposerAccount)
    : "no-account";
  const mainComposerOverlay = mainComposerOverlayRef.current;
  const mainAssistantDraft = snapshot?.state.ui.timeline.composer.assistant_draft ?? null;
  const activeMainComposerOverlay =
    timelineRoomId &&
    mainComposerOverlay?.scope.target.kind === "main" &&
    mainComposerOverlay.scope.target.room_id === timelineRoomId &&
    mainComposerOverlay.scope.account.homeserver === currentComposerAccount?.homeserver &&
    mainComposerOverlay.scope.account.user_id === currentComposerAccount?.userId &&
    mainComposerOverlay.scope.account.device_id === currentComposerAccount?.deviceId
      ? mainComposerOverlay
      : null;
  // #1644: an assistant-staged draft replaces only an empty, older overlay.
  const mainAssistantDecision = assistantDraftOverlayDecision(
    activeMainComposerOverlay,
    mainAssistantDraft
  );
  const composerDocument =
    activeMainComposerOverlay && overlayIsShown(mainAssistantDecision)
      ? activeMainComposerOverlay.document
      : snapshotComposerDocument;
  const mainComposerDraftImeKey = [accountOwnerKey, "main", timelineRoomId ?? "no-room",
    snapshot?.state.ui.timeline.composer.last_accepted_clear_revision ??
      COMPOSER_DRAFT_REVISION_ZERO,
    mainAssistantDraft?.revision ?? ""
  ].join("\u0000");
  const activeThreadState = snapshot?.state.ui.thread;
  const activeThreadTarget: ComposerTarget | null =
    activeThreadState?.kind === "open" &&
    activeThreadState.room_id &&
    activeThreadState.root_event_id
      ? {
          kind: "thread",
          room_id: activeThreadState.room_id,
          root_event_id: activeThreadState.root_event_id
        }
      : null;
  const activeThreadScope =
    currentComposerAccount && activeThreadTarget
      ? composerDraftScope(currentComposerAccount, activeThreadTarget)
      : null;
  const threadComposerOverlay = threadComposerOverlayRef.current;
  const threadAssistantDraft =
    activeThreadState?.kind === "open" ? activeThreadState.composer?.assistant_draft ?? null : null;
  const activeThreadComposerOverlay =
    activeThreadScope &&
    threadComposerOverlay &&
    composerDraftScopesEqual(activeThreadScope, threadComposerOverlay.scope)
      ? threadComposerOverlay
      : null;
  const threadAssistantDecision = assistantDraftOverlayDecision(
    activeThreadComposerOverlay,
    threadAssistantDraft
  );
  const threadComposerDocumentOverride =
    activeThreadComposerOverlay && overlayIsShown(threadAssistantDecision)
      ? activeThreadComposerOverlay.document
      : undefined;
  const threadComposerDraftImeKey =
    activeThreadState?.kind === "open" && activeThreadState.composer
      ? [
          accountOwnerKey,
          "thread",
          activeThreadState.room_id,
          activeThreadState.root_event_id,
          activeThreadState.composer.last_accepted_clear_revision,
          threadAssistantDraft?.revision ?? ""
        ].join("\u0000")
      : undefined;
  // #1644: settle the overlay against a newly staged assistant draft. An empty
  // overlay retires so the staged text stays shown; text the user typed while
  // the draft landed is re-persisted above it and the marker is dismissed.
  // Neither path moves focus or changes the selected room.
  useEffect(() => {
    settleAssistantDraftOverlay("main", activeMainComposerOverlay, mainAssistantDecision);
    settleAssistantDraftOverlay("thread", activeThreadComposerOverlay, threadAssistantDecision);
  }, [
    mainAssistantDraft?.revision,
    threadAssistantDraft?.revision,
    mainAssistantDecision,
    threadAssistantDecision
  ]);
  const stagedUploads = snapshot?.state.ui.timeline.staged_uploads ?? [];
  const retainedTimelineKeyIds = useMemo(
    () => retainedTimelineStoreKeyIds(snapshot),
    [snapshot]
  );
  const retainedTimelineKeyIdsRef = useRef(retainedTimelineKeyIds);
  retainedTimelineKeyIdsRef.current = retainedTimelineKeyIds;
  const currentTimelineStoreSessionKey = timelineStoreSessionKey(snapshot);
  const timelineStoreSessionKeyRef = useRef(currentTimelineStoreSessionKey);
  const timelineStoreContextValue = useMemo(
    () =>
      appTimelineTransport
        ? { store: timelineStore, setStore: setTimelineStore }
        : null,
    [appTimelineTransport, timelineStore]
  );

  useEffect(() => {
    if (timelineStoreSessionKeyRef.current === currentTimelineStoreSessionKey) {
      return;
    }
    timelineStoreSessionKeyRef.current = currentTimelineStoreSessionKey;
    threadStoreDiagnosticSignaturesRef.current.clear();
    focusedStoreDiagnosticSignaturesRef.current.clear();
    setTimelineStore(createTimelineStore());
  }, [currentTimelineStoreSessionKey]);

  useEffect(() => {
    setTimelineStore((current) => pruneTimelineStore(current, retainedTimelineKeyIds));
  }, [retainedTimelineKeyIds]);

  useEffect(() => {
    if (!snapshot) {
      return;
    }
    const effectiveMode = effectiveRightPanelModeForSnapshot(rightPanelMode, snapshot);
    const token = [
      `mode=${effectiveMode}`,
      `requested=${rightPanelMode}`,
      `thread=${snapshot.state.ui.thread.kind}`,
      `threads=${snapshot.state.ui.threads_list.kind}`
    ].join(" ");
    if (panelDiagnosticRef.current === token) {
      return;
    }
    panelDiagnosticRef.current = token;
    appendPanelDiagnosticLog(token);
  }, [
    appendPanelDiagnosticLog,
    rightPanelMode,
    snapshot?.state.ui.thread.kind,
    snapshot?.state.ui.threads_list.kind
  ]);

  useEffect(() => {
    if (snapshot?.state.ui.timeline.room_id) {
      return;
    }
    timelineDiagnosticsRef.current = INITIAL_TIMELINE_DIAGNOSTICS;
    setTimelineDiagnostics((current) =>
      current.visibleItems === 0 &&
      current.downloadedItems === 0 &&
      current.backfill === "unknown" &&
      current.avatarMxcItems === 0 &&
      current.avatarReadyItems === 0 &&
      current.avatarPendingItems === 0 &&
      current.avatarFailedItems === 0 &&
      current.avatarMissingItems === 0 &&
      current.avatarRenderedImages === 0 &&
      current.avatarBrokenImages === 0
        ? current
        : INITIAL_TIMELINE_DIAGNOSTICS
    );
  }, [snapshot?.state.ui.timeline.room_id]);

  const cancelAvatarDemandRequest = useCallback((mxcUri: string, requestSequence: string) => {
    if (!accountTimelineTransport?.cancelAvatarThumbnail) return;
    void accountTimelineTransport.cancelAvatarThumbnail(mxcUri, requestSequence).catch(() => undefined);
  }, [accountTimelineTransport]);

  const releaseAvatarDemand = useCallback(
    (mxcUri: string) => {
      const normalizedMxcUri = mxcUri.trim();
      const entry = avatarDemandsRef.current.get(normalizedMxcUri);
      if (!entry) return;
      entry.consumers -= 1;
      if (entry.consumers > 0) return;
      avatarDemandsRef.current.delete(normalizedMxcUri);
      const cancelWhenKnown = (requestSequence: string | void) => {
        if (typeof requestSequence === "string") {
          cancelAvatarDemandRequest(normalizedMxcUri, requestSequence);
        }
      };
      if (entry.requestSequence !== null) {
        cancelWhenKnown(entry.requestSequence);
      } else {
        void entry.request.then(cancelWhenKnown, () => undefined);
      }
    },
    [cancelAvatarDemandRequest]
  );

  const cancelAllAvatarDemands = useCallback(() => {
    const entries = [...avatarDemandsRef.current.entries()];
    avatarDemandsRef.current.clear();
    for (const [mxcUri, entry] of entries) {
      if (entry.requestSequence !== null) {
        cancelAvatarDemandRequest(mxcUri, entry.requestSequence);
      } else {
        void entry.request.then(
          (requestSequence) => {
            if (typeof requestSequence === "string") {
              cancelAvatarDemandRequest(mxcUri, requestSequence);
            }
          },
          () => undefined
        );
      }
    }
  }, [cancelAvatarDemandRequest]);

  const acquireAvatarDemand = useCallback((mxcUri: string): Promise<string | void> => {
    const normalizedMxcUri = mxcUri.trim();
    if (!normalizedMxcUri || !accountTimelineTransport?.downloadAvatarThumbnail) {
      return Promise.resolve();
    }
    const existing = avatarDemandsRef.current.get(normalizedMxcUri);
    if (existing) {
      existing.consumers += 1;
      return existing.request;
    }

    const entry = {
      consumers: 1,
      request: Promise.resolve() as Promise<string | void>,
      requestSequence: null as string | null
    };
    const request = Promise.resolve(accountTimelineTransport.downloadAvatarThumbnail(normalizedMxcUri))
      .then((requestSequence) => {
        entry.requestSequence = typeof requestSequence === "string" ? requestSequence : null;
        return requestSequence;
      })
      .catch((error) => {
        if (avatarDemandsRef.current.get(normalizedMxcUri) === entry) {
          avatarDemandsRef.current.delete(normalizedMxcUri);
        }
        throw error;
      });
    entry.request = request;
    avatarDemandsRef.current.set(normalizedMxcUri, entry);
    return request;
  }, [accountTimelineTransport]);

  useEffect(() => {
    if (!snapshot || !accountTimelineTransport?.downloadAvatarThumbnail) {
      requestedAvatarMxcsRef.current.clear();
      cancelAllAvatarDemands();
      return;
    }
    // #116 perf gate: avatar downloads are disabled by default to prevent the
    // AccountActor command flood that froze room selection.
    if (!AVATAR_THUMBNAIL_DOWNLOADS_ENABLED) return;
    if (avatarOwnerResetRef.current) {
      cancelAllAvatarDemands();
      requestedAvatarMxcsRef.current.clear();
      avatarOwnerResetRef.current = false;
    }

    const previousRequestedMxcUris = requestedAvatarMxcsRef.current;
    const plan = planSnapshotAvatarThumbnailRequests(snapshot, previousRequestedMxcUris);
    for (const mxcUri of previousRequestedMxcUris) {
      if (!plan.requestedMxcUris.has(mxcUri)) releaseAvatarDemand(mxcUri);
    }
    requestedAvatarMxcsRef.current = plan.requestedMxcUris;

    for (const mxcUri of plan.requestMxcUris) {
      void acquireAvatarDemand(mxcUri).catch(() => {
        requestedAvatarMxcsRef.current.delete(mxcUri);
      });
    }
  }, [accountTimelineTransport, acquireAvatarDemand, cancelAllAvatarDemands, releaseAvatarDemand, snapshot]);

  const requestMemberAvatarThumbnail = useCallback(
    (mxcUri: string): Promise<() => void> => {
      if (!AVATAR_THUMBNAIL_DOWNLOADS_ENABLED || !accountTimelineTransport?.downloadAvatarThumbnail) {
        return Promise.resolve(() => undefined);
      }
      const normalizedMxcUri = mxcUri.trim();
      const request = acquireAvatarDemand(normalizedMxcUri);
      let released = false;
      const release = () => {
        if (released) return;
        released = true;
        releaseAvatarDemand(normalizedMxcUri);
      };
      return request.then(
        () => release,
        (error) => {
          release();
          throw error;
        }
      );
    },
    [accountTimelineTransport, acquireAvatarDemand, releaseAvatarDemand]
  );

  // #1505: the page Account Settings opens on; any close returns it to Account.
  const [accountSettingsCategory, setAccountSettingsCategory] =
    useState<SettingsCategoryId>("account");
  useEffect(() => {
    if (settingsScope === null) setAccountSettingsCategory("account");
  }, [settingsScope]);

  function requestSettingsScope(scope: "account" | "app" | null): void {
    settingsScopeIntentRef.current = scope;
    onSettingsScopeChange(scope);
  }

  // The account surface closes the focused context asynchronously; guard the
  // late panel-mode write so it cannot override a newer App Settings request.
  function openAccountSettings(category: SettingsCategoryId = "account"): void {
    setAccountSettingsCategory(category);
    settingsScopeIntentRef.current = "account";
    onSettingsScopeChange("account");
    runInBackground(setRightPanelModeClosingFocusedContext(
      "userSettings",
      () => settingsScopeIntentRef.current === "account"
    ));
  }

  function handleShortcutAction(shortcutId: string): boolean {
    switch (shortcutId) {
      case "showHelp":
        onShowHelp();
        return true;
      case "openAccountSettings":
        openAccountSettings();
        return true;
      case "openAppSettings":
        requestSettingsScope("app");
        return true;
      case "logout":
        runInBackground(requestLogout());
        return true;
      case "searchInRoom":
        setSearchScope("currentRoom");
        searchInputRef.current?.focus();
        return true;
      case "filterRooms":
        setSearchScope("allRooms");
        searchInputRef.current?.focus();
        return true;
      case "toggleRightPanel":
        runInBackground(
          setRightPanelModeClosingFocusedContext(
            rightPanelMode === "closed" ? "roomInfo" : "closed"
          )
        );
        return true;
      case "toggleFullscreen":
        runInBackground(windowDialogPort.toggleFullscreen());
        return true;
      case "zoomIn":
      case "zoomOut":
      case "resetZoom":
        if (!isTauriRuntime()) return false;
        runInBackground(windowDialogPort.changeZoom(
          shortcutId === "zoomIn" ? "in" : shortcutId === "zoomOut" ? "out" : "reset"
        ));
        return true;
      default:
        return false;
    }
  }

  shortcutHandler.register(handleShortcutAction);

  function openContextMenu(
    event: MouseEvent<HTMLElement>,
    target: ContextMenuTarget,
    items: ContextMenuItem[]
  ) {
    if (!items.length) {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    setContextMenu({
      x: event.clientX,
      y: event.clientY,
      target,
      items
    });
  }

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    const stateUpdates = createStateUpdateConsumer({
      applySnapshot: setSnapshot,
      applyDelta: (delta) =>
        applyAppStoreDelta({
          generation: delta.generation,
          changed: delta.changed
        }),
      resetTimeline: () => {
        setTimelineStore((current) =>
          pruneTimelineStore(
            applyGlobalResync(current),
            retainedTimelineKeyIdsRef.current
          )
        );
      },
      resyncSnapshot: () => api.resyncSnapshot(accountTabId ?? undefined)
    });
    const listenerReady = desktopEventPort.listenStateUpdates((payload) => {
      if (accountTabId !== null && payload.account_tab_id && payload.account_tab_id !== accountTabId) {
        return;
      }
      stateUpdates.receive(payload);
    });
    runInBackground(
      listenerReady.then((dispose) => {
        if (disposed) {
          dispose();
        } else {
          unlisten = dispose;
        }
      })
    );
    setIsBusy(true);
    // #2626: a renderer that replaced a recreated WebView catches up through
    // the snapshot + timeline replay path, like a detected gap.
    const loadInitialSnapshot = () =>
      webviewRecreateBoot.pending()
        ? api.resyncSnapshot(accountTabId ?? undefined)
        : api.getSnapshot(accountTabId ?? undefined);
    const initialSnapshot = isTauriRuntime()
      ? listenerReady.then(loadInitialSnapshot)
      : loadInitialSnapshot();
    void initialSnapshot
      .then((snapshot) => {
        if (disposed) return;
        stateUpdates.initialize(snapshot);
        const thread = snapshot.state.ui.thread;
        webviewRecreateBoot.snapshotApplied({
          roomId: snapshot.state.ui.timeline.room_id,
          threadRootEventId: thread?.kind === "open" ? thread.root_event_id : null
        });
      })
      .catch(() => {
        if (!disposed) {
          webviewRecreateBoot.snapshotFailed();
          stateUpdates.recoverInitial();
        }
      })
      .finally(() => {
        if (!disposed) setIsBusy(false);
      });

    return () => {
      disposed = true;
      stateUpdates.dispose();
      unlisten?.();
    };
  }, [accountTabId, api, setSnapshot]);


  useEffect(() => {
    const openDiagnostics = () => { void openDiagnosticsActionRef.current(); };
    const updateSettings = (patch: SettingsPatch) => appSettingsUpdateRef.current(patch);
    onRegisterOpenDiagnostics(openDiagnostics);
    onRegisterAppSettingsUpdater(updateSettings);
    onRegisterGifPickerCommandRunner(settleCommand);
    return () => {
      onRegisterOpenDiagnostics(null);
      onRegisterAppSettingsUpdater(null);
      onRegisterGifPickerCommandRunner(null);
    };
  }, [onRegisterAppSettingsUpdater, onRegisterGifPickerCommandRunner, onRegisterOpenDiagnostics, settleCommand]);

  useEffect(() => {
    return () => {
      clearAllComposerDraftPersistTimers();
      composerDraftLifecycleRegistryRef.current?.revokeRendererGeneration();
    };
  }, []);

  useEffect(() => {
    const roomId = snapshot?.state.ui.timeline.room_id ?? null;
    const previous = typingSignalRef.current;

    if (previous.roomId && previous.roomId !== roomId && previous.isTyping) {
      void api.setTyping(previous.roomId, false).catch(() => undefined);
    }

    if (previous.roomId !== roomId) {
      typingSignalRef.current = { roomId, isTyping: false };
    }
  }, [snapshot?.state.ui.timeline.room_id]);

  useEffect(() => {
    const theme = snapshot?.state.domain.settings.values.appearance.theme ?? "system";
    if (theme === "system") {
      delete document.documentElement.dataset.theme;
      return;
    }
    document.documentElement.dataset.theme = theme;
  }, [snapshot?.state.domain.settings.values.appearance.theme]);

  useEffect(() => {
    if (!snapshot) {
      return;
    }

    const profile = snapshot.state.domain.locale_profile;
    document.documentElement.lang = profile.lang;
    document.documentElement.dir = profile.dir;
    document.documentElement.dataset.catalogLocale = profile.catalog_locale;
    document.documentElement.dataset.pseudoLocale = profile.pseudo_locale;
    document.documentElement.dataset.platform = profile.platform;
  }, [
    snapshot?.state.domain.locale_profile.lang,
    snapshot?.state.domain.locale_profile.dir,
    snapshot?.state.domain.locale_profile.catalog_locale,
    snapshot?.state.domain.locale_profile.pseudo_locale,
    snapshot?.state.domain.locale_profile.platform
  ]);

  useEffect(() => {
    if (!snapshot) {
      return;
    }

    const profile = snapshot.state.domain.typography_profile;
    document.documentElement.dataset.uiFont = profile.font;
    document.documentElement.dataset.emojiFont = profile.emoji;
    document.documentElement.dataset.fontAsset = profile.font_asset;
    document.documentElement.dataset.emojiAsset = profile.emoji_asset;
  }, [
    snapshot?.state.domain.typography_profile.font,
    snapshot?.state.domain.typography_profile.emoji,
    snapshot?.state.domain.typography_profile.font_asset,
    snapshot?.state.domain.typography_profile.emoji_asset
  ]);

  useEffect(() => {
    if (!snapshot) {
      return;
    }

    if (searchTimer.current) {
      window.clearTimeout(searchTimer.current);
    }

    searchTimer.current = window.setTimeout(() => {
      runInBackground(runSearch(searchQuery, searchScope));
    }, 120);

    return () => {
      if (searchTimer.current) {
        window.clearTimeout(searchTimer.current);
      }
    };
  }, [
    searchQuery,
    searchScope,
    snapshot?.state.ui.navigation.active_room_id,
    snapshot?.state.ui.navigation.active_space_id
  ]);

  const attentionWindowTitle = snapshot
    ? qaTitleEnabled()
      ? qaWindowTitle(
          snapshot,
          effectiveRightPanelModeForSnapshot(rightPanelMode, snapshot),
          qaSendStatus,
          [
            ...qaSendSmokeTargetDiagnosticTokens(snapshot, qaSendSmokeTargetUserId()),
            ...qaTimelineDiagnosticTokens(timelineDiagnostics),
            ...qaDomDiagnosticTokens(qaRenderedDomDiagnostics())
          ]
        )
      : desktopAttentionWindowTitle("Koushi", safeAttentionSummary)
    : qaTitleEnabled()
      ? "koushi-desktop qa session=booting"
      : "Koushi";
  useDesktopAttentionEffects({
    accountTabId,
    snapshot,
    attentionWindowTitle,
    safeAttentionSummary,
    aggregateBadgeCount: accountTabs?.badgeCount,
    appendDiagnosticLog,
    onNotificationActivated
  });

  useEffect(() => {
    const message = qaSendSmokeMessage();
    const targetUserId = qaSendSmokeTargetUserId();
    const targetRoom =
      targetUserId && snapshot ? qaSendSmokeTargetRoom(snapshot, targetUserId) : null;
    const targetRoomIsSelected =
      !targetUserId ||
      (targetRoom !== null && snapshot?.state.ui.timeline.room_id === targetRoom.room_id);
    if (
      !message ||
      !snapshot ||
      qaSendStarted.current ||
      !targetRoomIsSelected ||
      !qaSendSmokeCanStart(snapshot)
    ) {
      if (
        message &&
        targetUserId &&
        snapshot &&
        !qaSendStarted.current &&
        snapshot.state.domain.session.kind === "ready" &&
        snapshot.state.ui.errors.length === 0
      ) {
        if (!targetRoom && !qaSendTargetRequested.current) {
          qaSendTargetRequested.current = true;
          void api.startDirectMessage(targetUserId, true).then(applyCommandReceipt).catch(() => {
            qaSendPending.current = false;
            setQaSendStatus("failed");
          });
          return;
        }
        if (
          targetRoom &&
          snapshot.state.ui.timeline.room_id !== targetRoom.room_id &&
          qaSendTargetSelectionRequested.current !== targetRoom.room_id
        ) {
          qaSendTargetSelectionRequested.current = targetRoom.room_id;
          void selectRoom(targetRoom.room_id).catch(() => {
            qaSendPending.current = false;
            setQaSendStatus("failed");
          });
        }
      }
      return;
    }
    const roomId = snapshot.state.ui.timeline.room_id;
    const account = readyComposerDraftAccountOwner(snapshot);
    if (!roomId || !account) {
      return;
    }

    qaSendStarted.current = true;
    qaSendBaselineErrorCount.current = snapshot.state.ui.errors.length;
    qaSendBaselineTimelineItems.current = snapshot.timeline.length;
    qaSendPending.current = true;
    setQaSendStatus("pending");
    runInBackground(sendText(documentFromText(message)));
  }, [snapshot]);

  useEffect(() => {
    if (
      !snapshot ||
      !qaSendStarted.current ||
      qaSendStatus !== "pending"
    ) {
      return;
    }
    const completionStatus = qaSendSmokeCompletionStatus(
      snapshot,
      qaSendBaselineErrorCount.current,
      qaSendBaselineTimelineItems.current
    );
    if (isTauriRuntime() && completionStatus !== "failed") {
      return;
    }
    qaSendPending.current = completionStatus === "pending";
    setQaSendStatus(completionStatus);
  }, [snapshot, qaSendStatus]);

  useEffect(() => {
    if (!isTauriRuntime()) {
      return;
    }

    // Tauri production sends complete on the CoreEvent stream. Snapshots do
    // not carry timeline rows, so SendCompleted/OperationFailed owns the QA
    // send status while a WebDriver-driven send is pending.
    let disposed = false;
    let unlisten: (() => void) | null = null;
    runInBackground(
      desktopEventPort
        .listenCoreEvents((payload) => {
          if (accountTabId !== null && payload.account_tab_id && payload.account_tab_id !== accountTabId) {
            return;
          }
          if (!qaSendPending.current) {
            return;
          }
          const eventStatus = qaSendCompletionStatusFromCoreEvent(payload);
          if (eventStatus) {
            qaSendPending.current = false;
            setQaSendStatus(eventStatus);
          }
        })
        .then((dispose) => {
          if (disposed) {
            dispose();
          } else {
            unlisten = dispose;
          }
        })
    );

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [accountTabId]);

  useEffect(() => listenForAppShortcuts((id) => shortcutHandler.handle(id)), [shortcutHandler]);

  const catalogLocale = snapshot?.state.domain.locale_profile.catalog_locale;
  const pseudoLocale = snapshot?.state.domain.locale_profile.pseudo_locale;
  const nativeMenuAccount = signedInAccountLabel(
    accountTabs?.tabs.find((tab) => tab.id === accountTabId)
  );
  useEffect(() => {
    // #1016: the native menu is built before this webview resolves the
    // catalog, so a locale change re-applies the menu with localized labels.
    if (!catalogLocale) return;
    runInBackground(syncNativeMenuLabels(catalogLocale, pseudoLocale, nativeMenuAccount));
  }, [catalogLocale, pseudoLocale, nativeMenuAccount]);

  useEffect(() => {
    // A file dropped outside a Composer otherwise triggers the WebView's
    // default navigation to that file, replacing the whole desktop window.
    // Composer drop handlers still ingest the file; this guard only cancels
    // the browser default for file-bearing transfers.
    function preventUnhandledFileDropNavigation(event: globalThis.DragEvent) {
      if (event.dataTransfer && attachmentTransferHasFiles(event.dataTransfer)) {
        event.preventDefault();
      }
    }

    window.addEventListener("dragover", preventUnhandledFileDropNavigation, true);
    window.addEventListener("drop", preventUnhandledFileDropNavigation, true);
    return () => {
      window.removeEventListener("dragover", preventUnhandledFileDropNavigation, true);
      window.removeEventListener("drop", preventUnhandledFileDropNavigation, true);
    };
  }, []);

  useEffect(() => {
    if (!isTauriRuntime()) {
      return;
    }

    let stopHistoryBridge: (() => void) | null = null;
    let disposed = false;
    let unlisten: (() => void) | null = null;
    runInBackground(
      desktopEventPort
        .listenMenuActions((payload) => {
          const endedAttempt = parseWebviewRecreateEnded(payload);
          if (endedAttempt !== null) {
            requestWebviewRecreate.attemptEnded(endedAttempt);
            return;
          }
          const recreateAttempt = parseWebviewRecreateMenuAction(payload);
          if (recreateAttempt !== null) {
            answerWebviewRecreateMenuPickRef.current(recreateAttempt);
            return;
          }
          if (payload === "editorUndo" || payload === "editorRedo") {
            runFocusedEditorHistory(payload === "editorUndo" ? "undo" : "redo");
            return;
          }
          const shortcutId = shortcutActionFromMenuPayload(payload);
          if (shortcutId) {
            shortcutHandler.handle(shortcutId);
          }
        })
        .then((dispose) => {
          if (disposed) {
            dispose();
          } else {
            unlisten = dispose;
            stopHistoryBridge = startNativeEditorHistoryBridge();
          }
        })
    );

    return () => {
      disposed = true;
      stopHistoryBridge?.();
      unlisten?.();
    };
  }, [requestWebviewRecreate, shortcutHandler]);

  // App-level timeline store: apply CoreEvent::Timeline diffs once, then feed
  // the resulting store into every TimelineView. This keeps Matrix timeline
  // semantics Rust-owned and avoids per-view reducer ownership.
  useEffect(() => {
    if (!appTimelineTransport) {
      return;
    }

    let disposed = false;
    const eventBatcher = createOrderedEventBatcher<CoreEventPayload>((payloads) => {
      if (disposed) {
        return;
      }
      setTimelineStore((current) => {
        let next = current;
        for (const payload of payloads) {
          if (payload.kind === "ResyncMarker") {
            next = pruneTimelineStore(
              applyGlobalResync(next),
              retainedTimelineKeyIdsRef.current
            );
            continue;
          }
          if (payload.kind === "OperationFailed") {
            // Issue #450: a recognized-but-unavailable slash command (e.g.
            // /join, /invite) is rejected before any Matrix send; surface the
            // localized explanation near the composer instead of appearing
            // inert. Transient: auto-dismissed. The OperationFailed envelope
            // carries no key, so the notice keys to the active main room
            // (schedule-time rejections use the keyed
            // ComposerSlashCommandRejected event instead).
            //
            // #2066: a Secure Backup refusal is the same kind of answer — the
            // controls it refuses are hidden, but a menu opened just before the
            // lock still holds a live item, so name the reason rather than
            // letting the press look broken.
            // #2541: the scheduled-send fences report InvalidSendState for the
            // cancel/reschedule request they refused. Route it to the
            // scheduled list only when that request id is ours, since other
            // commands share the same failure kind.
            const scheduledNotice = scheduledSendRefusalNoticeId(
              payload,
              scheduledSendRequestIdsRef.current
            );
            if (scheduledNotice) {
              if (payload.kind === "OperationFailed" && payload.request_id !== null) {
                const key = scheduledSendRequestIdKey(payload.request_id);
                scheduledSendRequestIdsRef.current.delete(key);
                const timer = scheduledSendRequestCleanupRef.current.get(key);
                if (timer !== undefined) {
                  window.clearTimeout(timer);
                  scheduledSendRequestCleanupRef.current.delete(key);
                }
              }
              showScheduledSendNotice(t(scheduledNotice));
              continue;
            }
            if (
              isInvalidSendStateRefusal(payload) &&
              scheduledSendCommandsInFlightRef.current > 0 &&
              payload.kind === "OperationFailed" &&
              payload.request_id !== null
            ) {
              // The refusal event can beat the command's admission response;
              // remember it until the admission tells us its request id.
              bufferedInvalidSendStateIdsRef.current.add(
                scheduledSendRequestIdKey(payload.request_id)
              );
            }
            const refusalNotice = composerRefusalNoticeId(payload);
            if (refusalNotice) {
              // The keyless OperationFailed surface is the legacy send path;
              // only show the notice when a ready account exists (the key
              // must be canonical to route at all).
              const account = readyComposerDraftAccountOwner(snapshotRef.current);
              const activeRoomId = snapshotRef.current?.state.ui.timeline.room_id;
              if (account && activeRoomId) {
                showComposerNotice(
                  roomTimelineKey(account.userId, activeRoomId),
                  t(refusalNotice)
                );
              }
            }
            continue;
          }
          if (
            payload.kind === "Room" &&
            typeof payload.event === "object" &&
            payload.event !== null &&
            "ComposerSlashCommandRejected" in payload.event
          ) {
            // Issue #450: the schedule-time rejection is keyed to the exact
            // composer target by Rust, so the notice routes without any
            // frontend correlation.
            showComposerNotice(
              payload.event.ComposerSlashCommandRejected.key,
              t("composer.slashCommandUnavailable")
            );
            continue;
          }
          if (
            payload.kind === "Room" &&
            typeof payload.event === "object" &&
            payload.event !== null &&
            "RoomKeyRequestStateChanged" in payload.event
          ) {
            const change = payload.event.RoomKeyRequestStateChanged;
            next = applyRoomKeyRequestStateChanged(
              next,
              change.key,
              change.event_id,
              change.stage,
              change.withheld_code
            );
            continue;
          }
          if (payload.kind !== "Timeline") {
            continue;
          }
          if (isUnsupportedSlashCommandRejection(payload)) {
            // Issue #450: the production submission path rejects recognized
            // but unavailable slash commands via SubmissionRejected (not
            // OperationFailed); surface the localized notice near the
            // composer that owns the rejected target (keyed by the event).
            if ("SubmissionRejected" in payload.event) {
              showComposerNotice(
                payload.event.SubmissionRejected.key,
                t("composer.slashCommandUnavailable")
              );
            }
          }
          const applied = applyTimelineEventWithProjectionResultAndRetention(
            next,
            payload.event,
            retainedTimelineKeyIdsRef.current
          );
          if (
            "InitialItems" in payload.event &&
            "Focused" in payload.event.InitialItems.key.kind
          ) {
            const message = timelineStoreInitialItemsDiagnosticMessage(
              next,
              applied.store,
              payload.event.InitialItems,
              retainedTimelineKeyIdsRef.current
            );
            const keyId = timelineStoreKeyId(payload.event.InitialItems.key);
            if (focusedStoreDiagnosticSignaturesRef.current.get(keyId) !== message) {
              focusedStoreDiagnosticSignaturesRef.current.set(keyId, message);
              appendDiagnosticLog({
                timestampMs: Date.now(),
                source: "timeline.store",
                message
              });
            }
          }
          if (
            "ItemsUpdated" in payload.event &&
            "Thread" in payload.event.ItemsUpdated.key.kind
          ) {
            const message = threadTimelineStoreDiagnosticMessage(
              next,
              applied.store,
              payload.event.ItemsUpdated
            );
            const keyId = timelineStoreKeyId(payload.event.ItemsUpdated.key);
            if (threadStoreDiagnosticSignaturesRef.current.get(keyId) !== message) {
              threadStoreDiagnosticSignaturesRef.current.set(keyId, message);
              appendDiagnosticLog({
                timestampMs: Date.now(),
                source: "thread.timeline",
                message
              });
            }
          }
          next = applied.store;
        }
        return next;
      });
    });
    const unsubscribe = appTimelineTransport.listenCoreEvents((payload) => {
      if (
        disposed ||
        (accountTabId !== null && payload.account_tab_id && payload.account_tab_id !== accountTabId)
      ) {
        return;
      }
      if (
        payload.kind === "Account" &&
        typeof payload.event === "object" &&
        payload.event !== null &&
        "ImagePackExported" in payload.event
      ) {
        const exported = payload.event.ImagePackExported;
        setExportedImagePack({ scope: exported.scope, json: exported.json });
      }
      eventBatcher.enqueue(payload);
    });

    return () => {
      disposed = true;
      eventBatcher.dispose();
      unsubscribe();
    };
  }, [accountTabId, appTimelineTransport]);

  useEffect(() => {
    if (!snapshot || rightPanelMode !== "roomInfo") {
      return;
    }
    const activeRoomId = snapshot.state.ui.navigation.active_room_id;
    if (!activeRoomId) {
      return;
    }
    const roomManagement = snapshot.state.domain.room_management;
    if (
      roomManagement.selected_room_id === activeRoomId &&
      roomManagement.settings
    ) {
      roomSettingsLoadRef.current = activeRoomId;
      return;
    }
    if (
      roomManagement.operation.kind === "pending" &&
      roomManagement.operation.room_id === activeRoomId
    ) {
      return;
    }
    if (roomSettingsLoadRef.current === activeRoomId) {
      return;
    }
    roomSettingsLoadRef.current = activeRoomId;
    void settleCommand(api.loadRoomSettings(activeRoomId)).catch(() => {
      if (roomSettingsLoadRef.current === activeRoomId) roomSettingsLoadRef.current = null;
    });
  }, [
    rightPanelMode,
    snapshot?.state.ui.navigation.active_room_id,
    snapshot?.state.domain.room_management.operation,
    snapshot?.state.domain.room_management.selected_room_id,
    snapshot?.state.domain.room_management.settings
  ]);

  // #1177: the Room Info access/history editor reads the Rust-owned draft and a
  // stateless Rust preview for the current scope. The preview re-requests on
  // every published generation and drops any older response, so an
  // out-of-order result never replaces newer details. #1417: only a change of
  // the selection key (the draft revision and the confirmed values the panel
  // shows) hides the shown details; an unrelated snapshot advance keeps them
  // on screen while the newer preview is fetched.
  const roomAccessScope = useMemo<RoomAccessDraftScope | null>(
    () =>
      rightPanelMode === "roomInfo" && snapshot?.state.ui.navigation.active_room_id
        ? { kind: "room", roomId: snapshot.state.ui.navigation.active_room_id }
        : null,
    [rightPanelMode, snapshot?.state.ui.navigation.active_room_id]
  );
  const roomAccessSelectionKey = useMemo(() => {
    const roomId = roomAccessScope?.kind === "room" ? roomAccessScope.roomId : null;
    const roomManagement = snapshot?.state.domain.room_management;
    const draft = roomManagement?.draft;
    const settings = roomManagement?.settings;
    return JSON.stringify([
      draft?.scope.kind === "room" && draft.scope.roomId === roomId ? draft.revision : null,
      settings && settings.room_id === roomId
        ? [settings.join_rule, settings.history_visibility]
        : null,
      snapshot?.state.domain.rooms.find((room) => room.room_id === roomId)?.is_encrypted ?? null
    ]);
  }, [
    roomAccessScope,
    snapshot?.state.domain.room_management.draft,
    snapshot?.state.domain.room_management.settings,
    snapshot?.state.domain.rooms
  ]);
  const roomAccessPreview = useRoomAccessPreview(
    api,
    roomAccessScope,
    "access",
    roomAccessSelectionKey,
    snapshot?.state_generation,
    true
  );
  const roomHistoryPreview = useRoomAccessPreview(
    api,
    roomAccessScope,
    "history",
    roomAccessSelectionKey,
    snapshot?.state_generation,
    true
  );
  const previousRoomAccessRoomRef = useRef<string | null>(null);
  useEffect(() => {
    if (rightPanelMode !== "roomInfo") return;
    if (!snapshot) return;
    const roomId = snapshot.state.ui.navigation.active_room_id ?? null;
    if (!roomId) return;
    const roomManagement = snapshot.state.domain.room_management;
    if (roomManagement.settings?.room_id !== roomId) return;
    const draft = roomManagement.draft;
    const hasRoomDraft = draft?.scope.kind === "room" && draft.scope.roomId === roomId;
    // Admit a room editor lifetime whenever this room has no draft: Rust seeds
    // it from the confirmed policy, so the editor restores the confirmed allow
    // list instead of the renderer guessing it from a lagging scalar (#1177). A
    // create dialog also owns the single draft slot, so never fight it; reseed
    // the room only once that draft is gone.
    const key = `${roomId}\u0000${hasRoomDraft ? "draft" : draft ? "other" : "none"}`;
    if (previousRoomAccessRoomRef.current === key) return;
    previousRoomAccessRoomRef.current = key;
    if (draft) return;
    void api
      .setRoomAccessDraft({ kind: "open", scope: { kind: "room", roomId } })
      .catch(() => undefined);
  }, [
    api,
    rightPanelMode,
    snapshot?.state.ui.navigation.active_room_id,
    snapshot?.state.domain.room_management.settings,
    snapshot?.state.domain.room_management.draft
  ]);

  // Space info and Space Members both read the Space's permissions from the
  // single Rust room_management slot, which room-scoped loads (room invite
  // dialog, post-invite refresh, room People, RoomSettingUpdateSucceeded)
  // overwrite. While either Space surface is visible, a mismatched slot is
  // reloaded for the active Space (#1033).
  const spaceMembersScopeSpaceId =
    rightPanelMode === "people" && peoplePanelScope?.kind === "space"
      ? peoplePanelScope.spaceId
      : null;
  useEffect(() => {
    if (!snapshot) {
      return;
    }
    const activeSpaceId = snapshot.state.ui.navigation.active_space_id;
    if (!activeSpaceId) {
      return;
    }
    if (rightPanelMode !== "spaceInfo" && spaceMembersScopeSpaceId !== activeSpaceId) {
      return;
    }
    const roomManagement = snapshot.state.domain.room_management;
    if (exactRoomSettingsForRoom(snapshot, activeSpaceId)) {
      // Settled for this Space: a later overwrite of the slot must be able to
      // request the Space again, so do not keep the dedupe marker.
      spaceSettingsLoadRef.current = null;
      return;
    }
    if (
      roomManagement.operation.kind === "pending" &&
      roomManagement.operation.room_id === activeSpaceId
    ) {
      return;
    }
    if (spaceSettingsLoadRef.current === activeSpaceId) {
      return;
    }
    spaceSettingsLoadRef.current = activeSpaceId;
    void settleCommand(api.loadRoomSettings(activeSpaceId)).catch(() => {
      if (spaceSettingsLoadRef.current === activeSpaceId) spaceSettingsLoadRef.current = null;
    });
  }, [
    rightPanelMode,
    spaceMembersScopeSpaceId,
    snapshot?.state.ui.navigation.active_space_id,
    snapshot?.state.domain.room_management.operation,
    snapshot?.state.domain.room_management.selected_room_id,
    snapshot?.state.domain.room_management.settings
  ]);

  useEffect(() => {
    const fence = spaceMembersFenceForSnapshot(snapshot);
    if (!fence) {
      return;
    }

    void ensureSpaceMembersLoaded(fence).catch(() => {
      if (spaceMembersSnapshotMatches(snapshotRef.current, fence)) {
        appendSpaceMembersDiagnosticLog("load outcome=failed");
      }
    });
  }, [
    appendSpaceMembersDiagnosticLog,
    ensureSpaceMembersLoaded,
    snapshot?.state.domain.session.kind,
    snapshot?.state.domain.session.homeserver,
    snapshot?.state.domain.session.user_id,
    snapshot?.state.domain.session.device_id,
    snapshot?.state.domain.space_members?.generation,
    snapshot?.state.domain.space_members?.selected_space_id,
    snapshot?.state.ui.navigation.active_space_id
  ]);

  // Issue #961: the selected Space's advertised children back the sidebar's
  // not-joined lane and the Space info panel. Rust owns the generation: it
  // bumps on selection, so quoting it here fences a response that arrives
  // after the user has moved to another Space.
  const spaceChildrenLoadRef = useRef<string | null>(null);
  useEffect(() => {
    const spaceChildren = snapshot?.state.domain.space_children;
    const spaceId = spaceChildren?.selected_space_id ?? null;
    if (snapshot?.state.domain.session.kind !== "ready" || !spaceId || !spaceChildren) {
      spaceChildrenLoadRef.current = null;
      return;
    }
    const key = `${spaceId}:${spaceChildren.generation}`;
    if (spaceChildrenLoadRef.current === key || spaceChildren.load.kind !== "idle") {
      return;
    }
    if (spaceChildren.children.length > 0) {
      return;
    }
    spaceChildrenLoadRef.current = key;
    // A rejected command keeps the key: retrying it on every snapshot would be
    // a request storm, and selecting the Space again produces a new generation
    // that asks once more.
    void settleCommand(api.loadSpaceChildren(spaceId, spaceChildren.generation)).catch(
      () => undefined
    );
  }, [
    snapshot?.state.domain.session.kind,
    snapshot?.state.domain.space_children,
    snapshot?.state.domain.space_children?.generation,
    snapshot?.state.domain.space_children?.selected_space_id
  ]);

  async function requestLogout() {
    if (logoutConfirmationInFlightRef.current || isBusy) {
      return;
    }
    logoutConfirmationInFlightRef.current = true;
    try {
      // #1504: name the account being signed out, never a bare "Sign out?".
      const tab = targetAccountTab(
        accountTabs?.tabs.find((candidate) => candidate.id === accountTabId),
        snapshot?.state.domain.session
      );
      if (!tab) return;
      const { message, options } = accountSignOutConfirmation(tab, accountTabs?.tabs ?? [], {
        removeTab: false
      });
      const confirmed = await windowDialogPort.confirm(message, options);
      if (confirmed) {
        await logout();
      }
    } finally {
      logoutConfirmationInFlightRef.current = false;
    }
  }

  async function logout() {
    setIsBusy(true);
    try {
      await settleCommand(api.logout());
      if (!mountedRef.current) return;
      requestSettingsScope(null);
      setRightPanelMode("thread");
    } finally {
      if (mountedRef.current) setIsBusy(false);
    }
  }

  async function retrySlidingSyncCapability() {
    setIsBusy(true);
    try {
      await settleCommand(api.retrySlidingSyncCapability());
    } finally {
      setIsBusy(false);
    }
  }

  async function changeCapabilityHomeserver() {
    setIsBusy(true);
    try {
      await settleCommand(api.changeHomeserver());
    } finally {
      setIsBusy(false);
    }
  }

  async function submitLogin(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const password = loginPasswordRef.current?.value ?? "";
    const sessionKind = snapshot?.state.domain.session.kind;
    setIsBusy(true);
    setLoginTransportError(null);
    try {
      const login =
        sessionKind === "locked"
          ? api.submitSoftLogoutReauth(password)
          : api.submitLogin(
              loginServer,
              loginUsername,
              password,
              loginDeviceName,
              snapshot?.state.domain.locale_profile.platform ?? "linux"
            );
      setLoginTransportError(
        await settleLoginTransport(login, applyCommandReceipt, () => api.settlementSnapshot(), setSnapshot)
      );
    } finally {
      if (loginPasswordRef.current) {
        loginPasswordRef.current.value = "";
      }
      setLoginPasswordFilled(false);
      setIsBusy(false);
    }
  }

  async function discoverLoginMethods() {
    setIsBusy(true);
    try {
      await settleCommand(api.discoverLoginMethods(loginServer));
    } finally {
      setIsBusy(false);
    }
  }

  async function startOidcLogin(method: DelegatedAuthMethod) {
    setIsBusy(true);
    setLoginTransportError(null);
    try {
      const lockedSession =
        snapshot?.state.domain.session.kind === "locked"
          ? snapshot.state.domain.session
          : null;
      const activeHomeserver = lockedSession ? lockedSession.homeserver : loginServer;
      const launch = await api.startOidcLogin(
        activeHomeserver,
        method,
        lockedSession ? undefined : loginDeviceName
      );
      await applyCommandReceipt(launch.settlement);
      setBrowserAttemptPending(true);
      if (launch.outcome === "invalid_authorization_url") {
        setLoginTransportError(t("auth.ssoInvalidAuthorizationUrl"));
      } else if (launch.outcome === "browser_launch_failed") {
        setLoginTransportError(t("auth.ssoBrowserLaunchFailed"));
      }
    } catch {
      setLoginTransportError(t("auth.ssoAuthorizationFailed"));
    } finally {
      setIsBusy(false);
    }
  }

  /** Retire the pending browser attempt and clear the local pending hint. */
  function cancelBrowserAttempt() {
    setBrowserAttemptPending(false);
    runInBackground(
      api.cancelOidcLogin().catch(() => undefined)
    );
  }

  function changeLoginUsername(value: string) {
    setLoginUsername(value);
    if (browserAttemptPending) {
      cancelBrowserAttempt();
    }
  }

  function changeLoginServerOverride(value: string | null) {
    setLoginServerOverride(value);
    if (browserAttemptPending) {
      cancelBrowserAttempt();
    }
  }

  function changeLoginDeviceName(value: string) {
    setLoginDeviceName(value);
    if (browserAttemptPending) {
      cancelBrowserAttempt();
    }
  }

  async function submitRecovery(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const secret = recoverySecretRef.current?.value.trim() ?? "";
    setIsBusy(true);
    try {
      await settleCommand(api.submitRecovery(secret));
    } finally {
      if (recoverySecretRef.current) {
        recoverySecretRef.current.value = "";
      }
      setRecoverySecretFilled(false);
      setIsBusy(false);
    }
  }

  async function restartSync() {
    setIsBusy(true);
    try {
      await settleCommand(api.restartSync());
    } finally {
      setIsBusy(false);
    }
  }

  async function updateSettings(patch: SettingsPatch) {
    // An explicit patch scope wins. The Settings dialog's open tab scopes its own
    // patches; the composer Math switch (app-scoped) names its scope itself, so
    // the reducer applies it even while the dialog is closed (#1244).
    const scope = patch.scope ?? (settingsScope === "app" ? "app" : "account");
    if (
      scope === "account" &&
      patch.notifications?.desktop_notifications === true &&
      snapshot?.state.domain.settings.values.notifications.desktop_notifications !== true
    ) {
      // The explicit switch spends the same one-per-launch request the startup
      // path would otherwise use, so the two cannot prompt at once.
      claimLaunchNotificationRequest();
      const permission = desktopAttentionPortForAccount(accountTabId ?? undefined)
        ?.notifications.requestPermission;
      const granted = permission ? await permission() : true;
      notificationPermission.refresh();
      if (!granted) return;
    }
    await settleCommand(api.updateSettings({ ...patch, scope }));
  }

  async function rebuildSearchIndex() {
    await settleCommand(api.rebuildSearchIndex());
  }

  async function startRoomCrawl(roomId: string) {
    await settleCommand(api.startRoomCrawl(roomId));
  }

  async function stopRoomCrawl(roomId: string) {
    await settleCommand(api.stopRoomCrawl(roomId));
  }

  async function setRoomUrlPreviewOverride(roomId: string, enabled: boolean) {
    await settleCommand(api.setRoomUrlPreviewOverride(roomId, enabled));
  }

  async function repairRoomTimeline(roomId: string) {
    await settleCommand(api.repairRoomTimeline(roomId));
  }

  function requestHistoryKeys(roomId: string, forceAll = false) {
    runInBackground(api.requestHistoryKeys(roomId, forceAll));
  }

  async function forceRotateOutboundSession(roomId: string) {
    await settleCommand(api.forceRotateOutboundSession(roomId));
  }

  // Account notification settings (#981). The Rust snapshot is the only
  // source of displayed state; these callbacks only dispatch typed commands.
  // Memoized so the Notifications page's read-only load effect is stable.
  // The digest language comes from the Rust-resolved locale profile.
  const notificationLangRef = useRef("en");
  notificationLangRef.current = snapshot?.state.domain.locale_profile.lang ?? "en";
  const accountNotificationActions = useMemo<AccountNotificationActions>(() => ({
    load: () => runInBackground(settleCommand(api.loadAccountNotifications())),
    setCategory: (category, enabled) =>
      runInBackground(settleCommand(api.setNotificationCategory(category, enabled))),
    setAccountPush: (enabled) =>
      runInBackground(settleCommand(api.setAccountPushEnabled(enabled))),
    requestEmailToken: (address) =>
      runInBackground(
        settleCommand(api.requestNotificationEmailToken(address, notificationLangRef.current))
      ),
    resendEmailToken: () => runInBackground(settleCommand(api.resendNotificationEmailToken())),
    confirmEmail: () => runInBackground(settleCommand(api.confirmNotificationEmail())),
    submitUia: (flowId, password) =>
      runInBackground(settleCommand(api.submitNotificationEmailUia(flowId, password))),
    cancelEmail: () => runInBackground(settleCommand(api.cancelNotificationEmail())),
    enableEmail: (address) =>
      runInBackground(
        settleCommand(api.enableEmailNotifications(address, notificationLangRef.current))
      ),
    disableEmail: () => runInBackground(settleCommand(api.disableEmailNotifications())),
    // #1427: keyword rules are account state. The field text goes to Rust as
    // typed; Rust trims, validates, and mints the rule id.
    addKeyword: (pattern) =>
      runInBackground(settleCommand(api.addNotificationKeyword(pattern))),
    removeKeyword: (ruleId) =>
      runInBackground(settleCommand(api.removeNotificationKeyword(ruleId)))
  }), []);

  // Device-local notification delivery (#1427). The delivery block always travels as a
  // whole account-scoped patch; the sink commands are write-only, so nothing they return
  // carries the secret back to the renderer.
  const notificationDeliveryActions = useMemo<NotificationDeliveryActions>(() => ({
    update: (delivery) =>
      runInBackground(settleCommand(api.updateSettings({ delivery, scope: "account" }))),
    save: async (sink, secret, acceptContentConsent) => {
      await settleCommand(api.saveNotificationSink(sink, secret, acceptContentConsent));
    },
    clearSecret: async (sinkId) => {
      await settleCommand(api.clearNotificationDeliverySecret(sinkId));
    },
    test: async (sinkId) => {
      await settleCommand(api.testNotificationDelivery(sinkId));
    },
    preview: (sink, sample) => api.previewNotificationDelivery(sink, sample)
  }), []);

  // Contact security details in User info (#1024): read-only load and close.
  const contactSecurityActions = useMemo<ContactSecurityActions>(() => ({
    load: (userId) => runInBackground(settleCommand(api.loadContactSecurity(userId))),
    close: () => runInBackground(settleCommand(api.closeContactSecurity())),
    requestVerification: (userId) =>
      runInBackground(settleCommand(api.requestContactVerification(userId))),
    acceptVerification: (flowId) => runInBackground(settleCommand(api.acceptVerification(flowId))),
    confirmSas: (flowId) => runInBackground(settleCommand(api.confirmSasVerification(flowId))),
    mismatchSas: (flowId) => runInBackground(settleCommand(api.mismatchSasVerification(flowId))),
    cancelVerification: (flowId) => runInBackground(settleCommand(api.cancelVerification(flowId)))
  }), []);

  // The platform half of the Rust-owned history export. Memoized so an open
  // dialog loads the time zone once; the receipt reconciler is a ref.
  const historyExportControls = useMemo<HistoryExportControls>(() => ({
    loadTimeZone: () => api.historyExportTimeZone(),
    async start(scope, range, dialogTitle, folderNameStem) {
      const started = await api.exportHistory(scope, range, historyExportLabels(), dialogTitle, folderNameStem);
      if (started.kind === "submitted") await applyCommandReceipt(started.admission);
      return started;
    },
    async stop(requestId) {
      await settleCommand(api.stopHistoryExport(requestId));
    },
    async retry(requestId) {
      const started = await api.retryHistoryExport(requestId);
      if (started.kind === "submitted") await applyCommandReceipt(started.admission);
      return started;
    }
  }), []);

  async function submitAccountManagementUia(flowId: number, password: string) {
    await settleCommand(api.submitAccountManagementUia(flowId, password));
  }

  async function loadAccountManagementCapabilities() {
    await settleCommand(api.loadAccountManagementCapabilities());
  }

  async function changePassword(newPassword: string) {
    await settleCommand(api.changePassword(newPassword));
  }

  async function signOutOtherSessions(deviceIds: string[], password?: string) {
    await settleCommand(api.signOutOtherSessions(deviceIds, password));
  }

  async function deactivateAccount(eraseData: boolean, password: string) {
    await settleCommand(api.deactivateAccount(eraseData, password));
  }

  async function setDisplayName(displayName: string | null) {
    await settleCommand(api.setDisplayName(displayName));
  }

  // Renderer-owned confirmed-edit sequencing only: Tauri returns a pre-terminal snapshot and browser
  // results share one generation, so this bounded per-user lane preserves input/submission order.
  // Rust remains the durable alias, Saving/terminal, reconciliation and display-projection owner.
  async function setLocalUserAlias(userId: string, alias: string | null) {
    await applyLatestTextMutationReceipt(`alias:${userId}`, () => api.setLocalUserAlias(userId, alias));
  }

  async function ignoreUser(userId: string) {
    await settleCommand(api.ignoreUser(userId));
  }

  async function unignoreUser(userId: string) {
    await settleCommand(api.unignoreUser(userId));
  }

  function openReportDialog(state: ReportDialogState) {
    setReportDialog(state);
    setReportReasonDraft("");
  }

  async function openDiagnostics() {
    const requestGeneration = ++diagnosticsOpenIntentEpochRef.current;
    setDiagnosticSample(null);
    setDiagnosticsOpen(true);
    const rendererContext = qaRendererContextDiagnostics(timelineStore);
    let runtime: DiagnosticLogSnapshot;
    try {
      runtime = await api.getDiagnosticSnapshot();
    } catch {
      if (requestGeneration !== diagnosticsOpenIntentEpochRef.current) {
        return;
      }
      appendDiagnosticLog({
        timestampMs: Date.now(),
        source: "diagnostics.fetch",
        message: "kind=unavailable"
      });
      runtime = { entries: [], droppedEntries: 0 };
    }
    if (requestGeneration === diagnosticsOpenIntentEpochRef.current) {
      setDiagnosticSample({ runtime, renderer: rendererContext });
    }
  }

  function closeDiagnostics() {
    ++diagnosticsOpenIntentEpochRef.current;
    setDiagnosticsOpen(false);
    setDiagnosticSample(null);
  }

  // The adapter owns the native save dialog. The report is built here and is
  // private-data-free by construction; the adapter writes it verbatim.
  async function saveDiagnosticsReport(): Promise<boolean> {
    if (!isTauriRuntime() || !snapshot || !diagnosticSample) {
      return false;
    }
    const saved = await api.saveDiagnosticsReport(
      diagnosticReportFor(snapshot, diagnosticSample),
      t("diagnostics.title")
    );
    return saved !== null;
  }

  async function retrySecureBackupInspection() {
    if (!api.retrySecureBackupInspection || secureBackupInspectionRetryInFlightRef.current) {
      return;
    }
    secureBackupInspectionRetryInFlightRef.current = true;
    setSecureBackupInspectionRetrying(true);
    try {
      await settleCommand(api.retrySecureBackupInspection());
    } catch {
      // The gate remains closed; typed Rust state or the next inspection owns the copy.
    } finally {
      secureBackupInspectionRetryInFlightRef.current = false;
      if (mountedRef.current) setSecureBackupInspectionRetrying(false);
    }
  }

  function closeReportDialog() {
    setReportDialog(null);
    setReportReasonDraft("");
  }

  function submitReportDialog() {
    const reason = reportReasonDraft.trim();
    if (!reason || !reportDialog) {
      return;
    }
    switch (reportDialog.kind) {
      case "user":
        settleCommandInBackground(api.reportUser(reportDialog.userId, reason));
        break;
      case "content":
        settleCommandInBackground(
          api.reportContent(reportDialog.roomId, reportDialog.eventId, reason)
        );
        break;
      case "room":
        settleCommandInBackground(api.reportRoom(reportDialog.roomId, reason));
        break;
    }
    closeReportDialog();
  }

  async function setRoomNotificationMode(roomId: string, mode: RoomNotificationMode) {
    await settleCommand(api.setRoomNotificationMode(roomId, mode));
  }

  async function setAvatar(file: File) {
    const bytes = Array.from(new Uint8Array(await file.arrayBuffer()));
    if (bytes.length === 0) {
      return;
    }
    await settleCommand(api.setAvatar(file.type || "application/octet-stream", bytes));
  }

  async function bootstrapCrossSigning() {
    await settleCommand(api.bootstrapCrossSigning());
  }

  async function enableKeyBackup() {
    await settleCommand(api.enableKeyBackup());
  }

  async function exportRoomKeys(destinationPath: string, passphrase: string) {
    await settleCommand(api.exportRoomKeys(destinationPath, passphrase));
  }

  async function importRoomKeys(sourcePath: string, passphrase: string) {
    await settleCommand(api.importRoomKeys(sourcePath, passphrase));
  }

  // The adapter owns the room-key file dialogs so unattended GUI QA can answer
  // them with a debug-only fixed file.
  async function chooseRoomKeyExportDestination(): Promise<string | null> {
    if (!isTauriRuntime()) {
      return null;
    }
    return api.chooseRoomKeyExportDestination(t("settings.roomKeyExport"));
  }

  async function chooseSecureBackupDestination(): Promise<string | null> {
    if (!isTauriRuntime()) {
      return null;
    }
    const selected = await windowDialogPort.saveFile({
      title: t("gate.secureBackupRecoveryKeyDestination"),
      defaultPath: "koushi-secure-backup-recovery-key.txt",
      filters: [
        {
          name: t("gate.secureBackupRecoveryKeyDestination"),
          extensions: ["txt"]
        }
      ]
    });
    return selected || null;
  }

  async function chooseRoomKeyImportSource(): Promise<string | null> {
    if (!isTauriRuntime()) {
      return null;
    }
    return api.chooseRoomKeyImportSource(t("settings.roomKeyImport"));
  }

  async function bootstrapSecureBackup(
    passphrase: string | null,
    intent: SecureBackupSetupIntent
  ) {
    await settleCommand(api.bootstrapSecureBackup(passphrase, intent));
  }

  async function changeSecureBackupPassphrase(oldSecret: string, newPassphrase: string) {
    await settleCommand(api.changeSecureBackupPassphrase(oldSecret, newPassphrase));
  }

  // #927: optional "Save to file…" for the revealed recovery key. Rust writes
  // its own held copy; only the native path crosses the bridge.
  async function requestSecureBackupRecoveryKeySave(revealRequestId: number) {
    const destination = await chooseSecureBackupDestination();
    if (!destination) return null;
    return api.saveSecureBackupRecoveryKey(revealRequestId, destination);
  }

  async function saveSecureBackupRecoveryKey(revealRequestId: number) {
    const receipt = await requestSecureBackupRecoveryKeySave(revealRequestId);
    if (receipt) await applyCommandReceipt(receipt);
  }

  async function confirmSecureBackupRecoveryKeySaved(revealRequestId: number) {
    await settleCommand(api.confirmSecureBackupRecoveryKeySaved(revealRequestId));
  }

  async function probeLocalEncryptionHealth() {
    await settleCommand(api.probeLocalEncryptionHealth());
  }

  /** Rust-projected display label for the room in the leave confirmation. */
  function roomLeaveDisplayName(roomId: string): string {
    const leaveRoom = snapshot?.state.domain.rooms.find((room) => room.room_id === roomId);
    return (
      (leaveRoom ? roomDisplayLabel(leaveRoom) : null) ??
      roomId
    );
  }

  async function leavePendingRoom() {
    const target = pendingRoomLeave;
    if (!target || roomLeaveInFlight) {
      return;
    }
    setRoomLeaveInFlight(true);
    try {
      // The room stays visible and selected until the Rust snapshot drops it.
      const nextSnapshot = await settleCommandSnapshot(api.leaveRoom(target.roomId));
      setPendingRoomLeave(null);
      const stillJoined = nextSnapshot.state.domain.rooms.some(
        (room) => room.room_id === target.roomId
      );
      if (!stillJoined && ROOM_BOUND_RIGHT_PANEL_MODES.has(effectiveRightPanelMode)) {
        await setRightPanelModeClosingFocusedContext("closed");
      }
    } finally {
      // On failure the dialog stays open with the room and selection unchanged,
      // so the user can retry without losing context.
      setRoomLeaveInFlight(false);
    }
  }

  async function leavePendingSpace(childRoomIds: string[]) {
    const target = pendingSpaceLeave;
    if (!target || spaceLeaveInFlight) {
      return;
    }
    setSpaceLeaveInFlight(true);
    try {
      const nextSnapshot = await settleCommandSnapshot(
        api.leaveSpace(target.spaceId, childRoomIds)
      );
      const stillJoined = nextSnapshot.state.domain.spaces.some(
        (space) => space.space_id === target.spaceId
      );
      if (!stillJoined) {
        setPendingSpaceLeave(null);
        if (rightPanelMode === "spaceInfo" || ROOM_BOUND_RIGHT_PANEL_MODES.has(effectiveRightPanelMode)) {
          await setRightPanelModeClosingFocusedContext("closed");
        }
      }
    } finally {
      // A child or the Space itself failed to leave: the Space stays joined and
      // the dialog stays open with the remaining candidates, so retry is safe.
      setSpaceLeaveInFlight(false);
    }
  }

  async function resetLocalData() {
    setResetLocalDataConfirmOpen(false);
    await settleCommand(api.resetLocalData());
  }

  async function acceptVerification(flowId: number) {
    await settleCommand(api.acceptVerification(flowId));
  }

  async function confirmSasVerification(flowId: number) {
    await settleCommand(api.confirmSasVerification(flowId));
  }

  async function cancelVerification(flowId: number) {
    await settleCommand(api.cancelVerification(flowId));
  }

  async function resetIdentity() {
    // #1504: an account-scoped destructive action names its account first.
    const tab = targetAccountTab(
      accountTabs?.tabs.find((candidate) => candidate.id === accountTabId),
      snapshot?.state.domain.session
    );
    if (!tab) return;
    const { message, options } = accountResetIdentityConfirmation(tab);
    if (!(await windowDialogPort.confirm(message, options))) return;
    await settleCommand(api.resetIdentity());
  }

  async function cancelIdentityReset(flowId: number) {
    await settleCommand(api.cancelIdentityReset(flowId));
  }

  async function submitIdentityResetPassword(flowId: number, password: string) {
    await settleCommand(api.submitIdentityResetPassword(flowId, password));
  }

  async function submitIdentityResetOAuth(flowId: number) {
    await settleCommand(api.submitIdentityResetOAuth(flowId));
  }

  const resolveComposerKeyAction: ResolveComposerKeyAction = (
    surface,
    keyEvent,
    options
  ) => api.resolveComposerKeyAction(surface, keyEvent, options);
  // #2341 / #52 / #2474: one identity per API, so an open preview is not
  // re-requested on every render; prefers the composer's own room id (so a
  // thread composer resolves its room's image packs and own display name) and
  // falls back to the active room id.
  const renderComposerPreview = useCallback<RenderComposerPreview>(
    (draft, roomId) =>
      api.renderComposerPreview(
        draft,
        roomId ?? snapshotRef.current?.state.ui.navigation.active_room_id ?? null
      ),
    [api]
  );

  // #52: Rust-owned image-packs runtime context (thumbnails, shortcode preview,
  // m.sticker send, and pack CRUD/import-export for Settings).
  const [exportedImagePack, setExportedImagePack] = useState<{
    scope: import("./domain/types").ImagePackScope;
    json: string;
  } | null>(null);
  const requestedImagePackThumbnailsRef = useRef<Map<string, Promise<void>>>(new Map());
  const loadedRoomImagePacksRef = useRef<Set<string>>(new Set());

  const imagePacksSessionKind = snapshot?.state.domain.session.kind;
  const activeNavRoomId = snapshot?.state.ui.navigation.active_room_id ?? null;
  const imagePacksLoadKind = snapshot?.state.domain.image_packs?.load.kind;

  useEffect(() => {
    if (imagePacksSessionKind !== "ready") {
      requestedImagePackThumbnailsRef.current.clear();
      loadedRoomImagePacksRef.current.clear();
      setExportedImagePack(null);
      return;
    }
    if (!activeNavRoomId || loadedRoomImagePacksRef.current.has(activeNavRoomId)) {
      return;
    }
    loadedRoomImagePacksRef.current.add(activeNavRoomId);
    // LoadRoomPacks has no synchronous admission action; results arrive on the
    // state-update stream. Avoid settleCommand here so room open does not pay
    // an extra snapshot reconciliation commit.
    void api.loadRoomImagePacks(activeNavRoomId).catch(() => {
      loadedRoomImagePacksRef.current.delete(activeNavRoomId);
    });
  }, [activeNavRoomId, api, imagePacksSessionKind]);

  useEffect(() => {
    if (
      imagePacksSessionKind !== "ready" ||
      settingsScope !== "account" ||
      imagePacksLoadKind !== "idle"
    ) {
      return;
    }
    void settleCommand(api.listImagePacks(null)).catch(() => undefined);
  }, [api, imagePacksLoadKind, imagePacksSessionKind, settingsScope]);

  const imagePacksRuntime = useMemo<ImagePacksRuntimeContextValue>(
    () => ({
      requestThumbnail(mxcUri) {
        if (!mxcUri.startsWith("mxc://") || requestedImagePackThumbnailsRef.current.has(mxcUri)) {
          return;
        }
        const existing = snapshotRef.current?.state.domain.image_packs?.thumbnails?.[mxcUri];
        if (
          existing &&
          (existing.kind === "ready" || existing.kind === "loading" || existing.kind === "failed")
        ) {
          return;
        }
        const request = settleCommand(api.downloadImagePackThumbnail(mxcUri))
          .then(() => undefined)
          .catch(() => undefined);
        requestedImagePackThumbnailsRef.current.set(mxcUri, request);
        void request.finally(() => {
          if (requestedImagePackThumbnailsRef.current.get(mxcUri) === request) {
            requestedImagePackThumbnailsRef.current.delete(mxcUri);
          }
        });
      },
      resolveComposerShortcodes(text, roomId) {
        return api.resolveComposerShortcodes(text, roomId ?? null);
      },
      async sendSticker(roomId, sticker, threadRootEventId) {
        await settleCommand(
          api.sendSticker(roomId, sticker.body, sticker.url, sticker.info ?? null, threadRootEventId ?? null)
        );
      },
      exportedPack: exportedImagePack,
      async listImagePacks(roomId) {
        await settleCommand(api.listImagePacks(roomId ?? null));
      },
      async loadRoomImagePacks(roomId) {
        await settleCommand(api.loadRoomImagePacks(roomId));
      },
      async createImagePack(scope, displayName, attribution, usage) {
        await settleCommand(api.createImagePack(scope, displayName, attribution, usage));
      },
      async deleteImagePack(scope) {
        await settleCommand(api.deleteImagePack(scope));
      },
      async addImagePackImage(scope, shortcode, body, usage, source) {
        await settleCommand(api.addImagePackImage(scope, shortcode, body, usage, source));
      },
      async removeImagePackImage(scope, shortcode) {
        await settleCommand(api.removeImagePackImage(scope, shortcode));
      },
      async setImagePackShortcode(scope, oldShortcode, newShortcode) {
        await settleCommand(api.setImagePackShortcode(scope, oldShortcode, newShortcode));
      },
      async importImagePack(scope, json, replace) {
        await settleCommand(api.importImagePack(scope, json, replace));
      },
      async exportImagePack(scope) {
        await settleCommand(api.exportImagePack(scope));
      }
    }),
    [api, exportedImagePack]
  );

  function setHomeSelection(selection: HomeSelection) {
    settleCommandInBackground(
      api.updateNavigationPreference({ kind: "setHomeSelection", selection })
    );
  }

  async function deactivateComposerScopeForNavigation(
    scope: ComposerDraftScope,
    kind: ComposerTarget["kind"]
  ): Promise<boolean> {
    const registry = composerDraftLifecycleRegistryRef.current!;
    const overlayForScope = () => {
      const overlay =
        kind === "main"
          ? mainComposerOverlayRef.current
          : threadComposerOverlayRef.current;
      return overlay && composerDraftScopesEqual(overlay.scope, scope) ? overlay : null;
    };
    const initialOverlay = overlayForScope();
    if (initialOverlay) {
      if (kind === "main") cancelComposerDraftPersist(scope);
      else cancelThreadComposerDraftPersist(scope);
      try {
        await registry.activate(scope);
      } catch {
        return false;
      }
      while (true) {
        const activeOverlay = overlayForScope();
        if (!activeOverlay || activeOverlay.document.inlines.length === 0) break;
        const revision = activeOverlay.revision ?? registry.nextDraft(scope);
        activeOverlay.revision = revision;
        registry.setActiveOverlay(scope, activeOverlay.document, revision);
        const admitted = beginComposerOperation(scope);
        if (!admitted) return false;
        const account = composerDraftApiAccount(scope);
        try {
          if (scope.target.kind === "main") {
            await api.setComposerDraft(
              account,
              admitted.lease.leaseId,
              admitted.lease.rendererGeneration,
              scope.target.room_id,
              activeOverlay.document,
              revision
            );
          } else {
            await api.setThreadComposerDraft(
              account,
              admitted.lease.leaseId,
              admitted.lease.rendererGeneration,
              scope.target.room_id,
              scope.target.root_event_id,
              activeOverlay.document,
              revision
            );
          }
        } catch {
          settleComposerOperation(admitted);
          return false;
        }
        settleComposerOperation(admitted);
        if (overlayForScope() !== activeOverlay) continue;
        // #1132: an edit made while the write was in flight registered its own
        // persist timer; this overlay is about to be dropped, so cancel it.
        if (kind === "main") cancelComposerDraftPersist(scope);
        else cancelThreadComposerDraftPersist(scope);
        registry.setActiveOverlay(scope, null, null);
        if (kind === "main") mainComposerOverlayRef.current = null;
        else threadComposerOverlayRef.current = null;
        renderAfterComposerOverlayReset();
        break;
      }
    }
    await registry.deactivate(scope);
    return true;
  }

  async function drainActiveComposerScopesForNavigation(
    includeMain: boolean,
    includeThread: boolean
  ): Promise<boolean> {
    const currentSnapshot = snapshotRef.current;
    const account = readyComposerDraftAccountOwner(currentSnapshot);
    if (!account) return true;
    const drains: Promise<boolean>[] = [];
    const roomId = currentSnapshot?.state.ui.timeline.room_id;
    if (includeMain && roomId) {
      drains.push(
        deactivateComposerScopeForNavigation(
          composerDraftScope(account, { kind: "main", room_id: roomId }),
          "main"
        )
      );
    }
    const thread = currentSnapshot?.state.ui.thread;
    if (
      includeThread &&
      thread?.kind === "open" &&
      thread.room_id &&
      thread.root_event_id
    ) {
      drains.push(
        deactivateComposerScopeForNavigation(
          composerDraftScope(account, {
            kind: "thread",
            room_id: thread.room_id,
            root_event_id: thread.root_event_id
          }),
          "thread"
        )
      );
    }
    return (await Promise.all(drains)).every(Boolean);
  }

  drainComposerForAccountSwitchRef.current = async () => {
    // Fence any scheduled-panel open still awaiting its receipt so its stale
    // completion retires the previous account's projection instead of
    // resurrecting it after the switch. Settle it first: once the next tab is
    // selected, this account's bound API rejects, and the projection would be
    // left open.
    rightPanelIntentEpochRef.current += 1;
    await scheduledSendsOpenPromiseRef.current?.catch(() => undefined);
    const drained = await drainActiveComposerScopesForNavigation(true, true);
    // #1160: a backgrounded tab closes only the body-bearing scheduled-sends
    // projection, never the reservation queue, while the previous account still
    // owns the bound API. Close whenever the requested mode owns the panel OR
    // the runtime still reports an Open projection, so a body-bearing list that
    // a fresh renderer never claimed is retired too.
    if (
      rightPanelModeRef.current === "scheduledMessages" ||
      snapshotRef.current?.state.ui.scheduled_sends_list.kind === "open"
    ) {
      await settleCommand(api.closeScheduledSendsList());
    }
    return drained;
  };
  useEffect(() => {
    onRegisterBeforeAccountSwitch(() => drainComposerForAccountSwitchRef.current());
    return () => onRegisterBeforeAccountSwitch(null);
  }, [onRegisterBeforeAccountSwitch]);

  const invalidatePeoplePanelForNavigation = useCallback((): void => {
    roomSettingsRequestRef.current += 1;
    roomSettingsLoadRef.current = null;
    roomNavigationIntentEpochRef.current += 1;
    spaceNavigationIntentEpochRef.current += 1;
    spaceSettingsRequestRef.current += 1;
    spaceSettingsLoadRef.current = null;
    spaceMembersPanelOpenIntentEpochRef.current += 1;
    spaceMembersCancelFailureEpochRef.current += 1;
    setSpaceMembersCancelFailure(null);
    spaceMembersRoleFailureEpochRef.current += 1;
    setSpaceMembersRoleTransportFailure(null);
    setPeoplePanelScope(null);
    setSelectedProfileUserId(null);
    updateRightPanelMode((mode) =>
      mode === "people" || mode === "profile" ? "closed" : mode
    );
  }, []);

  const openHomeSelection = useCallback(
    async (selection = homeSelection, trigger: ActivityOpenTrigger = "other", input: import("./backend/desktopApi").NavigationInput = "programmatic") => {
    const transitionStartedAt = Date.now();
    const homeSelectionKind = selection.kind;
    const currentSnapshot = snapshotRef.current;
    invalidatePeoplePanelForNavigation();
    const navigationRequestId = ++spaceNavigationIntentEpochRef.current;
    setContextMenu(null);
    if (selection.kind === "activity") {
      const activity = currentSnapshot?.state.domain.activity;
      const previousTab =
        activity?.kind === "open"
          ? activity.active_tab
          : activity?.kind === "opening"
            ? activity.tab
            : activity?.last_selected_tab ?? "none";
      appendDiagnosticLog({
        timestampMs: transitionStartedAt,
        source: "activity.transition",
        message: `stage=open_requested trigger=${trigger} previous_view=${primaryView} previous_lifecycle=${activity?.kind ?? "unknown"} previous_tab=${previousTab}`
      });
    }
    appendDiagnosticLog({
      timestampMs: transitionStartedAt,
      source: "home.transition",
      message: `stage=submit selection=${homeSelectionKind} current_active_room_present=${Boolean(currentSnapshot?.state.ui.navigation.active_room_id)} current_timeline_present=${Boolean(currentSnapshot?.state.ui.timeline.room_id)}`
    });
    const composerDrainStartedAt = Date.now();
    if (!(await drainActiveComposerScopesForNavigation(true, true))) {
      const composerDrainFinishedAt = Date.now();
      appendDiagnosticLog({
        timestampMs: composerDrainFinishedAt,
        source: "home.transition",
        message: `stage=after_composer_drain elapsed_ms=${composerDrainFinishedAt - composerDrainStartedAt} outcome=blocked`
      });
      return;
    }
    const composerDrainFinishedAt = Date.now();
    appendDiagnosticLog({
      timestampMs: composerDrainFinishedAt,
      source: "home.transition",
      message: `stage=after_composer_drain elapsed_ms=${composerDrainFinishedAt - composerDrainStartedAt} outcome=continue`
    });
    const homeSnapshot = await settleCommandSnapshot(api.selectSpace(null, input));
    if (spaceNavigationIntentEpochRef.current !== navigationRequestId) {
      return;
    }
    const selectSpaceFinishedAt = Date.now();
    appendDiagnosticLog({
      timestampMs: selectSpaceFinishedAt,
      source: "home.transition",
      message: `stage=after_select_space elapsed_ms_since_start=${selectSpaceFinishedAt - transitionStartedAt} active_room_present=${Boolean(homeSnapshot.state.ui.navigation.active_room_id)} timeline_present=${Boolean(homeSnapshot.state.ui.timeline.room_id)}`
    });
    if (selection.kind === "directMessage") {
      const room = homeSnapshot.state.domain.rooms.find(
        (candidate) => candidate.room_id === selection.room_id && candidate.is_dm
      );
      if (room) {
        await selectRoom(selection.room_id, input);
        return;
      }
    }
    if (selection.kind === "explore") {
      setPrimaryView("explore");
      const viewAppliedAt = Date.now();
      appendDiagnosticLog({
        timestampMs: viewAppliedAt,
        source: "home.transition",
        message: `stage=after_view_apply elapsed_ms_since_start=${viewAppliedAt - transitionStartedAt} view=explore`
      });
      return;
    }
    if (selection.kind === "invites") {
      setPrimaryView("invites");
      const viewAppliedAt = Date.now();
      appendDiagnosticLog({
        timestampMs: viewAppliedAt,
        source: "home.transition",
        message: `stage=after_view_apply elapsed_ms_since_start=${viewAppliedAt - transitionStartedAt} view=invites`
      });
      return;
    }
    await settleCommand(api.openActivity());
    setPrimaryView("activity");
    const viewAppliedAt = Date.now();
    appendDiagnosticLog({
      timestampMs: viewAppliedAt,
      source: "home.transition",
      message: `stage=after_view_apply elapsed_ms_since_start=${viewAppliedAt - transitionStartedAt} view=activity`
    });
    },
    [appendDiagnosticLog, homeSelection, invalidatePeoplePanelForNavigation, primaryView, setSnapshot]
  );

  async function selectSpace(spaceId: string | null, input: import("./backend/desktopApi").NavigationInput = "programmatic") {
    retireDeferredNotificationActivation(input);
    setContextMenu(null);
    invalidatePeoplePanelForNavigation();
    if (spaceId === null) {
      await openHomeActivityView("home_rail", input);
      return;
    }
    const navigationRequestId = ++spaceNavigationIntentEpochRef.current;
    if (!(await drainActiveComposerScopesForNavigation(true, true))) {
      return;
    }
    if (spaceNavigationIntentEpochRef.current !== navigationRequestId) return;
    setPrimaryView("timeline");
    await settleCommand(api.selectSpace(spaceId, input));
  }

  async function reorderSpaces(spaceIds: string[]) {
    await settleCommand(api.reorderSpaces(spaceIds));
  }

  async function selectRoom(roomId: string, input: import("./backend/desktopApi").NavigationInput = "programmatic"): Promise<boolean> {
    retireDeferredNotificationActivation(input);
    setContextMenu(null);
    const transitionStartedAt = Date.now();
    const selectedRoom = snapshot?.state.domain.rooms.find((room) => room.room_id === roomId);
    const previousActiveRoomId = snapshot?.state.ui.navigation.active_room_id ?? null;
    if (previousActiveRoomId !== roomId) {
      invalidatePeoplePanelForNavigation();
    }
    const navigationRequestId = ++roomNavigationIntentEpochRef.current;
    appendDiagnosticLog({
      timestampMs: transitionStartedAt,
      source: "room.transition",
      message: `stage=select_start current_active=${Boolean(previousActiveRoomId)} target_known=${Boolean(selectedRoom)} same_active=${previousActiveRoomId === roomId}`
    });
    if (snapshot?.sidebar.account_home.is_active && selectedRoom?.is_dm) {
      setHomeSelection({ kind: "directMessage", room_id: roomId });
    }
    if (previousActiveRoomId !== roomId) {
      const composerDrainStartedAt = Date.now();
      appendDiagnosticLog({
        timestampMs: composerDrainStartedAt,
        source: "room.transition",
        message: `stage=before_composer_drain include_main=true include_thread=true current_timeline_present=${Boolean(snapshot?.state.ui.timeline.room_id)} thread_open=${snapshot?.state.ui.thread.kind === "open"} elapsed_ms_since_start=${composerDrainStartedAt - transitionStartedAt}`
      });
      if (!(await drainActiveComposerScopesForNavigation(true, true))) {
        appendDiagnosticLog({
          timestampMs: Date.now(),
          source: "room.transition",
          message: `stage=after_composer_drain elapsed_ms=${Date.now() - composerDrainStartedAt} outcome=blocked elapsed_ms_since_start=${Date.now() - transitionStartedAt}`
        });
        return false;
      }
      appendDiagnosticLog({
        timestampMs: Date.now(),
        source: "room.transition",
        message: `stage=after_composer_drain elapsed_ms=${Date.now() - composerDrainStartedAt} outcome=continue elapsed_ms_since_start=${Date.now() - transitionStartedAt}`
      });
    }
    if (roomNavigationIntentEpochRef.current !== navigationRequestId) {
      return false;
    }
    appendDiagnosticLog({
      timestampMs: Date.now(),
      source: "room.transition",
      message: `stage=before_api_select elapsed_ms_since_start=${Date.now() - transitionStartedAt}`
    });
    let nextSnapshot: DesktopSnapshot;
    try {
      nextSnapshot = await settleCommandSnapshot(api.selectRoom(roomId, input));
    } catch {
      return false;
    }
    if (roomNavigationIntentEpochRef.current !== navigationRequestId) {
      return false;
    }
    const committed =
      nextSnapshot.state.ui.navigation.active_room_id === roomId &&
      nextSnapshot.state.ui.timeline.room_id === roomId;
    appendDiagnosticLog({
      timestampMs: Date.now(),
      source: "room.transition",
      message: `stage=after_api_select elapsed_ms=${Date.now() - transitionStartedAt} committed_active=${nextSnapshot.state.ui.navigation.active_room_id === roomId} timeline_matches=${nextSnapshot.state.ui.timeline.room_id === nextSnapshot.state.ui.navigation.active_room_id}`
    });
    if (!committed) {
      return false;
    }
    const primaryViewUpdateStartedAt = Date.now();
    appendDiagnosticLog({
      timestampMs: primaryViewUpdateStartedAt,
      source: "room.transition",
      message: `stage=before_primary_view_update previous_view=${primaryView} next_view=timeline elapsed_ms_since_start=${primaryViewUpdateStartedAt - transitionStartedAt}`
    });
    setPrimaryView("timeline");
    appendDiagnosticLog({
      timestampMs: Date.now(),
      source: "room.transition",
      message: `stage=after_primary_view_update elapsed_ms=${Date.now() - primaryViewUpdateStartedAt} elapsed_ms_since_start=${Date.now() - transitionStartedAt}`
    });
    appendDiagnosticLog({
      timestampMs: Date.now(),
      source: "room.transition",
      message: `stage=after_state_reconcile elapsed_ms_since_start=${Date.now() - transitionStartedAt}`
    });
    appendDiagnosticLog({
      timestampMs: Date.now(),
      source: "room.transition",
      message: `stage=select_done active_changed=${nextSnapshot.state.ui.navigation.active_room_id !== previousActiveRoomId} timeline_matches=${nextSnapshot.state.ui.timeline.room_id === nextSnapshot.state.ui.navigation.active_room_id}`
    });
    return true;
  }

  async function openRoomUserProfile(roomId: string, userId: string) {
    const current = getAppStoreSnapshot();
    if (
      current?.state.ui.navigation.active_room_id !== roomId ||
      current.state.ui.timeline.room_id !== roomId
    ) {
      return;
    }
    const navigationRequestId = roomNavigationIntentEpochRef.current;
    const settingsRequestId = ++roomSettingsRequestRef.current;
    const isCurrent = () => {
      const latest = getAppStoreSnapshot();
      return (
        roomNavigationIntentEpochRef.current === navigationRequestId &&
        roomSettingsRequestRef.current === settingsRequestId &&
        latest?.state.ui.navigation.active_room_id === roomId &&
        latest.state.ui.timeline.room_id === roomId
      );
    };

    roomSettingsLoadRef.current = null;
    const next = await settleCommandSnapshot(api.loadRoomSettings(roomId));
    // #1540: settings that did not load still leave the room open; the
    // Profile then shows the account-wide profile instead of doing nothing.
    if (
      !isCurrent() ||
      next.state.ui.navigation.active_room_id !== roomId ||
      next.state.ui.timeline.room_id !== roomId
    ) {
      return;
    }
    setPeoplePanelScope({ kind: "room", roomId });
    setSelectedProfileUserId(userId);
    await setRightPanelModeClosingFocusedContext("profile", isCurrent);
  }

  async function openDmUserInfo(roomId: string, userId: string) {
    if (await selectRoom(roomId)) {
      await openRoomUserProfile(roomId, userId);
    }
  }

  async function openPeoplePanel() {
    const roomId = snapshotRef.current?.state.ui.navigation.active_room_id;
    const navigationRequestId = roomNavigationIntentEpochRef.current;
    const requestId = ++roomSettingsRequestRef.current;
    const isCurrent = () =>
      roomSettingsRequestRef.current === requestId &&
      roomNavigationIntentEpochRef.current === navigationRequestId &&
      snapshotRef.current?.state.ui.navigation.active_room_id === roomId;

    setPeoplePanelScope(roomId ? { kind: "room", roomId } : null);
    setSelectedProfileUserId(null);
    await setRightPanelModeClosingFocusedContext("people", isCurrent);
    if (!roomId || !isCurrent()) return;

    roomSettingsLoadRef.current = null;
    const next = await settleCommandSnapshot(api.loadRoomSettings(roomId));
    if (
      !isCurrent() ||
      next.state.ui.navigation.active_room_id !== roomId ||
      !exactRoomSettingsForRoom(next, roomId)
    ) {
      return;
    }
  }

  async function openHomeActivityView(trigger: ActivityOpenTrigger = "activity_sidebar", input: import("./backend/desktopApi").NavigationInput = "programmatic") {
    // Reached only from the sidebar and the Space rail: both are the user's own
    // selection, so the input gate that protects programmatic restores does not
    // apply here.
    retireDeferredNotificationActivation("pointer");
    setHomeSelection({ kind: "activity" });
    await openHomeSelection({ kind: "activity" }, trigger, input);
  }

  async function openHomeExploreView() {
    retireDeferredNotificationActivation("pointer");
    setHomeSelection({ kind: "explore" });
    await openHomeSelection({ kind: "explore" });
  }

  async function openHomeInvitesView() {
    retireDeferredNotificationActivation("pointer");
    setHomeSelection({ kind: "invites" });
    await openHomeSelection({ kind: "invites" });
  }

  useEffect(() => {
    if (
      initialHomeSelectionApplied.current ||
      !snapshot ||
      snapshot.state.domain.session.kind !== "ready" ||
      !snapshot.sidebar.account_home.is_active ||
      snapshot.state.ui.navigation.active_space_id !== null ||
      snapshot.state.ui.navigation.active_room_id !== null
    ) {
      return;
    }
    initialHomeSelectionApplied.current = true;
    runInBackground(openHomeSelection(homeSelection, "initial_home"));
  }, [
    homeSelection,
    openHomeSelection,
    snapshot?.sidebar.account_home.is_active,
    snapshot?.state.ui.navigation.active_room_id,
    snapshot?.state.domain.session.kind,
    snapshot?.state.ui.navigation.active_space_id
  ]);

  async function openInvitesView() {
    setPrimaryView("invites");
  }

  async function openExploreView() {
    setPrimaryView("explore");
  }

  async function closeActivityView() {
    await settleCommand(api.closeActivity());
    setPrimaryView("timeline");
  }

  async function setActivityTab(tab: ActivityTab) {
    await settleCommand(api.setActivityTab(tab));
  }

  async function paginateActivity(tab: ActivityTab, cursor: string | null) {
    await settleCommand(api.paginateActivity(tab, cursor));
  }

  async function retryActivityResolution() {
    await settleCommand(api.retryActivityResolution());
  }

  async function markActivityRead(target: ActivityMarkReadTarget) {
    await settleCommand(api.markActivityRead(target));
  }

  async function queryDirectory(termOverride?: string) {
    if (isBusy) {
      return;
    }
    const term = (termOverride ?? directorySearchDraft).trim();
    await settleCommand(
      api.queryDirectory({
        term: term || null,
        server_name: directoryServerDraft.trim() || null,
        limit: 20,
        since: null
      })
    );
  }

  /**
   * Submit the Explore search field.
   *
   * A full address pasted here still routes to preview rather than returning
   * "no public rooms found": a directory text search cannot find a room
   * addressed by id at all, so refusing it would only punish the paste (#330).
   */
  async function submitDirectorySearch() {
    if (isBusy) {
      return;
    }
    const submission = resolveDirectorySubmission(directorySearchDraft);
    switch (submission.kind) {
      case "empty":
        return;
      case "join":
        setDirectoryAddressNotice(null);
        await previewJoinTarget(submission.roomIdOrAlias, submission.viaServers);
        return;
      case "user":
        setDirectoryAddressNotice("user");
        return;
      case "search":
        setDirectoryAddressNotice(null);
        await queryDirectory(submission.term);
    }
  }

  /**
   * Submit the Explore address field.
   *
   * Shares `resolveDirectorySubmission` with the search field so the two entry
   * points cannot classify the same string differently. Ordinary words are not
   * an address, and a user id is not joinable, so both are explained rather
   * than silently ignored.
   */
  async function submitDirectoryAddress() {
    if (isBusy) {
      return;
    }
    const submission = resolveDirectorySubmission(directoryAddressDraft);
    switch (submission.kind) {
      case "empty":
        return;
      case "join":
        setDirectoryAddressNotice(null);
        await previewJoinTarget(submission.roomIdOrAlias, submission.viaServers);
        return;
      case "user":
        setDirectoryAddressNotice("user");
        return;
      case "search":
        setDirectoryAddressNotice("notRecognized");
    }
  }

  /**
   * Show what a target actually is before joining it.
   *
   * Every way of naming a room — a link, a typed id, a directory result — comes
   * through here, so the user never joins something sight unseen and the two
   * entry points cannot drift apart.
   */
  async function previewJoinTarget(roomIdOrAlias: string, viaServers: string[]) {
    const directory = snapshot?.state.domain.directory;
    if (directory?.join.kind === "joining" || directory?.preview.kind === "loading") {
      return;
    }
    const joined = snapshot?.state.domain.rooms.find(
      (room) => room.room_id === roomIdOrAlias
    );
    if (joined) {
      await selectRoom(joined.room_id);
      return;
    }
    await settleCommand(api.previewJoinTarget(roomIdOrAlias, viaServers));
  }

  /** Join the previewed room, reusing exactly the target that resolved it. */
  async function confirmDirectoryJoin() {
    const preview = snapshot?.state.domain.directory.preview;
    if (preview?.kind !== "ready") {
      return;
    }
    // A room already in the list is navigation. A preview that reports
    // membership the room list has not caught up to still goes through join,
    // which is idempotent and is what makes the local state catch up.
    const joined = snapshot?.state.domain.rooms.find(
      (room) => room.room_id === preview.room.room_id
    );
    if (joined) {
      await dismissDirectoryPreview();
      await selectRoom(joined.room_id);
      return;
    }
    await settleCommand(
      api.joinDirectoryRoom(preview.room_id_or_alias, preview.via_servers)
    );
    setPrimaryView("timeline");
  }

  async function dismissDirectoryPreview() {
    await settleCommand(api.dismissDirectoryPreview());
  }

  /**
   * Open a Matrix entity a message linked to.
   *
   * An already-joined room is plain navigation. Anything else is handed to the
   * Rust-owned directory preview/join state machine by seeding Explore with the
   * target, so a linked room uses exactly the same path as a searched one
   * instead of growing a second join flow.
   */
  async function openMatrixTarget(target: MatrixPermalinkTarget) {
    if (target.kind === "user") {
      // #874: a `matrix.to` user permalink — a mention — names an account this
      // client can show in place. Dropping it left mention clicks dead in the
      // main timeline and sent the thread/search panes to the browser.
      // #1540: with a room open, take the sender-name route so Rust loads the
      // room's members and the Profile shows membership, role and moderation.
      const current = getAppStoreSnapshot();
      const openRoomId = current?.state.ui.navigation.active_room_id ?? null;
      if (openRoomId && current?.state.ui.timeline.room_id === openRoomId) {
        await openRoomUserProfile(openRoomId, target.userId);
        return;
      }
      setSelectedProfileUserId(target.userId);
      runInBackground(setRightPanelModeClosingFocusedContext("profile"));
      return;
    }
    const joined = snapshot?.state.domain.rooms.find(
      (room) => room.room_id === target.roomIdOrAlias
    );
    if (joined) {
      await selectRoom(joined.room_id);
      return;
    }
    setDirectorySearchDraft(target.roomIdOrAlias);
    await previewJoinTarget(target.roomIdOrAlias, target.viaServers);
  }

  async function joinDirectoryRoom(room: DirectoryRoomSummary) {
    if (isBusy) {
      return;
    }
    // A public space frequently has no canonical alias, so fall back to the
    // room id rather than leaving the result findable but unjoinable.
    const alias = room.canonical_alias?.trim() || null;
    const target = alias ?? room.room_id;
    const viaServer = serverNameFromMatrixId(target);
    await previewJoinTarget(target, viaServer ? [viaServer] : []);
  }

  function openCreateDialog(kind: "room" | "space") {
    createDialogEpochRef.current += 1;
    setCreateRoomAliasCollision(null);
    setCreateRoomManualAlias(null);
    setCreateDraftName("");
    const defaults = defaultCreateRoomDialogOptions(
      snapshotRef.current?.sidebar.create_room_defaults
    );
    setCreateRoomDraftOptions(defaults);
    if (kind === "room") {
      // #1177: a fresh, distinct access-editor lifetime. Rust seeds its effective
      // selection from the legacy preset before target editing.
      const sessionId = ++createAccessSessionRef.current;
      setCreateAccessSessionId(sessionId);
      void api
        .setRoomAccessDraft({
          kind: "open",
          scope: { kind: "create", sessionId },
          create: {
            visibility: defaults.visibility,
            invitedOnly: defaults.invitedOnly,
            parentSpaceId: snapshotRef.current?.state.ui.navigation.active_space_id ?? null
          }
        })
        .catch(() => undefined);
    } else {
      setCreateAccessSessionId(0);
    }
    setCreateDialog(kind);
  }

  function closeCreateDialog() {
    createDialogEpochRef.current += 1;
    setCreateRoomAliasCollision(null);
    setCreateRoomManualAlias(null);
    setCreateDialog(null);
    setCreateDraftName("");
    setCreateRoomDraftOptions(defaultCreateRoomDialogOptions());
    if (createAccessSessionId !== 0) {
      // Retire exactly this session; an in-flight command from an older one is
      // rejected by Rust rather than recreating its draft.
      void api
        .setRoomAccessDraft({
          kind: "reset",
          scope: { kind: "create", sessionId: createAccessSessionId }
        })
        .catch(() => undefined);
    }
  }

  function openNewDmDialog() {
    setNewDmDraftUserId("");
    setNewDmDialogOpen(true);
  }

  function closeNewDmDialog() {
    setNewDmDialogOpen(false);
    setNewDmDraftUserId("");
  }

  async function openInviteUserDialog(roomId: string, title: string) {
    const accountOwnerKey = readyAccountOwnerKey(snapshotRef.current);
    if (!accountOwnerKey) {
      return;
    }
    const epoch = ++inviteWorkflowLifetimeEpochRef.current;
    setInviteUserDraftQuery("");
    setInviteUserDialog({ roomId, title });
    setInviteUserDialogVisible(true);
    try {
      const settingsSnapshot = await settleCommandSnapshot(api.loadRoomSettings(roomId));
      if (
        inviteWorkflowLifetimeEpochRef.current !== epoch ||
        readyAccountOwnerKey(snapshotRef.current) !== accountOwnerKey ||
        readyAccountOwnerKey(settingsSnapshot) !== accountOwnerKey
      ) {
        return;
      }
      const nextSnapshot = await settleCommandSnapshot(api.openInviteWorkflow(roomId));
      if (
        inviteWorkflowLifetimeEpochRef.current !== epoch ||
        readyAccountOwnerKey(snapshotRef.current) !== accountOwnerKey ||
        readyAccountOwnerKey(nextSnapshot) !== accountOwnerKey ||
        nextSnapshot.state.domain.invite_workflow?.query.room_id !== roomId
      ) {
        return;
      }
      setInviteUserDraftQuery(nextSnapshot.state.domain.invite_workflow.query.query);
    } catch {
      if (
        inviteWorkflowLifetimeEpochRef.current === epoch &&
        readyAccountOwnerKey(snapshotRef.current) === accountOwnerKey
      ) {
        appendDiagnosticLog({
          timestampMs: Date.now(),
          source: "invite.workflow",
          message: "surface=room operation=open outcome=transport_rejected"
        });
      }
    }
  }

  async function closeInviteUserDialog() {
    const accountOwnerKey = readyAccountOwnerKey(snapshotRef.current);
    const epoch = ++inviteWorkflowLifetimeEpochRef.current;
    setInviteUserDialog(null);
    setInviteUserDialogVisible(false);
    setInviteUserDraftQuery("");
    try {
      await settleCommand(api.closeInviteWorkflow());
    } catch {
      if (
        inviteWorkflowLifetimeEpochRef.current === epoch &&
        readyAccountOwnerKey(snapshotRef.current) === accountOwnerKey
      ) {
        appendDiagnosticLog({
          timestampMs: Date.now(),
          source: "invite.workflow",
          message: "surface=room operation=close outcome=transport_rejected"
        });
      }
    }
  }

  async function openRoomInfoFromInvite() {
    if (!inviteUserDialog) {
      return;
    }
    setInviteUserDialogVisible(false);
    await setRightPanelModeClosingFocusedContext("roomInfo");
  }

  async function openRecoveryFromInvite() {
    if (!inviteUserDialog) {
      return;
    }
    setInviteUserDialogVisible(false);
    await setRightPanelModeClosingFocusedContext("recovery");
  }

  async function returnToInviteUserDialog() {
    const dialog = inviteUserDialog;
    const accountOwnerKey = readyAccountOwnerKey(snapshotRef.current);
    if (!dialog || !accountOwnerKey) {
      return;
    }
    const epoch = ++inviteWorkflowLifetimeEpochRef.current;
    try {
      const settingsSnapshot = await settleCommandSnapshot(api.loadRoomSettings(dialog.roomId));
      if (
        inviteWorkflowLifetimeEpochRef.current !== epoch ||
        readyAccountOwnerKey(snapshotRef.current) !== accountOwnerKey ||
        readyAccountOwnerKey(settingsSnapshot) !== accountOwnerKey
      ) {
        return;
      }
      const nextSnapshot = await settleCommandSnapshot(api.openInviteWorkflow(dialog.roomId));
      if (
        inviteWorkflowLifetimeEpochRef.current !== epoch ||
        readyAccountOwnerKey(snapshotRef.current) !== accountOwnerKey ||
        readyAccountOwnerKey(nextSnapshot) !== accountOwnerKey ||
        nextSnapshot.state.domain.invite_workflow?.query.room_id !== dialog.roomId
      ) {
        return;
      }
      const workflow = nextSnapshot.state.domain.invite_workflow;
      setInviteUserDraftQuery(workflow.query.query);
      setInviteUserDialogVisible(true);
      await setRightPanelModeClosingFocusedContext("closed");
    } catch {
      if (
        inviteWorkflowLifetimeEpochRef.current === epoch &&
        readyAccountOwnerKey(snapshotRef.current) === accountOwnerKey
      ) {
        appendDiagnosticLog({
          timestampMs: Date.now(),
          source: "invite.workflow",
          message: "surface=room operation=reopen outcome=transport_rejected"
        });
      }
    }
  }

  async function updateInviteUserQuery(value: string) {
    const dialog = inviteUserDialog;
    const accountOwnerKey = readyAccountOwnerKey(snapshotRef.current);
    setInviteUserDraftQuery(value);
    if (!dialog || !accountOwnerKey) {
      return;
    }
    const epoch = ++inviteWorkflowLifetimeEpochRef.current;
    try {
      const nextSnapshot = await settleCommandSnapshot(api.searchInviteTargets(dialog.roomId, value));
      const query = nextSnapshot.state.domain.invite_workflow?.query;
      if (
        inviteWorkflowLifetimeEpochRef.current !== epoch ||
        readyAccountOwnerKey(snapshotRef.current) !== accountOwnerKey ||
        readyAccountOwnerKey(nextSnapshot) !== accountOwnerKey ||
        query?.room_id !== dialog.roomId ||
        query.query !== value
      ) {
        return;
      }
    } catch {
      if (
        inviteWorkflowLifetimeEpochRef.current === epoch &&
        readyAccountOwnerKey(snapshotRef.current) === accountOwnerKey
      ) {
        appendDiagnosticLog({
          timestampMs: Date.now(),
          source: "invite.workflow",
          message: "surface=room operation=search outcome=transport_rejected"
        });
      }
    }
  }

  async function selectInviteScope(scope: InviteScopeSelection) {
    const dialog = inviteUserDialog;
    if (!dialog) {
      return;
    }
    await settleCommand(api.setInviteScope(dialog.roomId, scope));
  }

  async function selectInviteTarget(userId: string) {
    const dialog = inviteUserDialog;
    if (!dialog) {
      return;
    }
    await settleCommand(api.selectInviteTarget(dialog.roomId, userId));
  }

  async function removeInviteTarget(userId: string) {
    await settleCommand(api.removeInviteTarget(userId));
  }

  async function acceptInvite(roomId: string) {
    if (isBusy) {
      return;
    }
    setInviteActionError(null);
    setIsBusy(true);
    try {
      const nextSnapshot = await settleCommandSnapshot(api.acceptInvite(roomId));
      // Element X presents an accepted Space through the Space room list,
      // rather than opening the Space as an ordinary room timeline. The
      // joined-room projection is the authoritative post-join signal here.
      if (nextSnapshot.state.domain.spaces.some((space) => space.space_id === roomId)) {
        await selectSpace(roomId);
        return;
      }
      if (!(await selectJoinedRoomIfPresent(nextSnapshot.state.domain.rooms, roomId, selectRoom))) {
        return;
      }
    } catch (error) {
      setInviteActionError({ roomId, action: "accept", kind: inviteActionFailureKind(error) });
      appendDiagnosticLog({
        timestampMs: Date.now(),
        source: "invite.action",
        message: "action=accept outcome=failed"
      });
    } finally {
      setIsBusy(false);
    }
  }

  async function declineInvite(roomId: string) {
    if (isBusy) {
      return;
    }
    setInviteActionError(null);
    setIsBusy(true);
    try {
      await settleCommand(api.declineInvite(roomId));
    } catch {
      setInviteActionError({ roomId, action: "decline", kind: "generic" });
      appendDiagnosticLog({
        timestampMs: Date.now(),
        source: "invite.action",
        message: "action=decline outcome=failed"
      });
    } finally {
      setIsBusy(false);
    }
  }

  async function joinRoom(roomId: string) {
    const trimmedRoomId = roomId.trim();
    if (!trimmedRoomId || isBusy) {
      return;
    }
    setIsBusy(true);
    try {
      const nextSnapshot = await settleCommandSnapshot(api.joinRoom(trimmedRoomId));
      if (
        !(await selectJoinedRoomIfPresent(
          nextSnapshot.state.domain.rooms,
          trimmedRoomId,
          selectRoom
        ))
      ) {
        return;
      }
    } finally {
      setIsBusy(false);
    }
  }

  async function submitNewDmDialog() {
    const userId = newDmDraftUserId.trim();
    if (!userId || isBusy) {
      return;
    }
    setIsBusy(true);
    try {
      // The user typed this Matrix ID to start a chat, so it creates directly.
      await settleCommand(api.startDirectMessage(userId, true));
      closeNewDmDialog();
      setPrimaryView("timeline");
    } finally {
      setIsBusy(false);
    }
  }

  /**
   * #1702: a person-targeted start (sender avatar, People list, Profile) never
   * creates a room by itself. Core opens an existing direct chat or reports it
   * missing; only the confirmation's "Start chat" asks it to create one.
   */
  async function startDirectMessage(userId: string, displayLabel: string) {
    const trimmedUserId = userId.trim();
    if (!trimmedUserId) {
      return;
    }
    // #1518: the pending state is Rust's `basic_operation`, which the Profile
    // renders; a renderer-wide busy flag would silently drop this press. A
    // repeated press only asks again, so it can never queue a creation, and a
    // lookup another press has since replaced neither navigates nor asks.
    const lookup = ++directMessageLookupRef.current;
    const settlement = await settleCommand(api.startDirectMessage(trimmedUserId, false));
    if (lookup !== directMessageLookupRef.current) {
      return;
    }
    if (settlement.status === "missing") {
      setDirectMessageConfirmation({ userId: trimmedUserId, name: displayLabel || trimmedUserId });
      return;
    }
    await showStartedDirectMessage();
  }

  async function confirmDirectMessage() {
    const target = directMessageConfirmation;
    // A second press while the first is in flight must not create twice.
    if (!target || directMessageConfirmPendingRef.current) {
      return;
    }
    directMessageConfirmPendingRef.current = true;
    setDirectMessageConfirmBusy(true);
    try {
      await settleCommand(api.startDirectMessage(target.userId, true));
      setDirectMessageConfirmation(null);
      await showStartedDirectMessage();
    } finally {
      directMessageConfirmPendingRef.current = false;
      setDirectMessageConfirmBusy(false);
    }
  }

  async function showStartedDirectMessage() {
    setPrimaryView("timeline");
    await setRightPanelModeClosingFocusedContext("closed");
  }

  /**
   * #1494: Core decides whether a direct chat exists and whether the draft is
   * seeded. React only names the open room whose mounted editor already shows
   * text, so the user's own words are never replaced.
   */
  async function startAdvisoryDirectMessage(
    userId: string,
    text: string,
    createIfMissing: boolean
  ): Promise<AdvisoryDirectMessageSettlement> {
    const openRoomId = snapshot?.state.ui.timeline.room_id ?? null;
    const openEditorDocument = openRoomId
      ? capturedComposerDocument({ kind: "main", room_id: openRoomId })
      : undefined;
    const occupiedEditorRoomId =
      openEditorDocument && plainBodyFromDocument(openEditorDocument).trim() ? openRoomId : null;
    const settlement = await settleCommand(
      api.startAdvisoryDirectMessage(
        userId,
        documentFromText(text),
        createIfMissing,
        occupiedEditorRoomId
      )
    );
    if (settlement.status === "opened") {
      setPrimaryView("timeline");
      await setRightPanelModeClosingFocusedContext("closed");
    }
    return settlement;
  }

  async function submitInviteUserDialog() {
    const dialog = inviteUserDialog;
    const workflow = snapshot?.state.domain.invite_workflow ?? DEFAULT_INVITE_WORKFLOW;
    const userIds = workflow.selected_targets.map((target) => target.user_id);
    if (!dialog || userIds.length === 0 || isBusy) {
      return;
    }
    setIsBusy(true);
    try {
      const scope = workflow.selected_scope ?? inviteScopeFromWorkflow(workflow);
      const nextSnapshot = await settleCommandSnapshot(api.inviteTargets(dialog.roomId, userIds, scope));
      const operation = nextSnapshot.state.domain.invite_workflow?.operation;
      const shouldRefreshRoomPeople =
        operation?.kind === "completed" &&
        operation.results.some(
          (result) => result.kind === "invited" && result.destination.kind === "room"
        );
      if (shouldRefreshRoomPeople) {
        // The invite event is not a joined-members sync update for the inviter.
        // Reload the authoritative member projection while the dialog is still
        // open so People shows the new invite immediately after it closes (#914).
        await settleCommandSnapshot(api.loadRoomSettings(dialog.roomId));
      }
      const hasNotice = operation?.kind === "completed" && operation.notice;
      const hasFailedResult =
        operation?.kind === "completed" &&
        operation.results.some((result) => result.kind === "failed");
      if (!hasNotice && !hasFailedResult) {
        await closeInviteUserDialog();
      }
    } finally {
      setIsBusy(false);
    }
  }

  async function submitCreateDialog() {
    const epoch = createDialogEpochRef.current;
    const kind = createDialog;
    const name = createDraftName.trim();
    const activeSpaceIdForCreatedRoom =
      kind === "room" ? snapshot?.state.ui.navigation.active_space_id ?? null : null;
    const activeSpaceNameForCreatedRoom =
      snapshot?.sidebar.space_rail.find((space) => space.space_id === activeSpaceIdForCreatedRoom)
        ?.display_name ?? "";
    // Guard against double-submit: a create already in flight (isBusy) or a
    // pending basic_operation (Rust-owned) must block re-entry.
    // #1023: only a Space needs a name; an unnamed room omits `m.room.name`
    // and shows the SDK-calculated name.
    if (
      !kind ||
      (kind === "space" && !name) ||
      (kind === "room" &&
        createRoomDraftOptions.visibility === "public" &&
        (!createRoomAddressPreview ||
          createRoomAddressPreview.error !== null ||
          // #1416: Create waits for the advisory check of the shown address;
          // an address in use blocks it, an incomplete check does not.
          shownRoomAddressAvailability?.kind !== "checked" ||
          shownRoomAddressAvailability.availability === "inUse")) ||
      isBusy ||
      (snapshot && snapshot.state.ui.basic_operation.kind !== "idle")
    ) {
      return;
    }
    setIsBusy(true);
    try {
      const createRoomDraftState = snapshotRef.current?.state.domain.room_management.draft ?? null;
      // Only this create session's own draft may shape the submitted policy or
      // history; a Room Info draft left open elsewhere must not leak into it.
      const createRoomDraft =
        createRoomDraftState?.scope.kind === "create" &&
        createRoomDraftState.scope.sessionId === createAccessSessionId
          ? createRoomDraftState
          : null;
      const createRoomRequest =
        kind === "room"
          ? createRoomRequestFromDraft(
              name,
              displayedCreateRoomOptions,
              activeSpaceIdForCreatedRoom,
              createRoomDraft
            )
          : null;
      let spaceLinkFailure: OperationFailureKind | null = null;
      if (kind === "space") {
        await settleCommand(api.createSpace(name));
      } else {
        spaceLinkFailure = (await settleCommand(api.createRoom(createRoomRequest!))).spaceLinkFailure ?? null;
      }
      if (epoch === createDialogEpochRef.current) closeCreateDialog();
      if (spaceLinkFailure && activeSpaceIdForCreatedRoom) {
        setCreatedRoomLinkFailure({
          spaceId: activeSpaceIdForCreatedRoom,
          spaceName: activeSpaceNameForCreatedRoom,
          roomName: name,
          reason: spaceLinkFailure
        });
      }
    } catch (error) {
      if (kind === "room" && typeof error === "object" && error !== null && "kind" in error && error.kind === "aliasInUse") {
        if (epoch === createDialogEpochRef.current) {
          const localpart = displayedCreateRoomOptions.aliasLocalpart;
          const server = createRoomAddressPreview?.server_name ?? "";
          setCreateRoomAliasCollision({
            localpart,
            fullAddress: createRoomAddressPreview?.full_alias ?? `#${localpart}:${server}`,
            server,
            roomName: name
          });
          // Refresh the advisory result so an alternative is offered at once.
          void api.checkRoomAddressAvailability(localpart).catch(() => undefined);
        }
        return;
      }
      if (typeof error === "object" && error !== null && "message" in error && typeof error.message === "string") {
        throw new Error(error.message);
      }
      throw error;
    } finally {
      setIsBusy(false);
    }
  }

  async function setComposerReplyTarget(roomId: string, eventId: string) {
    await settleCommand(api.setComposerReplyTarget(roomId, eventId));
  }

  async function addExistingRoomToSpace(spaceId: string, roomId: string) {
    // The pending/added/failed row comes from the Rust snapshot; the command
    // returns at admission.
    await settleCommand(api.setSpaceChild(spaceId, roomId));
  }

  async function cancelComposerReply() {
    await settleCommand(api.cancelComposerReply());
  }

  async function setThreadComposerReplyTarget(roomId: string, rootEventId: string, eventId: string) {
    await settleCommand(api.setThreadComposerReplyTarget(roomId, rootEventId, eventId));
  }

  async function cancelThreadComposerReply(roomId: string, rootEventId: string) {
    await settleCommand(api.cancelThreadComposerReply(roomId, rootEventId));
  }

  function beginComposerOperation(scope: ComposerDraftScope): {
    capture: ComposerDraftOperationCapture;
    lease: NonNullable<ReturnType<ComposerDraftLifecycleRegistry["snapshot"]>>;
  } | null {
    const lease = composerDraftLifecycleRegistryRef.current!.snapshot(scope);
    if (!lease?.leaseId) return null;
    return {
      capture: composerDraftLifecycleRegistryRef.current!.beginOperation(scope),
      lease
    };
  }

  function composerOperationCanApply(
    admitted: {
      capture: ComposerDraftOperationCapture;
      lease: NonNullable<ReturnType<ComposerDraftLifecycleRegistry["snapshot"]>>;
    },
    capturedRevision: ComposerDraftRevision
  ): boolean {
    return composerDraftLifecycleRegistryRef.current!.settleOperationCompletion(
      admitted.capture,
      admitted.lease.leaseId,
      capturedRevision
    );
  }

  function settleComposerOperation(
    admitted: {
      capture: ComposerDraftOperationCapture;
    },
    releaseAcceptedRevision = true
  ): void {
    const { capture } = admitted;
    composerDraftLifecycleRegistryRef.current!.settleOperation(capture, {
      releaseAcceptedRevision
    });
  }

  function reserveComposerAcceptedRevision(
    admitted: { capture: ComposerDraftOperationCapture },
    draftRevision: ComposerDraftRevision
  ): boolean {
    try {
      composerDraftLifecycleRegistryRef.current!.reserveAcceptedRevision(
        admitted.capture,
        draftRevision
      );
      return true;
    } catch {
      settleComposerOperation(admitted);
      return false;
    }
  }

  function currentComposerDraftRevision(
    scope: ComposerDraftScope,
    lease: NonNullable<ReturnType<ComposerDraftLifecycleRegistry["snapshot"]>>
  ): ComposerDraftRevision {
    return composerDraftLifecycleRegistryRef.current!.snapshot(scope)?.revision ?? lease.revision;
  }

  /**
   * Sends the staged attachments only.
   *
   * Deliberately separate from `sendText`: the composer draft is never read,
   * sent, or cleared here, just as `sendText` never dispatches attachments.
   * #1130: Core does not accept the room's composer draft for this send, so the
   * text a user typed before pasting an image stays in the composer instead of
   * being deleted without ever having been sent.
   */
  async function sendStagedAttachments() {
    if (stagedUploadSendInFlightRef.current) {
      return;
    }
    stagedUploadSendInFlightRef.current = true;
    try {
      await sendStagedAttachmentsInner();
    } finally {
      stagedUploadSendInFlightRef.current = false;
    }
  }

  async function sendStagedAttachmentsInner() {
    const roomId = snapshot?.state.ui.timeline.room_id;
    const account = readyComposerDraftAccountOwner(snapshot);
    const accountOwner = account ? composerDraftAccountOwnerKey(account) : null;
    const target: ComposerTarget | null = roomId ? { kind: "main", room_id: roomId } : null;
    const uploads = snapshot?.state.ui.timeline.staged_uploads ?? [];
    if (!roomId || !target || !account || !accountOwner || uploads.length === 0) {
      return;
    }
    if (!uploadStagingItemsAreSendable(uploads)) {
      return;
    }
    // A busy or retired renderer must not enqueue; the renderer lease fences it.
    const scope = composerDraftScope(account, target);
    const admitted = beginComposerOperation(scope);
    if (!admitted) return;
    // #1130/#1204: Core decides whether this send consumes the draft — a single
    // attachment whose caption is the text the renderer is showing. The text is
    // captured before any await, and the acceptance is reserved so input typed right
    // after the send receives a newer revision instead of racing the clear.
    const capturedDraft = capturedComposerDocument(target);
    // Captured before the send so a later, independently advanced command revision
    // cannot masquerade as newer local input (the established text path does the
    // same with `localRevisionAtSubmission`).
    const localRevisionAtSubmission = mainComposerOverlayRef.current?.revision ?? null;
    const draftRevision = currentComposerDraftRevision(scope, admitted.lease);
    if (!reserveComposerAcceptedRevision(admitted, draftRevision)) {
      return;
    }
    for (const item of uploads) {
      latestTextMutationQueueRef.current.invalidate(
        `caption:main:${roomId}:${item.staged_id}`
      );
    }
    // #1208: a prepared send that returns is accepted — Core advances the draft
    // revision whether or not the send consumes the content — so only a thrown
    // command releases the speculative reservation. A receipt-reconciliation
    // failure is presentation, not rejection.
    let accepted = false;
    try {
      const response = await api.sendPreparedUploads(
        account,
        admitted.lease.leaseId,
        admitted.lease.rendererGeneration,
        target,
        draftRevision,
        capturedDraft
      );
      accepted = true;
      await applyCommandReceipt(response);
      // Only Core's answer clears anything, and only through the established clear
      // path: dropping the overlay reference here would make that path early-return
      // and leave both the registry overlay and the mounted editor showing the text.
      // Read the overlay at the clear point: input that arrived between the response
      // and here has a different revision and keeps the text, and a command revision
      // that advanced on its own is not mistaken for a local edit.
      const overlay = mainComposerOverlayRef.current;
      if (response.consumedDraft && overlay && overlay.revision === localRevisionAtSubmission) {
        cancelComposerDraftPersist(scope);
        clearLocalComposerDraft(scope);
      }
    } catch {
      // Command failures are surfaced through the Rust-owned error/event path.
    } finally {
      settleComposerOperation(admitted, !accepted);
    }
  }

  async function sendText(documentOverride?: ComposerDocument) {
    const roomId = snapshot?.state.ui.timeline.room_id;
    const sendDocument = documentOverride ?? composerDocument;
    const body = plainBodyFromDocument(sendDocument);
    const account = readyComposerDraftAccountOwner(snapshot);
    const accountOwner = account ? composerDraftAccountOwnerKey(account) : null;
    const target: ComposerTarget | null = roomId ? { kind: "main", room_id: roomId } : null;
    appendComposerSubmitDiagnostic(
      "main",
      "received",
      `room_present=${Boolean(roomId)} account_ready=${Boolean(account && accountOwner)} body_present=${Boolean(body.trim())}`
    );
    // Text only. Staged attachments have their own send in the staging panel,
    // so this never dispatches them and never leaves the draft silently unsent.
    if (!roomId || !target || !account || !accountOwner || !body.trim()) {
      const reason = !roomId
        ? "room_missing"
        : !account || !accountOwner
          ? "account_not_ready"
          : "empty_body";
      appendComposerSubmitDiagnostic("main", "blocked", `reason=${reason}`);
      return;
    }
    // Reply semantics are Rust-owned: dispatch sendReply when the composer is
    // in reply mode, otherwise plain sendText.
    const composerMode = snapshot?.state.ui.timeline.composer.mode ?? "Plain";
    const submissionController = submissionRegistryRef.current!.forTarget(mainSubmissionTarget(roomId));
    const submissionId = submissionController.begin();
    if (submissionId === null) {
      appendComposerSubmitDiagnostic("main", "blocked", "reason=submission_in_progress");
      return;
    }

    if (submissionController.payload(submissionId) === undefined) {
      const scope = composerDraftScope(account, target);
      const draftRevision =
        composerDraftLifecycleRegistryRef.current!.snapshot(scope)?.revision ??
        COMPOSER_DRAFT_REVISION_ZERO;
      const localRevisionAtSubmission = mainComposerOverlayRef.current?.revision ?? null;
      submissionController.capture(submissionId, {
        roomId,
        body,
        document: sendDocument,
        composerMode,
        draftRevision,
        localRevisionAtSubmission,
        account,
        accountOwner,
        scope
      });
    }
    const captured = submissionController.payload<{
      roomId: string;
      body: string;
      document: ComposerDocument;
      composerMode: typeof composerMode;
      draftRevision: ComposerDraftRevision;
      localRevisionAtSubmission: ComposerDraftRevision | null;
      account: { homeserver: string; userId: string; deviceId: string };
      accountOwner: string;
      scope: ComposerDraftScope;
    }>(submissionId)!;

    qaSendStarted.current = true;
    qaSendBaselineErrorCount.current = snapshot?.state.ui.errors.length ?? 0;
    qaSendBaselineTimelineItems.current = snapshot?.timeline.length ?? 0;
    qaSendPending.current = true;
    setQaSendStatus("pending");
    if (snapshot) {
      appendDiagnosticLog({
        timestampMs: Date.now(),
        source: "e2ee.send",
        message: e2eeSendDiagnosticMessage(snapshot, roomId)
      });
    }
    const admitted = beginComposerOperation(captured.scope);
    if (!admitted) {
      appendComposerSubmitDiagnostic("main", "blocked", "reason=draft_operation_not_admitted");
      submissionController.reject(submissionId);
      return;
    }
    if (!reserveComposerAcceptedRevision(admitted, captured.draftRevision)) {
      appendComposerSubmitDiagnostic("main", "blocked", "reason=draft_revision_not_reserved");
      submissionController.reject(submissionId);
      return;
    }
    let accepted = false;
    try {
      appendComposerSubmitDiagnostic(
        "main",
        "dispatch",
        `mode=${captured.composerMode === "Plain" ? "plain" : "reply"}`
      );
      const nextSnapshot =
        captured.composerMode === "Plain"
          ? await api.sendText(
              captured.account,
              admitted.lease.leaseId,
              admitted.lease.rendererGeneration,
              submissionId,
              captured.roomId,
              captured.document,
              captured.draftRevision
            )
          : await api.sendReply(
              captured.account,
              admitted.lease.leaseId,
              admitted.lease.rendererGeneration,
              submissionId,
              captured.roomId,
              captured.composerMode.Reply.in_reply_to_event_id,
              captured.document,
              captured.draftRevision
            );
      accepted =
        nextSnapshot.submissionId === submissionId && nextSnapshot.outcome === "accepted";
      await applyCommandReceipt(nextSnapshot.settlement);
      const settledSnapshot = getAppStoreSnapshot();
      if (!accepted) {
        if (submissionAccountOwnerRef.current !== captured.accountOwner) {
          return;
        }
        appendComposerSubmitDiagnostic("main", "settled", "outcome=rejected_by_backend");
        submissionController.reject(submissionId);
        return;
      }
      const canApply = composerOperationCanApply(admitted, captured.draftRevision);
      if (!canApply || submissionAccountOwnerRef.current !== captured.accountOwner) {
        appendComposerSubmitDiagnostic("main", "settled", "outcome=stale_context_ignored");
        return;
      }
      submissionController.accept(submissionId);
      appendComposerSubmitDiagnostic("main", "settled", "outcome=accepted");
      const hasNewerDraft =
        mainComposerOverlayRef.current?.revision !== captured.localRevisionAtSubmission;
      if (!hasNewerDraft) {
        cancelComposerDraftPersist(captured.scope);
        clearLocalComposerDraft(captured.scope);
        updateComposerTypingSignal(roomId, "");
      }
      if (!isTauriRuntime() && settledSnapshot) {
        const completionStatus = qaSendSmokeCompletionStatus(
          settledSnapshot,
          qaSendBaselineErrorCount.current,
          qaSendBaselineTimelineItems.current
        );
        qaSendPending.current = completionStatus === "pending";
        setQaSendStatus(completionStatus);
      }
    } catch (error) {
      if (submissionAccountOwnerRef.current !== captured.accountOwner) {
        return;
      }
      if (accepted) {
        // Core accepted; only the receipt projection failed. Do not offer an
        // unknown-retry that would reserve a revision Core already advanced.
        submissionController.accept(submissionId);
        appendComposerSubmitDiagnostic("main", "settled", "outcome=accepted_receipt_unreconciled");
        return;
      }
      const disposition = classifySubmissionFailure(error);
      appendComposerSubmitDiagnostic(
        "main",
        "settled",
        `outcome=failed failure_class=${disposition.kind}`
      );
      if (disposition.kind === "unknown") {
        submissionController.markUnknown(submissionId, disposition.reason);
      } else {
        submissionController.reject(submissionId);
      }
      qaSendPending.current = false;
      setQaSendStatus("failed");
      return;
    } finally {
      // #1208: release the reserved revision only when Core did not accept the
      // submission, so an unchanged retry passes Core's revision fence.
      settleComposerOperation(admitted, !accepted);
    }
  }

  useEffect(() => {
    if (submissionRegistryRef.current && snapshot) {
      reconcileComposerSubmissionSnapshot(
        submissionRegistryRef.current,
        snapshot.state.ui.timeline
      );
    }
  }, [snapshot]);

  async function startPoll(payload: import("./components/PollCreatorDialog").StartPollPayload) {
    const roomId = snapshot?.state.ui.timeline.room_id;
    if (!roomId) {
      return;
    }
    try {
      const admission = await api.startPoll(
        roomId,
        payload.question,
        payload.options,
        payload.kind,
        payload.maxSelections
      );
      await applyCommandReceipt(admission);
    } catch {
      // Command failures are surfaced through the Rust-owned error/event path.
    }
  }

  async function scheduleSend(sendAtMs: number, documentOverride?: ComposerDocument) {
    const roomId = snapshot?.state.ui.timeline.room_id;
    const document = documentOverride ?? composerDocument;
    const body = plainBodyFromDocument(document);
    const account = readyComposerDraftAccountOwner(snapshot);
    const accountOwner = account ? composerDraftAccountOwnerKey(account) : null;
    if (!roomId || !account || !accountOwner || !body.trim() || stagedUploads.length > 0) {
      return;
    }

    const target: ComposerTarget = { kind: "main", room_id: roomId };
    const scope = composerDraftScope(account, target);
    const admitted = beginComposerOperation(scope);
    if (!admitted) return;
    const draftRevision = currentComposerDraftRevision(scope, admitted.lease);
    if (!reserveComposerAcceptedRevision(admitted, draftRevision)) return;
    const localRevisionAtSubmission = mainComposerOverlayRef.current?.revision ?? null;
    let accepted = false;
    try {
      const response = await api.scheduleSend(
        account,
        admitted.lease.leaseId,
        admitted.lease.rendererGeneration,
        target,
        document,
        sendAtMs,
        draftRevision
      );
      accepted = compareComposerDraftRevisions(response.acceptedRevision, draftRevision) > 0;
      await applyCommandReceipt(response.settlement);
      if (!accepted) return;
      const canApply = composerOperationCanApply(admitted, draftRevision);
      if (!canApply || submissionAccountOwnerRef.current !== accountOwner) return;
      const hasNewerDraft = mainComposerOverlayRef.current?.revision !== localRevisionAtSubmission;
      if (!hasNewerDraft) {
        cancelComposerDraftPersist(scope);
        clearLocalComposerDraft(scope);
        updateComposerTypingSignal(roomId, "");
      }
    } catch {
      // Command failures are surfaced through the Rust-owned error/event path.
    } finally {
      // #1208: release the reserved revision only when Core did not accept the
      // schedule, so an unchanged retry passes Core's revision fence.
      settleComposerOperation(admitted, !accepted);
    }
  }

  async function cancelScheduledSend(scheduledId: string) {
    scheduledSendCommandsInFlightRef.current += 1;
    try {
      const admission = await api.cancelScheduledSend(scheduledId);
      rememberScheduledSendRequest(admission.requestId);
      await applyCommandReceipt(admission);
    } catch {
      // Command failures are surfaced through the Rust-owned error/event path.
    } finally {
      scheduledSendCommandsInFlightRef.current -= 1;
      if (scheduledSendCommandsInFlightRef.current === 0) {
        bufferedInvalidSendStateIdsRef.current.clear();
      }
    }
  }

  async function rescheduleScheduledSend(
    scheduledId: string,
    document: ComposerDocument,
    sendAtMs: number
  ) {
    scheduledSendCommandsInFlightRef.current += 1;
    try {
      const admission = await api.rescheduleScheduledSend(scheduledId, document, sendAtMs);
      rememberScheduledSendRequest(admission.requestId);
      await applyCommandReceipt(admission);
    } catch {
      // Command failures are surfaced through the Rust-owned error/event path.
    } finally {
      scheduledSendCommandsInFlightRef.current -= 1;
      if (scheduledSendCommandsInFlightRef.current === 0) {
        bufferedInvalidSendStateIdsRef.current.clear();
      }
    }
  }

  function updateComposerDraft(document: ComposerDocument) {
    const value = plainBodyFromDocument(document);
    const roomId = snapshot?.state.ui.timeline.room_id;
    const account = readyComposerDraftAccountOwner(snapshot);
    if (!roomId || !account) return;
    const target: ComposerTarget = { kind: "main", room_id: roomId };
    const scope = composerDraftScope(account, target);
    const lease = composerDraftLifecycleRegistryRef.current!.snapshot(scope);
    const revision = lease?.leaseId
      ? composerDraftLifecycleRegistryRef.current!.nextDraft(scope)
      : null;
    mainComposerOverlayRef.current = {
      scope,
      document,
      revision
    };
    composerDraftLifecycleRegistryRef.current!.setActiveOverlay(scope, document, revision);
    updateComposerTypingSignal(roomId, value);
    if (revision) queueComposerDraftPersist(scope, document, revision);
  }

  function updateComposerTypingSignal(roomId: string, value: string) {
    const isTyping = Boolean(value.trim());
    const previous = typingSignalRef.current;
    if (previous.roomId === roomId && previous.isTyping === isTyping) {
      return;
    }
    typingSignalRef.current = { roomId, isTyping };
    void api.setTyping(roomId, isTyping).catch(() => undefined);
  }

  /**
   * #1132: the registry owns the pending persist handle, so cancellation has to
   * go through it. Reading the handle from the overlay missed the timer whenever
   * an edit had already replaced the overlay.
   */
  function clearComposerDraftPersistTimer(scope: ComposerDraftScope) {
    const handle = composerDraftLifecycleRegistryRef.current!.clearDebounce(scope);
    if (handle !== null) {
      window.clearTimeout(handle);
    }
  }

  function clearAllComposerDraftPersistTimers() {
    for (const handle of composerDraftLifecycleRegistryRef.current!.clearAllDebounces()) {
      window.clearTimeout(handle);
    }
  }

  function cancelComposerDraftPersist(scope: ComposerDraftScope) {
    clearComposerDraftPersistTimer(scope);
  }

  /**
   * The document the mounted editor is showing for `target`, captured synchronously.
   *
   * #1194: staging needs the text the user is looking at, and the composer draft is
   * persisted on a 350 ms debounce, so the hydrated snapshot can lag it. The
   * existing scoped overlay is that text — an accepted send clears it, so a sent
   * message can never become a later attachment's caption. When no overlay exists
   * yet the hydrated document is the honest fallback.
   */
  function capturedComposerDocument(target: ComposerTarget): ComposerDocument | undefined {
    const account = currentComposerAccount;
    if (!account) return undefined;
    const scope = composerDraftScope(account, target);
    const overlay =
      target.kind === "main" ? mainComposerOverlayRef.current : threadComposerOverlayRef.current;
    if (overlay && composerDraftScopesEqual(scope, overlay.scope)) {
      return overlay.document;
    }
    const timeline = snapshot?.state.ui.timeline;
    if (target.kind === "main") {
      return timeline?.room_id === target.room_id ? timeline.composer.document : undefined;
    }
    const thread = snapshot?.state.ui.thread;
    return thread?.kind === "open" &&
      thread.room_id === target.room_id &&
      thread.root_event_id === target.root_event_id
      ? thread.composer.document
      : undefined;
  }

  function queueComposerDraftPersist(
    scope: ComposerDraftScope,
    document: ComposerDocument,
    revision: ComposerDraftRevision
  ) {
    if (scope.target.kind !== "main") return;
    cancelComposerDraftPersist(scope);
    const handle = window.setTimeout(() => {
      clearComposerDraftPersistTimer(scope);
      const admitted = beginComposerOperation(scope);
      if (!admitted) return;
      const account = composerDraftApiAccount(scope);
      void api
        .setComposerDraft(
          account,
          admitted.lease.leaseId,
          admitted.lease.rendererGeneration,
          scope.target.room_id,
          document,
          revision
        )
        .then(async (receipt) => {
          await applyCommandReceipt(receipt);
          const canApply = composerOperationCanApply(admitted, revision);
          const currentOverlay = mainComposerOverlayRef.current;
          if (
            !canApply ||
            submissionAccountOwnerRef.current !== composerDraftAccountOwnerKey(account) ||
            !currentOverlay ||
            !composerDraftScopesEqual(currentOverlay.scope, scope) ||
            currentOverlay.document !== document ||
            currentOverlay.revision !== revision
          ) return;
        })
        .catch(() => settleComposerOperation(admitted));
    }, 350);
    composerDraftLifecycleRegistryRef.current!.setDebounce(scope, handle);
  }

  function settleAssistantDraftOverlay(
    kind: "main" | "thread",
    overlay: ComposerDraftOverlay | null,
    decision: AssistantDraftOverlayDecision
  ) {
    if (!overlay || (decision !== "adopt" && decision !== "user_wins")) return;
    const registry = composerDraftLifecycleRegistryRef.current!;
    const scope = overlay.scope;
    if (decision === "adopt") {
      clearComposerDraftPersistTimer(scope);
      if (kind === "main") mainComposerOverlayRef.current = null;
      else threadComposerOverlayRef.current = null;
      registry.setActiveOverlay(scope, null, null);
      return;
    }
    const revision = registry.snapshot(scope)?.leaseId ? registry.nextDraft(scope) : null;
    overlay.revision = revision;
    registry.setActiveOverlay(scope, overlay.document, revision);
    if (revision) {
      if (kind === "main") queueComposerDraftPersist(scope, overlay.document, revision);
      else queueThreadComposerDraftPersist(scope, overlay.document, revision);
    }
    void dismissAssistantDraftMarker(scope.target);
  }

  async function dismissAssistantDraftMarker(target: ComposerTarget): Promise<void> {
    const account = readyComposerDraftAccountOwner(snapshot);
    if (!account) return;
    try {
      await settleCommand(api.dismissAssistantDraftMarker(account, target));
    } catch {
      // Command failures are surfaced through the Rust-owned error/event path.
    }
  }

  function clearLocalComposerDraft(scope: ComposerDraftScope) {
    const overlay = mainComposerOverlayRef.current;
    if (!overlay || !composerDraftScopesEqual(overlay.scope, scope)) return;
    mainComposerOverlayRef.current = null;
    composerDraftLifecycleRegistryRef.current!.setActiveOverlay(scope, null, null);
    renderAfterComposerOverlayReset();
  }

  async function stageUploadFiles(files: File[]): Promise<void> {
    const roomId = snapshot?.state.ui.timeline.room_id;
    if (!roomId || files.length === 0) {
      return;
    }
    const target: ComposerTarget = { kind: "main", room_id: roomId };
    // Captured before reading the files, so a slow read cannot capture a newer
    // composer state than the one the user attached from.
    const capturedDraft = capturedComposerDocument(target);
    await stageAttachmentFiles(
      target,
      files,
      stagedUploads.length,
      createStagedUploadId,
      async (capturedTarget, items) => {
        // #1194: the renderer holds the text the user is looking at; the snapshot
        // can lag it by the composer's persist debounce. Rust owns the decision to
        // use it as a single attachment's caption.
        await settleCommand(
          api.stageUploadBytes(capturedTarget, items, capturedDraft)
        );
      }
    );
  }

  // Renderer-owned mounted-editor ordering: Tauri waits for the exact Rust projection, while this
  // bounded target/item lane preserves input order and suppresses results after item invalidation.
  // Rust remains the staged-item, caption DTO, residency, preparation and send-content owner.
  async function updateStagedUploadCaption(
    stagedId: string,
    document: ComposerDocument
  ): Promise<void> {
    const roomId = snapshot?.state.ui.timeline.room_id;
    if (!roomId) return;
    await applyLatestTextMutationReceipt(`caption:main:${roomId}:${stagedId}`, () =>
      api.updateStagedUploadCaption(
        { kind: "main", room_id: roomId },
        stagedId,
        document
      )
    );
  }

  async function selectStagedUploadOutput(
    stagedId: string,
    selection: StagedUploadOutputSelection
  ): Promise<void> {
    const roomId = snapshot?.state.ui.timeline.room_id;
    if (!roomId) return;
    await settleCommand(
      api.selectStagedUploadOutput(
        { kind: "main", room_id: roomId },
        stagedId,
        selection
      )
    );
  }

  async function loadStagedUploadPreview(
    stagedId: string,
    variantId: string
  ): Promise<number[]> {
    const roomId = snapshot?.state.ui.timeline.room_id;
    if (!roomId) return [];
    return api.preparedUploadPreview(
      { kind: "main", room_id: roomId },
      stagedId,
      variantId
    );
  }

  async function retryStagedUploadPreparation(stagedId: string) {
    const roomId = snapshot?.state.ui.timeline.room_id;
    if (!roomId) return;
    await settleCommand(
      api.retryStagedUploadPreparation({ kind: "main", room_id: roomId }, stagedId)
    );
  }

  async function useOriginalStagedUpload(stagedId: string) {
    const roomId = snapshot?.state.ui.timeline.room_id;
    if (!roomId) return;
    await settleCommand(api.useOriginalStagedUpload({ kind: "main", room_id: roomId }, stagedId));
  }

  async function clearUploadStaging(): Promise<void> {
    const roomId = snapshot?.state.ui.timeline.room_id;
    if (!roomId) {
      return;
    }
    for (const item of snapshot?.state.ui.timeline.staged_uploads ?? []) {
      latestTextMutationQueueRef.current.invalidate(`caption:main:${roomId}:${item.staged_id}`);
    }
    await settleCommand(api.clearUploadStaging({ kind: "main", room_id: roomId }));
  }

  async function redactMessage(roomId: string, eventId: string) {
    await settleCommand(api.redactMessage(roomId, eventId));
  }

  async function unpinPinnedEvent(roomId: string, eventId: string) {
    await settleCommand(api.unpinEvent(roomId, eventId));
  }

  async function updateRoomSetting(roomId: string, change: RoomSettingChange) {
    await settleCommand(api.updateRoomSetting(roomId, change));
  }

  async function moderateRoomMember(
    roomId: string,
    targetUserId: string,
    action: RoomModerationAction,
    reason: string | null = null
  ) {
    await settleCommand(api.moderateRoomMember(roomId, targetUserId, action, reason));
  }

  async function updateRoomMemberRole(
    roomId: string,
    targetUserId: string,
    powerLevel: number
  ) {
    const settings = snapshotRef.current?.state.domain.room_management.settings;
    const member = settings?.room_id === roomId
      ? settings.members.find((candidate) => candidate.user_id === targetUserId)
      : null;
    const option = member?.role_options.find(
      (candidate) => candidate.power_level === powerLevel
    );
    if (!member || !option) return;
    if (option.requires_confirmation) {
      const role =
        option.role === "administrator"
          ? t("room.roleAdministrator")
          : option.role === "moderator"
            ? t("room.roleModerator")
            : t("room.roleUser");
      const confirmed = await windowDialogPort.confirm(
        t("spaceMembers.roleConfirmCopy", { name: member.display_label, role }),
        { title: t("spaceMembers.roleConfirmTitle"), kind: "warning" }
      );
      if (!confirmed) return;
    }
    await settleCommand(api.updateRoomMemberRole(roomId, targetUserId, powerLevel));
  }

  async function openThread(
    roomId: string,
    rootEventId: string,
    intent: ThreadOpenIntent
  ): Promise<boolean> {
    const thread = snapshot?.state.ui.thread;
    if (
      thread?.kind === "open" &&
      (thread.room_id !== roomId || thread.root_event_id !== rootEventId)
    ) {
      if (!(await drainActiveComposerScopesForNavigation(false, true))) {
        return false;
      }
    }
    try {
      await closeFocusedContextIfHiddenBy("thread");
      await settleCommand(api.openThread(roomId, rootEventId, intent));
    } catch {
      return false;
    }
    const current = getAppStoreSnapshot();
    // #1473: a Failed pane for this root is still a visible thread pane
    // (message + Retry), so it counts as opened.
    const threadKind = current?.state.ui.thread.kind;
    const opened =
      (threadKind === "opening" || threadKind === "open" || threadKind === "failed") &&
      current?.state.ui.thread.room_id === roomId &&
      current?.state.ui.thread.root_event_id === rootEventId;
    if (!opened) {
      appendDiagnosticLog({
        timestampMs: Date.now(),
        source: "thread.open",
        message: `stage=not_opened thread_kind=${current?.state.ui.thread.kind ?? "none"} timeline_room_matches=${current?.state.ui.timeline.room_id === roomId}`
      });
      return false;
    }
    setRightPanelMode("thread");
    return true;
  }

  // Rust admits OpenThread only for the active timeline room (#1056). Every
  // entry point that may name a thread in another room (Activity rows, the
  // scoped Threads list, pinned events, notifications) navigates through here.
  async function openThreadInRoom(
    roomId: string,
    rootEventId: string,
    intent: ThreadOpenIntent
  ): Promise<boolean> {
    if (
      getAppStoreSnapshot()?.state.ui.navigation.active_room_id !== roomId &&
      !(await selectRoom(roomId))
    ) {
      return false;
    }
    if (!(await openThread(roomId, rootEventId, intent))) {
      return false;
    }
    setPrimaryView("timeline");
    return true;
  }

  async function closeThread() {
    if (!(await drainActiveComposerScopesForNavigation(false, true))) return;
    await settleCommand(api.closeThread());
    setRightPanelMode("closed");
  }

  async function openThreadsListPanel(scope: ThreadsListScope) {
    // A newer Threads intent must also retire a People open still awaiting
    // focused-context closure or room-settings settlement.
    roomSettingsRequestRef.current += 1;
    await closeFocusedContextIfHiddenBy("threads");
    await settleCommand(api.openThreadsList(scope));
    setRightPanelMode("threads");
  }

  async function openPinnedMessagesPanel(roomId: string) {
    if (!roomId) return;
    await closeFocusedContextIfHiddenBy("pinned");
    setRightPanelMode("pinned");
  }

  async function toggleSavedMessagesPanel() {
    if (rightPanelModeRef.current === "savedMessages") {
      setRightPanelMode("closed");
      return;
    }
    await closeFocusedContextIfHiddenBy("savedMessages");
    setRightPanelMode("savedMessages");
    await settleCommand(api.listSavedMessages());
  }

  async function refreshSavedMessages() {
    await settleCommand(api.listSavedMessages());
  }

  async function unsaveSavedMessage(roomId: string, eventId: string) {
    await settleCommand(api.unsaveMessage(roomId, eventId));
  }

  async function openSavedMessageEvent(roomId: string, eventId: string) {
    await settleCommand(api.openActivityEvent(roomId, eventId));
  }

  async function openReplyQuoteEvent(roomId: string, eventId: string) {
    await settleCommand(api.openReplyQuoteEvent(roomId, eventId));
  }

  async function openPinnedEvent(
    roomId: string,
    eventId: string,
    threadRootEventId: string | null
  ) {
    if (threadRootEventId) {
      await openThreadInRoom(roomId, threadRootEventId, {
        pinnedReply: { event_id: eventId }
      });
      return;
    }

    await settleCommand(api.openPinnedEvent(roomId, eventId));
  }

  // A desktop notification click reuses the pinned-event flow for thread
  // replies and the notification navigation source for main-timeline events,
  // so an unavailable target is explained instead of silently landing at the
  // live edge. Rust decided the target and fenced the session before emitting
  // the activation. Every command carries the activation origin and the
  // Rust-minted activation ordinal, so the navigation ledger and diagnostics
  // attribute the selection to this click without naming a room or account.
  async function openNotificationTarget(target: DesktopNotificationActivation) {
    const activation = desktopNotificationActivationPlan(target);
    if (accountTabId === null || activation.accountTabId !== accountTabId) return;
    const targetApi = api;
    const activationId = target.activation_id;
    setPrimaryView("timeline");
    const plan = activation.target;
    if (plan.kind === "thread") {
      const activeRoomId = activation.accountTabId === accountTabId
        ? getAppStoreSnapshot()?.state.ui.navigation.active_room_id
        : null;
      if (activeRoomId !== plan.roomId) {
        await settleCommand(targetApi.selectRoom(plan.roomId, "notification", activationId));
      }
      await settleCommand(targetApi.openThread(plan.roomId, plan.rootEventId, {
        pinnedReply: { event_id: plan.eventId }
      }));
      setRightPanelMode("thread");
      return;
    }

    if (plan.kind === "event") {
      await settleCommand(
        targetApi.openNotificationEvent(plan.roomId, plan.eventId, activationId)
      );
      return;
    }

    await settleCommand(targetApi.selectRoom(plan.roomId, "notification", activationId));
  }

  useEffect(() => {
    if (
      !pendingNotificationActivation ||
      accountTabId === null ||
      desktopNotificationActivationPlan(pendingNotificationActivation).accountTabId !== accountTabId ||
      !snapshot ||
      snapshot.account_tab_id !== accountTabId ||
      snapshot.state.domain.session.kind !== "ready" ||
      openedNotificationActivationRef.current === pendingNotificationActivation
    ) {
      return;
    }
    openedNotificationActivationRef.current = pendingNotificationActivation;
    onNotificationActivationConsumed(pendingNotificationActivation);
    void openNotificationTarget(pendingNotificationActivation).catch(() => undefined);
  }, [
    accountTabId,
    onNotificationActivationConsumed,
    openNotificationTarget,
    pendingNotificationActivation,
    snapshot?.account_tab_id,
    snapshot?.state.domain.session.kind
  ]);

  async function closeThreadsListPanel() {
    await settleCommand(api.closeThreadsList());
    setRightPanelMode("closed");
  }

  async function openScheduledSendsPanel(scope: ScheduledSendsScope) {
    const intent = ++rightPanelIntentEpochRef.current;
    roomSettingsRequestRef.current += 1;
    scheduledSendsOpenInFlightRef.current = true;
    const operation = (async () => {
      try {
        await closeFocusedContextIfHiddenBy("scheduledMessages");
        if (rightPanelIntentEpochRef.current !== intent) {
          // A newer intent arrived while the focused context was closing; do not
          // submit an open the user no longer wants.
          return;
        }
        await settleCommand(api.openScheduledSendsList(scope));
        if (rightPanelIntentEpochRef.current !== intent) {
          // The receipt landed after a newer panel intent (Info, Threads, a
          // navigation transition, or the account-switch drain). Retire the
          // projection this open created; never resurrect the panel.
          await settleCommand(api.closeScheduledSendsList()).catch(() => undefined);
          return;
        }
        setRightPanelMode("scheduledMessages");
      } finally {
        scheduledSendsOpenInFlightRef.current = false;
      }
    })();
    scheduledSendsOpenPromiseRef.current = operation;
    try {
      await operation;
    } finally {
      if (scheduledSendsOpenPromiseRef.current === operation) {
        scheduledSendsOpenPromiseRef.current = null;
      }
    }
  }

  function closeScheduledSendsPanel() {
    // The mode transition dispatches the Rust close while this account still
    // owns the bound API; `effectiveRightPanelModeForSnapshot` then gates the
    // items on the projected state.
    setRightPanelMode("closed");
  }

  async function paginateThreadsList(scope: ThreadsListScope) {
    await settleCommand(api.paginateThreadsList(scope));
  }

  async function openFilesView(scope: FilesViewScope) {
    await closeFocusedContextIfHiddenBy("files");
    const filter: AttachmentFilter = { kinds: ["image", "video", "audio", "file"], filename_query: null };
    const sort: AttachmentSort = "newestFirst";
    await settleCommand(api.openFilesView(scope, filter, sort));
    setRightPanelMode("files");
  }

  async function closeFilesViewPanel() {
    await settleCommand(api.closeFilesView());
    setRightPanelMode("closed");
  }

  async function refreshFilesView(scope: AttachmentScope, filter: AttachmentFilter, sort: AttachmentSort) {
    const scopeParam: FilesViewScope =
      scope.kind === "space"
        ? { kind: "space", space_id: scope.space_id }
        : scope;
    await settleCommand(api.openFilesView(scopeParam, filter, sort));
  }

  function updateThreadComposerDraft(
    roomId: string,
    rootEventId: string,
    document: ComposerDocument
  ) {
    const account = readyComposerDraftAccountOwner(snapshot);
    if (!account) return;
    const target: ComposerTarget = { kind: "thread", room_id: roomId, root_event_id: rootEventId };
    const scope = composerDraftScope(account, target);
    const lease = composerDraftLifecycleRegistryRef.current!.snapshot(scope);
    const revision = lease?.leaseId
      ? composerDraftLifecycleRegistryRef.current!.nextDraft(scope)
      : null;
    threadComposerOverlayRef.current = {
      scope,
      document,
      revision
    };
    composerDraftLifecycleRegistryRef.current!.setActiveOverlay(scope, document, revision);
    if (revision) queueThreadComposerDraftPersist(scope, document, revision);
  }

  async function stageThreadUploadFiles(
    roomId: string,
    rootEventId: string,
    files: File[]
  ): Promise<void> {
    const thread = snapshot?.state.ui.thread;
    if (
      files.length === 0 ||
      thread?.kind !== "open" ||
      thread.room_id !== roomId ||
      thread.root_event_id !== rootEventId
    ) {
      return;
    }
    const target: ComposerTarget = { kind: "thread", room_id: roomId, root_event_id: rootEventId };
    const capturedDraft = capturedComposerDocument(target);
    await stageAttachmentFiles(
      target,
      files,
      thread.staged_uploads?.length ?? 0,
      createStagedUploadId,
      async (capturedTarget, items) => {
        await settleCommand(
          api.stageUploadBytes(capturedTarget, items, capturedDraft)
        );
      }
    );
  }

  /** Sends the open thread's staged attachments only; the draft is untouched. */
  async function sendThreadStagedAttachments(roomId: string, rootEventId: string) {
    if (stagedUploadSendInFlightRef.current) {
      return;
    }
    stagedUploadSendInFlightRef.current = true;
    try {
      await sendThreadStagedAttachmentsInner(roomId, rootEventId);
    } finally {
      stagedUploadSendInFlightRef.current = false;
    }
  }

  async function sendThreadStagedAttachmentsInner(roomId: string, rootEventId: string) {
    const thread = snapshot?.state.ui.thread;
    const account = readyComposerDraftAccountOwner(snapshot);
    const accountOwner = account ? composerDraftAccountOwnerKey(account) : null;
    const target: ComposerTarget = { kind: "thread", room_id: roomId, root_event_id: rootEventId };
    const uploads =
      thread?.kind === "open" &&
      thread.room_id === roomId &&
      thread.root_event_id === rootEventId
        ? thread.staged_uploads ?? []
        : [];
    if (!account || !accountOwner || uploads.length === 0) {
      return;
    }
    if (!uploadStagingItemsAreSendable(uploads)) return;
    // A busy or retired renderer must not enqueue; the renderer lease fences it.
    const scope = composerDraftScope(account, target);
    const admitted = beginComposerOperation(scope);
    if (!admitted) return;
    // #1204: as above, for the thread composer.
    const capturedDraft = capturedComposerDocument(target);
    const localRevisionAtSubmission = threadComposerOverlayRef.current?.revision ?? null;
    const draftRevision = currentComposerDraftRevision(scope, admitted.lease);
    if (!reserveComposerAcceptedRevision(admitted, draftRevision)) {
      return;
    }
    for (const item of uploads) {
      latestTextMutationQueueRef.current.invalidate(
        `caption:thread:${roomId}:${rootEventId}:${item.staged_id}`
      );
    }
    // #1208: as above, for the thread composer.
    let accepted = false;
    try {
      const response = await api.sendPreparedUploads(
        account,
        admitted.lease.leaseId,
        admitted.lease.rendererGeneration,
        target,
        draftRevision,
        capturedDraft
      );
      accepted = true;
      await applyCommandReceipt(response);
      const threadOverlay = threadComposerOverlayRef.current;
      if (
        response.consumedDraft &&
        threadOverlay &&
        threadOverlay.revision === localRevisionAtSubmission
      ) {
        cancelThreadComposerDraftPersist(scope);
        clearLocalThreadComposerDraft(scope);
      }
    } catch {
      // Command failures are surfaced through the Rust-owned error/event path.
    } finally {
      settleComposerOperation(admitted, !accepted);
    }
  }

  async function sendThreadReply(
    roomId: string,
    rootEventId: string,
    document: ComposerDocument
  ) {
    const body = plainBodyFromDocument(document);
    const account = readyComposerDraftAccountOwner(snapshot);
    const accountOwner = account ? composerDraftAccountOwnerKey(account) : null;
    const target: ComposerTarget = { kind: "thread", room_id: roomId, root_event_id: rootEventId };
    appendComposerSubmitDiagnostic(
      "thread",
      "received",
      `room_present=${Boolean(roomId)} root_present=${Boolean(rootEventId)} account_ready=${Boolean(account && accountOwner)} body_present=${Boolean(body.trim())}`
    );
    // Text only: thread attachments are sent from the staging panel.
    if (!account || !accountOwner || !body.trim()) {
      const reason = !account || !accountOwner ? "account_not_ready" : "empty_body";
      appendComposerSubmitDiagnostic("thread", "blocked", `reason=${reason}`);
      return;
    }
    const submissionController = submissionRegistryRef.current!.forTarget(
      threadSubmissionTarget(roomId, rootEventId)
    );
    const submissionId = submissionController.begin();
    if (submissionId === null) {
      appendComposerSubmitDiagnostic("thread", "blocked", "reason=submission_in_progress");
      return;
    }
    if (submissionController.payload(submissionId) === undefined) {
      const scope = composerDraftScope(account, target);
      const draftRevision =
        composerDraftLifecycleRegistryRef.current!.snapshot(scope)?.revision ??
        COMPOSER_DRAFT_REVISION_ZERO;
      const localRevisionAtSubmission = threadComposerOverlayRef.current?.revision ?? null;
      // #1643: reply semantics are Rust-owned; capture the open thread
      // composer's reply target at submission time.
      const threadState = snapshot?.state.ui.thread;
      const threadMode =
        threadState?.kind === "open" &&
        threadState.room_id === roomId &&
        threadState.root_event_id === rootEventId
          ? threadState.composer.mode
          : "Plain";
      submissionController.capture(submissionId, {
        roomId,
        rootEventId,
        inReplyToEventId: threadMode === "Plain" ? null : threadMode.Reply.in_reply_to_event_id,
        body,
        document,
        draftRevision,
        localRevisionAtSubmission,
        account,
        accountOwner,
        scope
      });
    }
    const captured = submissionController.payload<{
      roomId: string;
      rootEventId: string;
      inReplyToEventId: string | null;
      body: string;
      document: ComposerDocument;
      draftRevision: ComposerDraftRevision;
      localRevisionAtSubmission: ComposerDraftRevision | null;
      account: { homeserver: string; userId: string; deviceId: string };
      accountOwner: string;
      scope: ComposerDraftScope;
    }>(submissionId)!;
    const admitted = beginComposerOperation(captured.scope);
    if (!admitted) {
      appendComposerSubmitDiagnostic("thread", "blocked", "reason=draft_operation_not_admitted");
      submissionController.reject(submissionId);
      return;
    }
    if (!reserveComposerAcceptedRevision(admitted, captured.draftRevision)) {
      appendComposerSubmitDiagnostic("thread", "blocked", "reason=draft_revision_not_reserved");
      submissionController.reject(submissionId);
      return;
    }
    let accepted = false;
    try {
      appendComposerSubmitDiagnostic(
        "thread",
        "dispatch",
        `mode=${captured.inReplyToEventId === null ? "thread_reply" : "thread_reply_to_event"}`
      );
      const response = await api.sendThreadReply(
        captured.account,
        admitted.lease.leaseId,
        admitted.lease.rendererGeneration,
        submissionId,
        captured.roomId,
        captured.rootEventId,
        captured.document,
        captured.draftRevision,
        captured.inReplyToEventId
      );
      accepted =
        response.submissionId === submissionId && response.outcome === "accepted";
      await applyCommandReceipt(response.settlement);
      if (!accepted) {
        if (submissionAccountOwnerRef.current !== captured.accountOwner) {
          return;
        }
        appendComposerSubmitDiagnostic("thread", "settled", "outcome=rejected_by_backend");
        submissionController.reject(submissionId);
        return;
      }
      const canApply = composerOperationCanApply(admitted, captured.draftRevision);
      if (!canApply || submissionAccountOwnerRef.current !== captured.accountOwner) {
        appendComposerSubmitDiagnostic("thread", "settled", "outcome=stale_context_ignored");
        return;
      }
      submissionController.accept(submissionId);
      appendComposerSubmitDiagnostic("thread", "settled", "outcome=accepted");
      const hasNewerDraft =
        threadComposerOverlayRef.current?.revision !== captured.localRevisionAtSubmission;
      if (!hasNewerDraft) {
        cancelThreadComposerDraftPersist(captured.scope);
        clearLocalThreadComposerDraft(captured.scope);
      }
    } catch (error) {
      if (submissionAccountOwnerRef.current !== captured.accountOwner) {
        return;
      }
      if (accepted) {
        // Core accepted; only the receipt projection failed. Do not offer an
        // unknown-retry that would reserve a revision Core already advanced.
        submissionController.accept(submissionId);
        appendComposerSubmitDiagnostic("thread", "settled", "outcome=accepted_receipt_unreconciled");
        return;
      }
      const disposition = classifySubmissionFailure(error);
      appendComposerSubmitDiagnostic(
        "thread",
        "settled",
        `outcome=failed failure_class=${disposition.kind}`
      );
      if (disposition.kind === "unknown") {
        submissionController.markUnknown(submissionId, disposition.reason);
      } else {
        submissionController.reject(submissionId);
      }
      return;
    } finally {
      // #1208: release the reserved revision only when Core did not accept the
      // submission, so an unchanged retry passes Core's revision fence.
      settleComposerOperation(admitted, !accepted);
    }
  }


  async function clearThreadUploadStaging(roomId: string, rootEventId: string) {
    const thread = snapshot?.state.ui.thread;
    if (
      thread?.kind === "open" &&
      thread.room_id === roomId &&
      thread.root_event_id === rootEventId
    ) {
      for (const item of thread.staged_uploads ?? []) {
        latestTextMutationQueueRef.current.invalidate(
          `caption:thread:${roomId}:${rootEventId}:${item.staged_id}`
        );
      }
    }
    await settleCommand(
      api.clearUploadStaging({
        kind: "thread",
        room_id: roomId,
        root_event_id: rootEventId
      })
    );
  }

  // Same renderer-only ordering contract as the main caption lane, with the thread root included
  // in the key so independent mounted editors never serialize one another.
  async function updateThreadStagedUploadCaption(
    roomId: string,
    rootEventId: string,
    stagedId: string,
    document: ComposerDocument
  ) {
    await applyLatestTextMutationReceipt(`caption:thread:${roomId}:${rootEventId}:${stagedId}`, () =>
      api.updateStagedUploadCaption(
        { kind: "thread", room_id: roomId, root_event_id: rootEventId },
        stagedId,
        document
      )
    );
  }

  async function selectThreadStagedUploadOutput(
    roomId: string,
    rootEventId: string,
    stagedId: string,
    selection: StagedUploadOutputSelection
  ) {
    await settleCommand(
      api.selectStagedUploadOutput(
        { kind: "thread", room_id: roomId, root_event_id: rootEventId },
        stagedId,
        selection
      )
    );
  }

  async function loadThreadStagedUploadPreview(
    roomId: string,
    rootEventId: string,
    stagedId: string,
    variantId: string
  ): Promise<number[]> {
    return api.preparedUploadPreview(
      { kind: "thread", room_id: roomId, root_event_id: rootEventId },
      stagedId,
      variantId
    );
  }

  async function retryThreadStagedUploadPreparation(
    roomId: string,
    rootEventId: string,
    stagedId: string
  ) {
    await settleCommand(
      api.retryStagedUploadPreparation(
        { kind: "thread", room_id: roomId, root_event_id: rootEventId },
        stagedId
      )
    );
  }

  async function useOriginalThreadStagedUpload(
    roomId: string,
    rootEventId: string,
    stagedId: string
  ) {
    await settleCommand(
      api.useOriginalStagedUpload(
        { kind: "thread", room_id: roomId, root_event_id: rootEventId },
        stagedId
      )
    );
  }

  async function scheduleThreadSend(
    roomId: string,
    rootEventId: string,
    sendAtMs: number,
    document: ComposerDocument
  ) {
    const body = plainBodyFromDocument(document);
    const thread = snapshot?.state.ui.thread;
    const account = readyComposerDraftAccountOwner(snapshot);
    const accountOwner = account ? composerDraftAccountOwnerKey(account) : null;
    if (
      !account ||
      !accountOwner ||
      !body.trim() ||
      thread?.kind !== "open" ||
      thread.room_id !== roomId ||
      thread.root_event_id !== rootEventId ||
      (thread.staged_uploads?.length ?? 0) > 0
    ) {
      return;
    }
    const target: ComposerTarget = {
      kind: "thread",
      room_id: roomId,
      root_event_id: rootEventId
    };
    const scope = composerDraftScope(account, target);
    const admitted = beginComposerOperation(scope);
    if (!admitted) return;
    const draftRevision = currentComposerDraftRevision(scope, admitted.lease);
    if (!reserveComposerAcceptedRevision(admitted, draftRevision)) return;
    const localRevisionAtSubmission = threadComposerOverlayRef.current?.revision ?? null;
    let accepted = false;
    try {
      const response = await api.scheduleSend(
        account,
        admitted.lease.leaseId,
        admitted.lease.rendererGeneration,
        target,
        document,
        sendAtMs,
        draftRevision
      );
      accepted = compareComposerDraftRevisions(response.acceptedRevision, draftRevision) > 0;
      await applyCommandReceipt(response.settlement);
      if (!accepted) return;
      const canApply = composerOperationCanApply(admitted, draftRevision);
      if (!canApply || submissionAccountOwnerRef.current !== accountOwner) return;
      const hasNewerDraft =
        threadComposerOverlayRef.current?.revision !== localRevisionAtSubmission;
      if (!hasNewerDraft) {
        cancelThreadComposerDraftPersist(scope);
        clearLocalThreadComposerDraft(scope);
      }
    } catch {
      // Command failures are surfaced through the Rust-owned error/event path.
    } finally {
      // #1208: release the reserved revision only when Core did not accept the
      // schedule, so an unchanged retry passes Core's revision fence.
      settleComposerOperation(admitted, !accepted);
    }
  }

  function queueThreadComposerDraftPersist(
    scope: ComposerDraftScope,
    document: ComposerDocument,
    revision: ComposerDraftRevision
  ) {
    if (scope.target.kind !== "thread") return;
    const target = scope.target;
    cancelThreadComposerDraftPersist(scope);
    const handle = window.setTimeout(() => {
      clearComposerDraftPersistTimer(scope);
      const admitted = beginComposerOperation(scope);
      if (!admitted) return;
      const account = composerDraftApiAccount(scope);
      void api
        .setThreadComposerDraft(
          account,
          admitted.lease.leaseId,
          admitted.lease.rendererGeneration,
          target.room_id,
          target.root_event_id,
          document,
          revision
        )
        .then(async (receipt) => {
          await applyCommandReceipt(receipt);
          const canApply = composerOperationCanApply(admitted, revision);
          const currentOverlay = threadComposerOverlayRef.current;
          if (
            !canApply ||
            submissionAccountOwnerRef.current !== composerDraftAccountOwnerKey(account) ||
            !currentOverlay ||
            !composerDraftScopesEqual(currentOverlay.scope, scope) ||
            currentOverlay.revision !== revision ||
            currentOverlay.document !== document
          ) return;
        })
        .catch(() => settleComposerOperation(admitted));
    }, 350);
    composerDraftLifecycleRegistryRef.current!.setDebounce(scope, handle);
  }

  function cancelThreadComposerDraftPersist(scope: ComposerDraftScope) {
    clearComposerDraftPersistTimer(scope);
  }

  function clearLocalThreadComposerDraft(scope: ComposerDraftScope) {
    const overlay = threadComposerOverlayRef.current;
    if (!overlay || !composerDraftScopesEqual(overlay.scope, scope)) return;
    threadComposerOverlayRef.current = null;
    composerDraftLifecycleRegistryRef.current!.setActiveOverlay(scope, null, null);
    renderAfterComposerOverlayReset();
  }

  function focusedContextVisibleForMode(mode: RightPanelMode): boolean {
    const effectiveMode = snapshot
      ? effectiveRightPanelModeForSnapshot(mode, snapshot)
      : mode;
    return effectiveMode === "search" || effectiveMode === "focusedContext";
  }

  function hasActiveFocusedContext(): boolean {
    const focusedContext = snapshot?.state.ui.focused_context;
    return focusedContext?.kind === "opening" || focusedContext?.kind === "open";
  }

  async function closeFocusedContextIfHiddenBy(nextMode: RightPanelMode): Promise<void> {
    if (
      hasActiveFocusedContext() &&
      focusedContextVisibleForMode(rightPanelMode) &&
      !focusedContextVisibleForMode(nextMode)
    ) {
      await settleCommand(api.closeFocusedContext());
    }
  }

  async function setRightPanelModeClosingFocusedContext(
    nextMode: RightPanelMode,
    isCurrent: () => boolean = () => true
  ) {
    if (!isCurrent()) {
      return;
    }
    if (nextMode !== "spaceInfo") {
      spaceSettingsRequestRef.current += 1;
    }
    await closeFocusedContextIfHiddenBy(nextMode);
    if (!isCurrent()) {
      return;
    }
    if (nextMode !== "profile") {
      setSelectedProfileUserId(null);
    }
    if (nextMode !== "people" && nextMode !== "profile") {
      setPeoplePanelScope(null);
    }
    setRightPanelMode(nextMode);
  }

  // #2097: a file card opens its rendered Markdown document in the right panel.
  // The identity is stable so the context does not re-render every card.
  const showMarkdownDocumentRef = useRef<(document: MarkdownDocument) => void>(() => undefined);
  showMarkdownDocumentRef.current = (document) => {
    setMarkdownDocument(document);
    runInBackground(setRightPanelModeClosingFocusedContext("document"));
  };
  const openMarkdownDocument = useCallback(
    (document: MarkdownDocument) => showMarkdownDocumentRef.current(document),
    []
  );
  const showMarkdownDocumentDiffRef = useRef<(request: MarkdownDocumentDiffRequest) => void>(
    () => undefined
  );
  showMarkdownDocumentDiffRef.current = (request) => {
    setMarkdownDocumentDiff(request);
    runInBackground(setRightPanelModeClosingFocusedContext("documentDiff"));
  };
  const openMarkdownDocumentDiff = useCallback(
    (request: MarkdownDocumentDiffRequest) => showMarkdownDocumentDiffRef.current(request),
    []
  );

  // #2097: fall back to a plain rich reply in the main room composer when a
  // room's version or homeserver cannot open a thread for the file's message.
  async function applyMainComposerQuoteFallback(
    roomId: string,
    eventId: string,
    quoteText: string,
    expectedNavigationEpoch: number,
    expectedRightPanelEpoch: number
  ) {
    const currentSnapshot = getAppStoreSnapshot();
    if (
      roomNavigationIntentEpochRef.current !== expectedNavigationEpoch ||
      rightPanelIntentEpochRef.current !== expectedRightPanelEpoch ||
      currentSnapshot?.state.ui.navigation.active_room_id !== roomId
    ) {
      return;
    }
    const account = readyComposerDraftAccountOwner(currentSnapshot);
    let existing: ComposerDocument | undefined;
    if (account) {
      const scope = composerDraftScope(account, { kind: "main", room_id: roomId });
      const overlay = mainComposerOverlayRef.current;
      if (overlay && composerDraftScopesEqual(scope, overlay.scope)) {
        existing = overlay.document;
      } else if (currentSnapshot?.state.ui.timeline.room_id === roomId) {
        existing = currentSnapshot.state.ui.timeline.composer.document;
      }
    }
    const nextText = mergeDocumentQuoteIntoDraft(
      existing ? plainBodyFromDocument(existing) : "",
      quoteText
    );
    const nextDocument = documentFromText(nextText);
    if (account) {
      const scope = composerDraftScope(account, { kind: "main", room_id: roomId });
      const lease = composerDraftLifecycleRegistryRef.current!.snapshot(scope);
      const revision = lease?.leaseId
        ? composerDraftLifecycleRegistryRef.current!.nextDraft(scope)
        : null;
      mainComposerOverlayRef.current = { scope, document: nextDocument, revision };
      composerDraftLifecycleRegistryRef.current!.setActiveOverlay(scope, nextDocument, revision);
      if (revision) queueComposerDraftPersist(scope, nextDocument, revision);
    }
    setComposerPrefillEpoch((epoch) => epoch + 1);
    setPrimaryView("timeline");
    await setComposerReplyTarget(roomId, eventId);
  }

  // #2097: selecting a rendered block in the document panel opens the thread
  // on the file's message (or its enclosing thread if the file itself lives in
  // one) and prefills a rich reply through Koushi's existing reply-composition
  // path (`m.relates_to` -> `m.thread` + `m.in_reply_to`, with the quoted block
  // as a Markdown blockquote; Koushi follows Matrix v1.13 / Element X and does
  // not emit raw `<mx-reply>` HTML, which `remove_reply_fallback()` strips).
  // If the room's version has no threads (thread open fails), this falls back
  // to a plain rich reply on the file's message in the main room composer.
  async function replyToMarkdownDocumentBlock(
    source: MarkdownDocumentSource,
    _block: MarkdownDocumentBlockDto,
    formattedQuote: string
  ) {
    const rootEventId = source.threadRootEventId ?? source.eventId;
    const intent: ThreadOpenIntent =
      source.threadRootEventId || source.hasThread ? "existingThread" : "newThreadDraft";
    setPendingDocumentQuote(null);
    if (
      getAppStoreSnapshot()?.state.ui.navigation.active_room_id !== source.roomId &&
      !(await selectRoom(source.roomId))
    ) {
      return;
    }
    const navigationEpoch = roomNavigationIntentEpochRef.current;
    const rightPanelEpochBeforeOpen = rightPanelIntentEpochRef.current;
    const opened = await openThreadInRoom(source.roomId, rootEventId, intent);
    const rightPanelEpochAfterOpen = rightPanelIntentEpochRef.current;
    if (
      roomNavigationIntentEpochRef.current !== navigationEpoch ||
      getAppStoreSnapshot()?.state.ui.navigation.active_room_id !== source.roomId ||
      (opened
        ? rightPanelModeRef.current !== "thread"
        : rightPanelEpochAfterOpen !== rightPanelEpochBeforeOpen)
    ) {
      return;
    }
    const currentThread = getAppStoreSnapshot()?.state.ui.thread;
    const currentThreadFailedForTarget =
      currentThread?.kind === "failed" &&
      currentThread.room_id === source.roomId &&
      currentThread.root_event_id === rootEventId;
    if (!opened || currentThreadFailedForTarget) {
      if (currentThreadFailedForTarget) {
        await closeThread();
      }
      await applyMainComposerQuoteFallback(
        source.roomId,
        source.eventId,
        formattedQuote,
        navigationEpoch,
        currentThreadFailedForTarget
          ? rightPanelEpochAfterOpen + 1
          : rightPanelEpochBeforeOpen
      );
      return;
    }
    setPendingDocumentQuote({
      roomId: source.roomId,
      rootEventId,
      replyToEventId: source.eventId,
      quoteText: formattedQuote,
      navigationEpoch,
      rightPanelEpoch: rightPanelEpochAfterOpen
    });
  }

  useEffect(() => {
    if (!pendingDocumentQuote) {
      return;
    }
    if (
      roomNavigationIntentEpochRef.current !== pendingDocumentQuote.navigationEpoch ||
      rightPanelIntentEpochRef.current !== pendingDocumentQuote.rightPanelEpoch ||
      rightPanelMode !== "thread"
    ) {
      setPendingDocumentQuote(null);
      return;
    }
    const thread = snapshot?.state.ui.thread;
    if (!thread) {
      return;
    }
    if (
      thread.kind === "open" &&
      thread.room_id === pendingDocumentQuote.roomId &&
      thread.root_event_id === pendingDocumentQuote.rootEventId
    ) {
      const pending = pendingDocumentQuote;
      setPendingDocumentQuote(null);
      const existing = capturedComposerDocument({
        kind: "thread",
        room_id: pending.roomId,
        root_event_id: pending.rootEventId
      });
      const nextText = mergeDocumentQuoteIntoDraft(
        existing ? plainBodyFromDocument(existing) : "",
        pending.quoteText
      );
      updateThreadComposerDraft(
        pending.roomId,
        pending.rootEventId,
        documentFromText(nextText)
      );
      setComposerPrefillEpoch((epoch) => epoch + 1);
      runInBackground(
        setThreadComposerReplyTarget(
          pending.roomId,
          pending.rootEventId,
          pending.replyToEventId
        )
      );
      return;
    }
    if (
      thread.kind === "failed" &&
      thread.room_id === pendingDocumentQuote.roomId &&
      thread.root_event_id === pendingDocumentQuote.rootEventId
    ) {
      // #2097: async thread-open failure (e.g. room version without threads)
      // falls back to a plain rich reply in the main room composer.
      const pending = pendingDocumentQuote;
      setPendingDocumentQuote(null);
      runInBackground(
        closeThread().then(() =>
          applyMainComposerQuoteFallback(
            pending.roomId,
            pending.replyToEventId,
            pending.quoteText,
            pending.navigationEpoch,
            pending.rightPanelEpoch + 1
          )
        )
      );
      return;
    }
    if (
      thread.kind === "closed" ||
      thread.room_id !== pendingDocumentQuote.roomId ||
      thread.root_event_id !== pendingDocumentQuote.rootEventId
    ) {
      setPendingDocumentQuote(null);
    }
  }, [pendingDocumentQuote, rightPanelMode, snapshot?.state.ui.thread]);

  function spaceMemberRequestStillCurrent(
    requestId: number,
    fence: SpaceMemberFence
  ): boolean {
    return (
      spaceMembersPanelOpenIntentEpochRef.current === requestId &&
      spaceMembersSnapshotMatches(snapshotRef.current, fence)
    );
  }

  async function openSpaceMembers(
    trigger: SpaceMembersOpenTrigger,
    startInInviteMode = false
  ): Promise<void> {
    const fence = spaceMembersFenceForSnapshot(snapshotRef.current);
    if (!fence) {
      return;
    }
    const requestId = ++spaceMembersPanelOpenIntentEpochRef.current;
    spaceSettingsLoadRef.current = null;
    appendSpaceMembersDiagnosticLog(`open trigger=${trigger}`);
    setPeoplePanelScope({ kind: "space", spaceId: fence.spaceId });
    setStartSpaceMembersInInviteMode(startInInviteMode);
    setSelectedProfileUserId(null);
    await setRightPanelModeClosingFocusedContext(
      "people",
      () => spaceMemberRequestStillCurrent(requestId, fence)
    );
    if (!spaceMemberRequestStillCurrent(requestId, fence)) {
      return;
    }

    try {
      const settingsSnapshot = await settleCommandSnapshot(api.loadRoomSettings(fence.spaceId));
      if (
        !spaceMemberRequestStillCurrent(requestId, fence) ||
        !spaceMembersSnapshotMatches(settingsSnapshot, fence)
      ) {
        return;
      }

      const membersSnapshot = await ensureSpaceMembersLoaded(fence);
      if (
        !spaceMemberRequestStillCurrent(requestId, fence) ||
        !membersSnapshot ||
        !spaceMembersSnapshotMatches(membersSnapshot, fence)
      ) {
        return;
      }
    } catch {
      if (spaceMemberRequestStillCurrent(requestId, fence)) {
        appendSpaceMembersDiagnosticLog("load outcome=failed");
      }
    }
  }

  // Stable Space-panel callbacks read refs so their identity never restarts the panel debounce.
  // The shared App epoch is distinct from the panel's mounted candidate-list epoch.
  const resetSpaceInviteSearch = useCallback(async () => {
    const fence = spaceMembersFenceForSnapshot(snapshotRef.current);
    const epoch = ++inviteWorkflowLifetimeEpochRef.current;
    try {
      const nextSnapshot = await settleCommandSnapshot(api.closeInviteWorkflow());
      if (
        fence &&
        inviteWorkflowLifetimeEpochRef.current === epoch &&
        readyAccountOwnerKey(snapshotRef.current) === fence.accountOwnerKey &&
        readyAccountOwnerKey(nextSnapshot) === fence.accountOwnerKey
      ) {
      }
    } catch {
      if (
        fence &&
        inviteWorkflowLifetimeEpochRef.current === epoch &&
        readyAccountOwnerKey(snapshotRef.current) === fence.accountOwnerKey
      ) {
        appendDiagnosticLog({
          timestampMs: Date.now(),
          source: "invite.workflow",
          message: "surface=space operation=close outcome=transport_rejected"
        });
      }
    }
  }, [appendDiagnosticLog, setSnapshot]);

  const searchSpaceInviteTargets = useCallback(async (query: string) => {
    const fence = spaceMembersFenceForSnapshot(snapshotRef.current);
    if (!fence) {
      return [];
    }
    const epoch = ++inviteWorkflowLifetimeEpochRef.current;
    try {
      const nextSnapshot = await settleCommandSnapshot(api.searchInviteTargets(fence.spaceId, query));
      const inviteQuery = nextSnapshot.state.domain.invite_workflow?.query;
      if (
        inviteWorkflowLifetimeEpochRef.current !== epoch ||
        !spaceMembersSnapshotMatches(snapshotRef.current, fence) ||
        !spaceMembersSnapshotMatches(nextSnapshot, fence) ||
        inviteQuery?.room_id !== fence.spaceId ||
        inviteQuery.query !== query
      ) {
        return [];
      }
      const candidates = inviteQuery.candidates;
      if (!inviteQuery.explicit_user_id) {
        return candidates;
      }
      return candidates.some(
        (candidate) => candidate.user_id === inviteQuery.explicit_user_id!.user_id
      )
        ? candidates
        : [...candidates, inviteQuery.explicit_user_id];
    } catch {
      if (
        inviteWorkflowLifetimeEpochRef.current === epoch &&
        spaceMembersSnapshotMatches(snapshotRef.current, fence)
      ) {
        appendDiagnosticLog({
          timestampMs: Date.now(),
          source: "invite.workflow",
          message: "surface=space operation=search outcome=transport_rejected"
        });
      }
      throw new Error("Space invite search failed");
    }
  }, [appendDiagnosticLog, setSnapshot]);

  async function inviteUserToSpace(
    userId: string,
    trigger: SpaceMemberInviteTrigger,
    expectedFence: SpaceMemberFence | null = null
  ): Promise<void> {
    const currentSnapshot = snapshotRef.current;
    const fence = expectedFence ?? spaceMembersFenceForSnapshot(currentSnapshot);
    const settings = fence ? exactRoomSettingsForRoom(currentSnapshot, fence.spaceId) : null;
    const members = currentSnapshot?.state.domain.space_members;
    const childOnlyEntry = members?.child_room_only.find((entry) => entry.user_id === userId);
    const alreadyInSpace =
      members?.space_joined.some((entry) => entry.user_id === userId) ||
      members?.space_invited.some((entry) => entry.user_id === userId);
    const operationPending =
      currentSnapshot?.state.domain.invite_workflow?.operation.kind === "pending" ||
      members?.operation.kind === "loading" ||
      members?.operation.kind === "inviting" ||
      members?.operation.kind === "cancellingInvite";
    // #508: the search flow invites brand-new users to the Space (space
    // membership only); the inline/context flows keep the child-room-only
    // invite-up semantics.
    const inviteUpBlocked =
      trigger === "search"
        ? alreadyInSpace
        : !childOnlyEntry || childOnlyEntry.invite_pending;
    const availabilityReason: SpaceInviteAvailabilityReason =
      !fence || !spaceMembersSnapshotMatches(currentSnapshot, fence)
        ? "settings_unavailable"
        : !settings
          ? "settings_unavailable"
          : !settings.permissions.can_invite
            ? "permission_denied"
            : operationPending
              ? "operation_pending"
              : inviteUpBlocked
                ? trigger === "search"
                  ? "already_in_space"
                  : "invite_pending"
                : "available";
    appendSpaceMembersDiagnosticLog(
      `invite trigger=${trigger} availability_reason=${availabilityReason}`
    );
    if (
      !fence ||
      !spaceMembersSnapshotMatches(currentSnapshot, fence) ||
      !settings?.permissions.can_invite ||
      operationPending ||
      inviteUpBlocked
    ) {
      return;
    }

    if (trigger === "search") {
      // Search candidates use the general Rust-owned invitation workflow. The
      // member-panel command below is deliberately restricted to child-only rows.
      const workflowEpoch = inviteWorkflowLifetimeEpochRef.current;
      const searchStillCurrent = (nextSnapshot: DesktopSnapshot | null) =>
        inviteWorkflowLifetimeEpochRef.current === workflowEpoch &&
        spaceMembersSnapshotMatches(snapshotRef.current, fence) &&
        spaceMembersSnapshotMatches(nextSnapshot, fence);
      let nextSnapshot = currentSnapshot!;
      if (nextSnapshot.state.domain.invite_workflow?.query.room_id !== fence.spaceId) {
        throw new Error("Space invite destination changed");
      }
      for (const target of nextSnapshot.state.domain.invite_workflow?.selected_targets ?? []) {
        if (target.user_id !== userId) {
          nextSnapshot = await settleCommandSnapshot(api.removeInviteTarget(target.user_id));
          if (!searchStillCurrent(nextSnapshot)) return;
        }
      }
      nextSnapshot = await settleCommandSnapshot(api.selectInviteTarget(fence.spaceId, userId));
      if (!searchStillCurrent(nextSnapshot)) return;
      const workflow = nextSnapshot.state.domain.invite_workflow;
      if (!workflow || workflow.query.room_id !== fence.spaceId ||
          workflow.selected_targets.length !== 1 ||
          workflow.selected_targets[0]?.user_id !== userId) {
        throw new Error("Space invite selection rejected");
      }
      nextSnapshot = await settleCommandSnapshot(api.inviteTargets(fence.spaceId, [userId], { kind: "roomOnly" }));
      if (!searchStillCurrent(nextSnapshot)) return;
      const operation = nextSnapshot.state.domain.invite_workflow?.operation;
      if (operation?.kind === "completed" && operation.room_id === fence.spaceId &&
          operation.results.some((result) => result.user_id === userId && result.kind === "invited")) {
        // Sending an invitation does not guarantee a member-sync update for
        // the inviter. Refresh the authoritative list without masking send success.
        try {
          await settleCommandSnapshot(api.loadSpaceMembers(fence.spaceId, fence.generation));
        } catch {
          if (searchStillCurrent(snapshotRef.current)) {
            appendSpaceMembersDiagnosticLog("load trigger=invite_search outcome=failed");
          }
        }
      }
      return;
    }

    try {
      const nextSnapshot = await settleCommandSnapshot(api.inviteUserToSpace(fence.spaceId, userId, fence.generation));
      if (
        !spaceMembersSnapshotMatches(snapshotRef.current, fence) ||
        !spaceMembersSnapshotMatches(nextSnapshot, fence)
      ) {
        return;
      }
    } catch {
      if (spaceMembersSnapshotMatches(snapshotRef.current, fence)) {
        appendSpaceMembersDiagnosticLog("invite outcome=transport_rejected");
      }
    }
  }

  async function cancelSpaceInvite(
    userId: string,
    trigger: SpaceMemberCancelTrigger,
    expectedFence: SpaceMemberFence | null = null
  ): Promise<void> {
    const currentSnapshot = snapshotRef.current;
    const fence = expectedFence ?? spaceMembersFenceForSnapshot(currentSnapshot);
    const settings = fence ? exactRoomSettingsForRoom(currentSnapshot, fence.spaceId) : null;
    const members = currentSnapshot?.state.domain.space_members;
    const invitedEntry = members?.space_invited.find((entry) => entry.user_id === userId);
    const operationPending =
      members?.operation.kind === "loading" ||
      members?.operation.kind === "inviting" ||
      members?.operation.kind === "cancellingInvite";
    const availabilityReason: SpaceInviteCancellationAvailabilityReason =
      !fence || !spaceMembersSnapshotMatches(currentSnapshot, fence)
        ? "settings_unavailable"
        : !settings
          ? "settings_unavailable"
          : !settings.permissions.can_kick
            ? "permission_denied"
            : operationPending
              ? "operation_pending"
              : !invitedEntry
                ? "invite_unavailable"
                : "available";
    appendSpaceMembersDiagnosticLog(
      `cancel trigger=${trigger} availability_reason=${availabilityReason}`
    );
    if (
      !fence ||
      !spaceMembersSnapshotMatches(currentSnapshot, fence) ||
      !settings?.permissions.can_kick ||
      operationPending ||
      !invitedEntry
    ) {
      return;
    }

    const navigationEpoch = spaceNavigationIntentEpochRef.current;
    const failureEpoch = ++spaceMembersCancelFailureEpochRef.current;
    setSpaceMembersCancelFailure(null);
    try {
      const nextSnapshot = await settleCommandSnapshot(api.cancelSpaceInvite(fence.spaceId, userId, fence.generation));
      if (
        spaceNavigationIntentEpochRef.current !== navigationEpoch ||
        !spaceMembersSnapshotMatches(snapshotRef.current, fence) ||
        !spaceMembersSnapshotMatches(nextSnapshot, fence)
      ) {
        return;
      }
      const nextOperation = nextSnapshot.state.domain.space_members.operation;
      const cancellationFailed =
        nextOperation.kind === "failed" &&
        nextOperation.space_id === fence.spaceId &&
        nextOperation.user_id === userId &&
        nextOperation.generation === fence.generation;
      if (!cancellationFailed) {
        spaceMembersCancelFailureEpochRef.current += 1;
      }
      setSpaceMembersCancelFailure(cancellationFailed ? fence : null);
      appendSpaceMembersDiagnosticLog(
        `cancel outcome=${cancellationFailed
          ? "failed"
          : nextOperation.kind === "cancellingInvite"
            ? "pending"
            : "settled"}`
      );
    } catch {
      if (
        spaceMembersCancelFailureEpochRef.current === failureEpoch &&
        spaceMembersSnapshotMatches(snapshotRef.current, fence) &&
        snapshotRef.current?.state.domain.space_members.space_invited.some(
          (entry) => entry.user_id === userId
        )
      ) {
        setSpaceMembersCancelFailure(fence);
        appendSpaceMembersDiagnosticLog("cancel outcome=transport_rejected");
      }
    }
  }

  async function reloadSpaceMemberRoles(): Promise<void> {
    const fence = spaceMembersFenceForSnapshot(snapshotRef.current);
    const operation = snapshotRef.current?.state.domain.space_members.operation;
    if (!fence || operation?.kind !== "roleUpdateFailed") {
      return;
    }
    const key = spaceMembersLoadDemandKey(fence);
    if (spaceMembersLoadDemandRef.current?.key === key) {
      spaceMembersLoadDemandRef.current = null;
    }
    await ensureSpaceMembersLoaded(fence);
  }

  async function updateSpaceMemberRole(
    userId: string,
    option: SpaceMemberRoleOption
  ): Promise<void> {
    const currentSnapshot = snapshotRef.current;
    const fence = spaceMembersFenceForSnapshot(currentSnapshot);
    const members = currentSnapshot?.state.domain.space_members;
    const entry = members?.space_joined.find((candidate) => candidate.user_id === userId);
    if (
      !fence ||
      !members ||
      !entry ||
      members.operation.kind === "updatingRole" ||
      !members.can_edit_roles ||
      entry.power_level === null ||
      !entry.role_options.some(
        (candidateOption) => candidateOption.power_level === option.power_level
      )
    ) {
      return;
    }

    const failureEpoch = ++spaceMembersRoleFailureEpochRef.current;
    const navigationEpoch = spaceNavigationIntentEpochRef.current;
    const expectedPowerLevel = entry.power_level;
    setSpaceMembersRoleTransportFailure(null);
    appendSpaceMembersDiagnosticLog("role trigger=select");
    try {
      const nextSnapshot = await settleCommandSnapshot(
        api.updateSpaceMemberRole(
          fence.spaceId,
          userId,
          fence.generation,
          members.power_levels_revision,
          expectedPowerLevel,
          option.power_level,
          option.requires_confirmation
        )
      );
      if (
        spaceNavigationIntentEpochRef.current !== navigationEpoch ||
        !spaceMembersSnapshotMatches(snapshotRef.current, fence) ||
        !spaceMembersSnapshotMatches(nextSnapshot, fence)
      ) {
        return;
      }
      const operation = nextSnapshot.state.domain.space_members.operation;
      if (operation.kind !== "roleUpdateFailed") {
        spaceMembersRoleFailureEpochRef.current += 1;
      }
      setSpaceMembersRoleTransportFailure(null);
      appendSpaceMembersDiagnosticLog(
        `role outcome=${operation.kind === "roleUpdateFailed" ? "failed" : operation.kind === "updatingRole" ? "pending" : "settled"}`
      );
    } catch {
      if (
        spaceMembersRoleFailureEpochRef.current === failureEpoch &&
        spaceNavigationIntentEpochRef.current === navigationEpoch &&
        spaceMembersSnapshotMatches(snapshotRef.current, fence) &&
        snapshotRef.current?.state.domain.space_members.space_joined.some(
          (entry) => entry.user_id === userId && entry.power_level === expectedPowerLevel
        )
      ) {
        setSpaceMembersRoleTransportFailure(fence);
        appendSpaceMembersDiagnosticLog("role outcome=transport_rejected");
      }
    }
  }

  async function closeFocusedContextPanel() {
    if (rightPanelMode === "files") {
      await closeFilesViewPanel();
      return;
    }
    if (rightPanelMode === "threads") {
      await closeThreadsListPanel();
      return;
    }
    if (rightPanelMode === "scheduledMessages") {
      closeScheduledSendsPanel();
      return;
    }
    if (rightPanelMode === "search") {
      await closeSearchPanel();
      return;
    }
    setSelectedProfileUserId(null);
    await setRightPanelModeClosingFocusedContext("closed");
  }

  async function closeSearchPanel() {
    if (searchTimer.current) {
      window.clearTimeout(searchTimer.current);
      searchTimer.current = null;
    }
    await settleCommand(api.closeSearch());
    setSearchQuery("");
    setRightPanelMode("closed");
  }

  function openActivityRow(roomId: string, eventId: string, threadRootEventId: string | null) {
    runInBackground(
      (async () => {
        if (threadRootEventId) {
          if (!(await drainActiveComposerScopesForNavigation(true, true))) return;
          await openThreadInRoom(roomId, threadRootEventId, "existingThread");
          return;
        }
        await settleCommand(api.openActivityEvent(roomId, eventId));
      })()
    );
  }

  async function openActivityRoom(roomId: string) {
    if (await selectRoom(roomId)) {
      setRightPanelMode("closed");
    }
  }

  function selectSearchResult(roomId: string, eventId: string) {
    runInBackground(settleCommand(api.selectSearchResult(roomId, eventId)));
  }

  function runContextMenuAction(actionId: ContextMenuActionId) {
    const activeMenu = contextMenu;
    setContextMenu(null);
    if (!activeMenu) {
      return;
    }

    const { target } = activeMenu;
    if (target.kind === "spaceMember") {
      const fence = spaceMembersFenceForSnapshot(snapshotRef.current);
      if (
        actionId === "inviteUserToSpace" &&
        fence?.spaceId === target.spaceId &&
        fence.generation === target.generation
      ) {
        runInBackground(inviteUserToSpace(target.userId, "context", fence));
      }
      return;
    }
    if (target.kind === "message") {
      switch (actionId) {
        case "replyToMessage":
          // #1643: the row supplies its own Reply route, so a thread-pane row
          // targets the thread composer rather than the main composer.
          if (target.onReply) {
            target.onReply();
            return;
          }
          runInBackground(setComposerReplyTarget(target.message.room_id, target.message.event_id));
          return;
        case "openThread":
          if (target.onOpenThread) {
            target.onOpenThread();
            return;
          }
          runInBackground(
            openThread(
              target.message.room_id,
              target.message.event_id,
              target.message.reply_count > 0 ? "existingThread" : "newThreadDraft"
            )
          );
          return;
        case "editMessage":
          // #1100: the row owns the editing surface. Open its inline editor
          // (which preserves formatting and mentions) instead of synthesizing
          // a plain-text edit from the shell.
          target.onOpenEdit?.();
          return;
        case "copySelectedText": {
          // #1155: the exact captured selection, through the same clipboard
          // helper every other copy action uses. Nothing is persisted.
          const selected = target.selectedText;
          if (selected) {
            void writeClipboardText(selected).catch(() => undefined);
          }
          return;
        }
        case "searchWebForSelectedText": {
          // #1155: transmitted only after the user picks this action, to the
          // fixed provider named in the localized label.
          const url = target.selectedText ? webSearchUrl(target.selectedText) : null;
          if (url) {
            runInBackground(openExternalHttpUrl(url));
          }
          return;
        }
        case "redactMessage":
          runInBackground(redactMessage(target.message.room_id, target.message.event_id));
          return;
        case "ignoreUser":
          runInBackground(ignoreUser(target.message.sender));
          return;
        case "unignoreUser":
          runInBackground(unignoreUser(target.message.sender));
          return;
        case "reportUser":
          openReportDialog({ kind: "user", userId: target.message.sender });
          return;
        case "reportContent":
          openReportDialog({
            kind: "content",
            roomId: target.message.room_id,
            eventId: target.message.event_id
          });
          return;
        default:
          return;
      }
    }

    if (target.kind === "room") {
      switch (actionId) {
        case "openUserInfo":
          if (target.dmUserId) {
            runInBackground(openDmUserInfo(target.roomId, target.dmUserId));
          }
          return;
        case "setRoomFavourite":
          settleCommandInBackground(api.setRoomTag(target.roomId, "favourite"));
          return;
        case "removeRoomFavourite":
          settleCommandInBackground(api.removeRoomTag(target.roomId, "favourite"));
          return;
        case "setRoomLowPriority":
          settleCommandInBackground(api.setRoomTag(target.roomId, "lowPriority"));
          return;
        case "removeRoomLowPriority":
          settleCommandInBackground(api.removeRoomTag(target.roomId, "lowPriority"));
          return;
        case "markRoomAsRead": {
          const room = snapshot?.state.domain.rooms.find((candidate) => candidate.room_id === target.roomId);
          const eventId = roomLatestDisplayEventId(room?.latest_event);
          if (eventId && eventId.trim().length > 0) {
            settleCommandInBackground(api.markRoomAsRead(target.roomId, eventId));
          }
          return;
        }
        case "markRoomAndThreadsAsRead":
          // #2216: Rust resolves the room's newest remote event as the receipt
          // boundary and sends one unthreaded private receipt there, which also
          // covers every thread the reader never opened.
          settleCommandInBackground(api.markRoomAndThreadsAsRead(target.roomId));
          return;
        case "markRoomAsUnread":
          settleCommandInBackground(api.markRoomAsUnread(target.roomId, true));
          return;
        case "reportRoom":
          openReportDialog({ kind: "room", roomId: target.roomId });
          return;
        case "leaveRoom":
          // #373: never leave straight from the menu click. The confirmation
          // owns the destructive step; the Rust `leave_room` command owns the
          // membership change and the resulting room list.
          setPendingRoomLeave({
            roomId: target.roomId,
            isDm: Boolean(target.dmUserId)
          });
          return;
        default:
          break;
      }
    }

    if (target.kind === "space" && actionId === "leaveSpace") {
      // Never leave straight from the menu click: the confirmation lets the
      // user choose whether the Space's joined rooms are left with it.
      setPendingSpaceLeave({ spaceId: target.spaceId });
      return;
    }

    const intent = rightPanelIntentForContextMenuAction(
      rightPanelTargetFromContextMenuTarget(target),
      actionId
    );
    if (!intent) {
      return;
    }

    const applyIntentMode = async () => {
      if (intent.mode) {
        await setRightPanelModeClosingFocusedContext(intent.mode);
      }
      if (intent.focusSearch) {
        setSearchScope("currentRoom");
        searchInputRef.current?.focus();
      }
    };

    // A context-menu entry is a pointer selection, not an internal projection:
    // say so, so the navigation ledger and the pending-activation rule see it.
    if (intent.selectRoomId) {
      runInBackground(selectRoom(intent.selectRoomId, "pointer").then(() => applyIntentMode()));
      return;
    }
    if (intent.selectSpaceId) {
      runInBackground(selectSpace(intent.selectSpaceId, "pointer").then(() => applyIntentMode()));
      return;
    }
    runInBackground(applyIntentMode());
  }

  async function runSearch(query: string, scope: SearchScopeKind) {
    const trimmed = query.trim();
    const searchMode = rightPanelModeForSearchQuery(trimmed);
    if (!trimmed) {
      await settleCommand(api.closeSearch());
      if (rightPanelMode === "search") {
        setRightPanelMode("closed");
      }
      return;
    }
    if (searchMode) {
      setRightPanelMode(searchMode);
    }
    await settleCommand(api.submitSearch(trimmed, scope));
  }

  // #87 Phase 4 IPC contract guard (fail-closed): an incompatible snapshot (a stale flat v1
  // snapshot or a mismatched Rust/TS build) was rejected at the setSnapshot boundary above, so
  // it never reached the render body's domain/ui reads. Show an explicit recovery screen
  // instead of the normal shell. This gate runs before the `!snapshot` check so a mismatch on
  // the very first snapshot still surfaces the recovery screen rather than the bare boot screen.
  if (schemaMismatchVersion !== null) {
    return (
      <div className="boot-screen" role="alert">
        <div className="boot-screen__notice">
          <span>{t("app.versionMismatch.title")}</span>
          <span className="boot-screen__notice-detail">{t("app.versionMismatch.detail")}</span>
        </div>
      </div>
    );
  }

  if (!snapshot) {
    return <div className="boot-screen">{t("app.title")}</div>;
  }

  const sessionKind = snapshot.state.domain.session.kind;
  const secureBackupGate = snapshot.state.domain.secure_backup_gate;
  const conversationAccess = snapshot.state.domain.conversation_access;
  // Computed before the sign-in-gate early return: the diagnostics dialog must
  // be renderable while the gate is active (#1265), and its report needs this.
  const effectiveRightPanelMode = effectiveRightPanelModeForSnapshot(rightPanelMode, snapshot);
  // #1748: reading and sending are separate admissions and Rust owns both. A
  // trusted restored session reads its cached conversations while Secure Backup
  // inspection is pending or failed inconclusively, so only the states Rust
  // keeps closed reach the blocking screen; trust/recovery blocking is
  // unchanged and keeps its recovery and diagnostics actions.
  const secureBackupStartupGateRequired =
    sessionKind === "ready" && !conversationAccess.readable;
  const secureBackupRuntimeDegraded =
    sessionKind === "ready" &&
    conversationAccess.readable &&
    secureBackupGate.kind !== "ready";
  const secureBackupRuntimeFailure = secureBackupGateFailure(secureBackupGate);
  // #2086: one answer for "will looking again help?", used by both the warning
  // sentence and the notice's re-check action, so the two surfaces cannot
  // disagree about whether a retry is worth offering.
  const secureBackupRetryCanHelp = secureBackupRecheckCanHelp(secureBackupGate);
  // A provisional cache is read-only: every user-content write is refused in
  // Rust while send admission is closed, including plaintext rooms.
  const composerReadOnly = !conversationAccess.sendAdmitted;
  // #2086: the notice beside the composer carries the way out of the block, and
  // the same element is reused by the thread and scheduled-send panes.
  const secureBackupSendNotice = composerReadOnly ? (
    <SecureBackupSendNotice
      retrying={secureBackupInspectionRetrying}
      retryable={secureBackupRetryCanHelp}
      onRetry={() => runInBackground(retrySecureBackupInspection())}
      onOpenSettings={() => openAccountSettings("encryption")}
    />
  ) : null;

  if (sessionKind === "restoring" || sessionKind === "loggingOut") {
    return <div className="boot-screen">{t("app.title")}</div>;
  }

  setActiveLocaleProfile(
    snapshot.state.domain.locale_profile.catalog_locale,
    snapshot.state.domain.locale_profile.pseudo_locale
  );
  // #1557: memoised children subscribe to this key, so a locale switch
  // re-renders them with the catalog activated above.
  const localeContextKey = activeLocaleKey(
    snapshot.state.domain.locale_profile.catalog_locale,
    snapshot.state.domain.locale_profile.pseudo_locale
  );

  const verificationGate =
    [
      "provisional",
      "awaitingVerification",
      "verifying",
      "awaitingBootstrapConfirmation",
      "rejecting",
      "locked"
    ].includes(sessionKind) ||
    secureBackupStartupGateRequired;
  if (verificationGate) {
    return (
      <>
        <SessionVerificationGate
          desktopApi={api}
          snapshot={snapshot}
          onReceipt={applyCommandReceipt}
          onSignOut={() => runInBackground(requestLogout())}
          onChooseRoomKeyImportSource={chooseRoomKeyImportSource}
          onImportRoomKeys={(sourcePath, passphrase) =>
            runInBackground(importRoomKeys(sourcePath, passphrase))
          }
          operations={{
            startOwnUserSas: () => api.startOwnUserSas(),
            submitRecovery: (secret) => api.submitRecovery(secret),
            recoverSecureBackup: api.recoverSecureBackup?.bind(api),
            bootstrapSecureBackup: (passphrase, intent) =>
              api.bootstrapSecureBackup(passphrase, intent),
            saveSecureBackupRecoveryKey: requestSecureBackupRecoveryKeySave,
            confirmSecureBackupRecoveryKeySaved: (revealRequestId) =>
              api.confirmSecureBackupRecoveryKeySaved(revealRequestId),
            retrySecureBackupInspection: api.retrySecureBackupInspection?.bind(api),
            openSecureBackupDiagnostics: openDiagnostics
          }}
        />
        {diagnosticsOpen ? (
          <DiagnosticDialog
            report={diagnosticSample ? diagnosticReportFor(snapshot, diagnosticSample) : null}
            onClose={closeDiagnostics}
            onSaveReport={isTauriRuntime() ? saveDiagnosticsReport : undefined}
          />
        ) : null}
      </>
    );
  }

  if (sessionKind === "capabilityBlocked") {
    const blockedSession = snapshot.state.domain.session;
    return (
      <SlidingSyncCapabilityBlockedScreen
        isBusy={isBusy}
        session={blockedSession}
        onRetry={() => runInBackground(retrySlidingSyncCapability())}
        onSignOut={() => runInBackground(requestLogout())}
        onChangeHomeserver={() => runInBackground(changeCapabilityHomeserver())}
      />
    );
  }

  if (sessionKind !== "ready") {
    return (
      <AuthScreen
        deviceName={loginDeviceName}
        effectiveServer={loginServer}
        isBusy={isBusy || sessionKind === "authenticating"}
        matrixId={loginUsername}
        passwordFilled={loginPasswordFilled}
        passwordInputRef={loginPasswordRef}
        serverOverride={loginServerOverride}
        snapshot={snapshot}
        transportError={loginTransportError}
        onCancel={
          addAccountTabCancellable
            ? () => onRemoveSignedOutAccountTab(accountTabId!)
            : undefined
        }
        onDiscoverLoginMethods={() => runInBackground(discoverLoginMethods())}
        onDeviceNameChange={changeLoginDeviceName}
        onMatrixIdChange={changeLoginUsername}
        onPasswordPresenceChange={setLoginPasswordFilled}
        onServerOverrideChange={changeLoginServerOverride}
        onStartOidcLogin={(method) => runInBackground(startOidcLogin(method))}
        onCancelOidcLogin={cancelBrowserAttempt}
        browserAttemptPending={browserAttemptPending}
        onSubmit={submitLogin}
      />
    );
  }

  const activeRoom = snapshot.state.domain.rooms.find(
    (room) => room.room_id === snapshot.state.ui.navigation.active_room_id
  );
  const runtimeAlerts: RuntimeAlert[] = [];
  if (secureBackupRuntimeDegraded) {
    runtimeAlerts.push({
      kind: "secureBackup",
      severity: "warning",
      title: t("sessionStatus.runtimeAlertSecureBackup"),
      detail: [
        // #2086: the warning must not promise retries that cannot happen.
        secureBackupRetryCanHelp
          ? t("gate.secureBackupRuntimeDegraded")
          : t("gate.secureBackupRuntimeBlocked"),
        // #2086: the explanation follows the recorded cause, so an immediate
        // HTTP error is not described as a timeout.
        secureBackupRuntimeFailure
          ? secureBackupFailurePresentation(
              secureBackupRuntimeFailure,
              secureBackupGateFailureDetail(secureBackupGate)
            ).explanation
          : null
      ]
        .filter((value): value is string => Boolean(value))
        .join(" "),
      retryable: Boolean(api.retrySecureBackupInspection)
    });
  }
  if (typeof snapshot.state.domain.sync !== "string") {
    const syncStatus = syncStatePresentation(snapshot.state.domain.sync);
    runtimeAlerts.push({
      kind: "sync",
      severity: "reconnecting" in snapshot.state.domain.sync ? "warning" : "error",
      title: t("sessionStatus.sync"),
      detail: syncStatus.ariaLabel,
      retryable: syncStatus.offersRetry
    });
  }
  if (snapshot.state.domain.current_session_status.status === "failed") {
    runtimeAlerts.push({
      kind: "session",
      severity:
        snapshot.state.domain.current_session_status.kind === "timed_out" ||
        snapshot.state.domain.current_session_status.kind === "connectivity_unavailable" ||
        snapshot.state.domain.current_session_status.kind === "network"
          ? "warning"
          : "error",
      title:
        snapshot.state.domain.current_session_status.kind === "timed_out" ||
        snapshot.state.domain.current_session_status.kind === "connectivity_unavailable" ||
        snapshot.state.domain.current_session_status.kind === "network"
          ? t("sessionStatus.connectionUnavailable")
          : t("sessionStatus.failed"),
      detail: currentSessionStatusFailureLabel(snapshot.state.domain.current_session_status.kind),
      retryable: false
    });
  }
  const activeSpace = snapshot.state.domain.spaces.find(
    (space) => space.space_id === snapshot.state.ui.navigation.active_space_id
  );
  const activeSpacePeopleScope = peoplePanelScope?.kind === "space" ? peoplePanelScope : null;
  const canInviteToSpace = Boolean(
    activeSpace &&
      activeSpacePeopleScope?.spaceId === activeSpace.space_id &&
      exactRoomSettingsForRoom(snapshot, activeSpace.space_id)?.permissions.can_invite
  );
  const spaceInviteAvailabilityReason: SpaceInviteAvailabilityReason = activeSpacePeopleScope
    ? spaceInviteAvailabilityReasonForSnapshot(snapshot, activeSpacePeopleScope.spaceId)
    : "settings_unavailable";
  const canCancelInvite = Boolean(
    activeSpace &&
      activeSpacePeopleScope?.spaceId === activeSpace.space_id &&
      exactRoomSettingsForRoom(snapshot, activeSpace.space_id)?.permissions.can_kick
  );
  const cancelAvailabilityReason: SpaceInviteCancellationAvailabilityReason = activeSpacePeopleScope
    ? spaceInviteCancellationAvailabilityReasonForSnapshot(snapshot, activeSpacePeopleScope.spaceId)
    : "settings_unavailable";
  const cancelInviteFailure = Boolean(
    spaceMembersCancelFailure &&
      spaceMembersSnapshotMatches(snapshot, spaceMembersCancelFailure)
  );
  const homeContextActive = snapshot.sidebar.account_home.is_active && !activeSpace;
  const activeSpaceName = activeSpace
    ? spaceLocalOverrides[activeSpace.space_id]?.name?.trim() || activeSpace.display_name
    : snapshot.sidebar.account_home.display_name;
  const threadsListScope: ThreadsListScope = activeSpace
    ? { kind: "space", space_id: activeSpace.space_id }
    : { kind: "home" };
  const openThreadsListScope: ThreadsListScope =
    snapshot.state.ui.threads_list.kind === "closed"
      ? threadsListScope
      : threadsListScopeFromKey(snapshot.state.ui.threads_list.room_id);
  const activeSearchState = correlatedSearchState(
    snapshot.state.domain.search,
    searchQuery,
    searchScope
  );
  const trimmedSearchQuery = searchQuery.trim();
  const searchPending =
    Boolean(trimmedSearchQuery) &&
    (activeSearchState === null ||
      activeSearchState.kind === "editing" ||
      activeSearchState.kind === "searching");
  const searchResults = activeSearchState?.kind === "results" ? activeSearchState.results : [];
  const searchTooShortMinChars =
    activeSearchState?.kind === "tooShort" ? activeSearchState.min_chars : null;
  const searchResultsQuery =
    activeSearchState?.kind === "results"
      ? activeSearchState.query
      : activeSearchState?.kind === "tooShort"
        ? activeSearchState.query
      : searchPending
        ? trimmedSearchQuery
        : "";
  const searchHighlightQuery = activeSearchState?.kind === "results" ? searchResultsQuery : "";
  const searchIndexingPending =
    activeSearchState?.kind === "results" &&
    searchResults.length === 0 &&
    searchCrawlerHasPendingIndexing(snapshot.state.domain.search_crawler);
  const rightPanelOpen = !["closed", "userSettings", "keyboardSettings"].includes(effectiveRightPanelMode);
  const fittedShellWidths = fitShellWidths(
    sidebarWidth,
    rightPanelWidth,
    viewportWidth,
    rightPanelOpen
  );
  const appGridStyle = {
    "--sidebar-width": `${fittedShellWidths.sidebarWidth}px`,
    "--right-panel-width": `${fittedShellWidths.rightPanelWidth}px`
  } as CSSProperties;

  function diagnosticReportFor(
    appSnapshot: DesktopSnapshot,
    { runtime: runtimeSnapshot, renderer }: NonNullable<typeof diagnosticSample>
  ): string {
    const localDiagnosticSnapshot = diagnosticLogBuffer.snapshot();
    return diagnosticReport({
      snapshot: appSnapshot,
      panelMode: effectiveRightPanelMode,
      sendStatus: qaSendStatus,
      timelineDiagnostics,
      domDiagnostics: qaRenderedDomDiagnostics(),
      uiLatencyDiagnostics: readUiLatencyDiagnostics(),
      stateDeltaStats: getAppStoreDeltaStats(),
      timelineTransportStats: getTimelineTransportStats(),
      jsErrors: getRecentJsErrors(),
      logEntries: [...localDiagnosticSnapshot.entries, ...runtimeSnapshot.entries],
      droppedLogEntries: localDiagnosticSnapshot.droppedEntries + runtimeSnapshot.droppedEntries,
      slidingSyncDiagnostics: runtimeSnapshot.slidingSync,
      navigationDiagnostics: runtimeSnapshot.navigation,
      securityDiagnostics: qaSecurityDiagnostics(),
      rendererContextDiagnostics: renderer
    });
  }

  function beginWindowResize(
    event: PointerEvent<HTMLButtonElement>,
    onMove: (moveEvent: globalThis.PointerEvent) => void
  ) {
    event.preventDefault();
    windowResizeDragCleanupRef.current?.();
    const cleanup = () => {
      window.removeEventListener("pointermove", onPointerMove);
      window.removeEventListener("pointerup", onPointerUp);
      if (windowResizeDragCleanupRef.current === cleanup) {
        windowResizeDragCleanupRef.current = null;
      }
    };
    function onPointerMove(moveEvent: globalThis.PointerEvent) {
      onMove(moveEvent);
    }
    function onPointerUp() {
      cleanup();
    }
    windowResizeDragCleanupRef.current = cleanup;
    window.addEventListener("pointermove", onPointerMove);
    window.addEventListener("pointerup", onPointerUp, { once: true });
  }

  function beginSidebarResize(event: PointerEvent<HTMLButtonElement>) {
    const startX = event.clientX;
    const startWidth = fittedShellWidths.sidebarWidth;
    beginWindowResize(event, (moveEvent) => {
      setSidebarWidth(clampSidebarWidth(startWidth + moveEvent.clientX - startX));
    });
  }

  function beginRightPanelResize(event: PointerEvent<HTMLButtonElement>) {
    const startX = event.clientX;
    const startWidth = fittedShellWidths.rightPanelWidth;
    beginWindowResize(event, (moveEvent) => {
      setRightPanelWidth(clampRightPanelWidth(startWidth - moveEvent.clientX + startX));
    });
  }

  return (
    <ActiveLocaleContext.Provider value={localeContextKey}>
    <TimelineStoreContext.Provider value={timelineStoreContextValue}>
    <MarkdownDocumentOpenerContext.Provider value={openMarkdownDocument}>
    <MarkdownDocumentDiffOpenerContext.Provider value={openMarkdownDocumentDiff}>
    <ComposerPreviewRendererContext.Provider value={renderComposerPreview}>
    <ImagePacksRuntimeContext.Provider value={imagePacksRuntime}>
      <div
        className="desktop"
        data-density={displayDensity}
      >
        <TopBar
          accountTabs={accountTabs}
          selectedAccountTabId={accountTabId}
          onSelectAccountTab={onSelectAccountTab}
          onAddAccountTab={onAddAccountTab}
          onRemoveSignedOutAccountTab={onRemoveSignedOutAccountTab}
          onAccountTabAction={onAccountTabAction}
          activeRoomName={activeRoom ? roomDisplayLabel(activeRoom) : null}
          activeSpaceName={activeSpaceName}
          platform={snapshot.state.domain.locale_profile.platform}
          searchInputRef={searchInputRef}
          searchQuery={searchQuery}
          searchScope={searchScope}
          onOpenAppSettings={() => requestSettingsScope("app")}
          onOpenDiagnostics={() => {
            runInBackground(openDiagnostics());
          }}
          onSearchQueryChange={setSearchQuery}
          onSearchScopeChange={setSearchScope}
        />
        {eventNavigation?.kind === "opening" ? (
          // #1146: Rust publishes `opening` at click admission; show it until
          // the bounded anchored/live-fallback/failed outcome replaces it.
          <div className="navigation-pending" role="status">
            <p className="navigation-pending-text">{t("navigation.opening")}</p>
            {/* #1848: cancel through the existing close command; no failure is published. */}
            <button
              className="navigation-pending-cancel"
              type="button"
              onClick={() => {
                settleCommandInBackground(api.closeFocusedContext());
              }}
            >
              {t("action.cancel")}
            </button>
          </div>
        ) : null}
        {eventNavigation?.kind === "failed" ? (
          <div className="navigation-failure" role="alert">
            <p className="navigation-failure-text">{t("navigation.failed")}</p>
            <Tooltip label={t("navigation.failedDismiss")} placement="below" align="end">
              {(tooltipProps) => (
                <button
                  className="icon-button"
                  type="button"
                  aria-label={t("navigation.failedDismiss")}
                  onClick={() => {
                    settleCommandInBackground(api.dismissEventNavigationFailure());
                  }}
                  {...tooltipProps}
                >
                  <X size={ICON_SIZE.small} />
                </button>
              )}
            </Tooltip>
          </div>
        ) : null}
      <div
        className={`app-grid ${rightPanelOpen ? "right-panel-open" : "thread-closed"}`}
        style={appGridStyle}
      >
        <WorkspaceRail
          snapshot={snapshot}
          accountTab={accountTabs?.tabs.find((tab) => tab.id === accountTabId) ?? null}
          savedMessagesOpen={effectiveRightPanelMode === "savedMessages"}
          onCreateSpace={() => openCreateDialog("space")}
          onOpenContextMenu={openContextMenu}
          onOpenSavedMessages={() => {
            runInBackground(toggleSavedMessagesPanel());
          }}
          onOpenUserSettings={() => {
            openAccountSettings();
          }}
          onReorderSpaces={(spaceIds) => {
            runInBackground(reorderSpaces(spaceIds));
          }}
          onSelectSpace={selectSpace}
          onRequestAvatarThumbnail={
            AVATAR_THUMBNAIL_DOWNLOADS_ENABLED ? requestMemberAvatarThumbnail : undefined
          }
        />
        <Sidebar
          activeRoomId={snapshot.state.ui.navigation.active_room_id}
          activeView={primaryView}
          snapshot={snapshot}
          onCreateRoom={() => openCreateDialog("room")}
          onAddExistingRoom={(spaceId) => setAddExistingRoomSpaceId(spaceId)}
          onNewDm={openNewDmDialog}
          onOpenContextMenu={openContextMenu}
          onOpenActivity={() => {
            runInBackground(openHomeActivityView());
          }}
          onOpenExplore={() => {
            runInBackground((homeContextActive ? openHomeExploreView() : openExploreView()));
          }}
          onOpenInvites={() => {
            runInBackground((homeContextActive ? openHomeInvitesView() : openInvitesView()));
          }}
          onOpenThreads={() => {
            runInBackground(openThreadsListPanel(threadsListScope));
          }}
          onOpenScheduledMessages={() => {
            const scope: ScheduledSendsScope = activeSpace
              ? { kind: "space", space_id: activeSpace.space_id }
              : { kind: "home" };
            runInBackground(openScheduledSendsPanel(scope));
          }}
          onOpenSpaceInfo={() => {
            runInBackground(setRightPanelModeClosingFocusedContext("spaceInfo"));
          }}
          onOpenSpaceMembers={() => {
            runInBackground(openSpaceMembers("sidebar"));
          }}
          spaceMemberCounts={{
            joined: snapshot.state.domain.space_members.space_joined.length,
            childOnly: snapshot.state.domain.space_members.child_room_only.length
          }}
          onJoinRoom={(roomId) => {
            runInBackground(joinRoom(roomId));
          }}
          onSelectRoom={selectRoom}
          onUpdateSettings={(patch) => {
            runInBackground(updateSettings(patch));
          }}
          onRequestAvatarThumbnail={
            AVATAR_THUMBNAIL_DOWNLOADS_ENABLED ? requestMemberAvatarThumbnail : undefined
          }
        />
        <button
          className="app-grid-resizer"
          type="button"
          aria-label={t("workspace.resizeRoomList")}
          onPointerDown={beginSidebarResize}
        />
        {rightPanelOpen ? (
          <button
            className="app-grid-right-resizer"
            type="button"
            aria-label={t("workspace.resizeRightPanel")}
            onPointerDown={beginRightPanelResize}
          />
        ) : null}
        {primaryView === "activity" ? (
          <ActivityPane
            activity={snapshot.state.domain.activity}
            onClose={() => {
              runInBackground(closeActivityView());
            }}
            onLoadMore={(tab, cursor) => {
              runInBackground(paginateActivity(tab, cursor));
            }}
            onMarkRead={(target) => {
              runInBackground(markActivityRead(target));
            }}
            onOpenRow={(row) => {
              if (row.kind === "event" && row.event_id !== null) {
                openActivityRow(row.room_id, row.event_id, row.thread_root_event_id);
              } else if (row.kind === "roomUnread") {
                runInBackground(openActivityRoom(row.room_id));
              }
            }}
            onRequestAvatarThumbnail={
              AVATAR_THUMBNAIL_DOWNLOADS_ENABLED ? requestMemberAvatarThumbnail : undefined
            }
            onRetryResolution={() => {
              runInBackground(retryActivityResolution());
            }}
            onSetTab={(tab) => {
              runInBackground(setActivityTab(tab));
            }}
          />
        ) : primaryView === "explore" ? (
          <ExplorePane
            addressDraft={directoryAddressDraft}
            addressNotice={directoryAddressNotice}
            isBusy={isBusy}
            queryDraft={directorySearchDraft}
            serverDraft={directoryServerDraft}
            snapshot={snapshot}
            onAddressChange={(value) => {
              setDirectoryAddressDraft(value);
              setDirectoryAddressNotice(null);
            }}
            onJoinRoom={(room) => {
              runInBackground(joinDirectoryRoom(room));
            }}
            onQueryChange={setDirectorySearchDraft}
            onServerChange={setDirectoryServerDraft}
            onSearch={() => {
              runInBackground(submitDirectorySearch());
            }}
            onSubmitAddress={() => {
              runInBackground(submitDirectoryAddress());
            }}
          />
        ) : primaryView === "invites" ? (
          <InvitesPane
            inviteActionError={inviteActionError}
            isBusy={isBusy}
            snapshot={snapshot}
            onAcceptInvite={(roomId) => {
              runInBackground(acceptInvite(roomId));
            }}
            onDeclineInvite={(roomId) => {
              runInBackground(declineInvite(roomId));
            }}
            onNewDm={openNewDmDialog}
          />
        ) : !activeRoom ? (
          <NoRoomPane />
        ) : (
          <TimelinePane
            activeRoomName={roomDisplayLabel(activeRoom)}
            sendingAccount={sendingAccount}
            composerDocument={composerDocument}
            onDismissComposerAssistantDraft={() => {
              if (timelineRoomId) {
                void dismissAssistantDraftMarker({ kind: "main", room_id: timelineRoomId });
              }
            }}
            composerNotice={
              composerNotice &&
              "Room" in composerNotice.key.kind &&
              noticeMatchesMainComposer(
                composerNotice.key,
                snapshot.state.ui.timeline.room_id ?? "",
                readyComposerDraftAccountOwner(snapshot)?.userId ?? ""
              )
                ? composerNotice.message
                : null
            }
            composerDraftKey={mainComposerDraftImeKey}
            composerMode={composerModeProp(snapshot.state.ui.timeline.composer.mode)}
            canEdit={!composerReadOnly}
            readOnlyNotice={secureBackupSendNotice}
            resolveComposerKeyAction={resolveComposerKeyAction}
            searchQuery={searchHighlightQuery}
            searchResults={searchResults}
            showSearchResults={false}
            snapshot={snapshot}
            accountTabId={accountTabId ?? undefined}
            timelineTransport={appTimelineTransport}
            onRequestHistoryKeys={requestHistoryKeys}
            onRequestAvatarThumbnail={
              AVATAR_THUMBNAIL_DOWNLOADS_ENABLED ? requestMemberAvatarThumbnail : undefined
            }
            onReturnToLive={async () => {
              // #161: leave the anchored (jump-to-date) main-pane view. Closing
              // the focused context clears navigation.main_timeline_anchor in
              // Rust, so the main pane re-renders the live room timeline.
              await settleCommand(api.closeFocusedContext());
            }}
            onCancelReply={() => {
              runInBackground(cancelComposerReply());
            }}
            onCancelScheduledSend={(scheduledId) => {
              runInBackground(cancelScheduledSend(scheduledId));
            }}
            scheduledSendNotice={scheduledSendNotice}
            onAttachFiles={stageUploadFiles}
            onClearUploadStaging={() => {
              runInBackground(clearUploadStaging());
            }}
            onUpdateStagedUploadCaption={(stagedId, document) =>
              updateStagedUploadCaption(stagedId, document)
            }
            onSelectStagedUploadOutput={(stagedId, selection) => {
              runInBackground(selectStagedUploadOutput(stagedId, selection));
            }}
            onSendStagedAttachments={() => {
              runInBackground(sendStagedAttachments());
            }}
            onLoadStagedUploadPreview={loadStagedUploadPreview}
            onRetryStagedUploadPreparation={(stagedId) => {
              runInBackground(retryStagedUploadPreparation(stagedId));
            }}
            onUseOriginalStagedUpload={(stagedId) => {
              runInBackground(useOriginalStagedUpload(stagedId));
            }}
            onComposerDocumentChange={(document) => {
              updateComposerDraft(document);
            }}
            onComposerMathModeChange={(enabled) => {
              runInBackground(
                updateSettings({
                  // #1244: math mode is app-scoped while the same patch shape
                  // carries account-scoped recent emojis; name the scope so the
                  // reducer applies the math change.
                  scope: "app",
                  composer: {
                    ...snapshot.state.domain.settings.values.composer,
                    math_mode: enabled
                  }
                })
              );
            }}
            onRecentEmojisChange={(recent_emojis) => {
              runInBackground(
                updateSettings({
                  // Recent emojis are account-scoped while the same patch shape
                  // carries app-scoped math mode, so name the scope; an unnamed
                  // patch takes the Settings dialog's open tab (#1244).
                  scope: "account",
                  composer: {
                    ...snapshot.state.domain.settings.values.composer,
                    recent_emojis
                  }
                })
              );
            }}
            onMentionQueryChange={(roomId, surface, query) => {
              if (query !== null) {
                runInBackground(api.queryMentionCandidates(roomId, surface, query));
              }
            }}
            onOpenThread={openThread}
            onOpenMatrixTarget={(target) => {
              runInBackground(openMatrixTarget(target));
            }}
            onOpenReplyQuote={(roomId, eventId) => {
              runInBackground(openReplyQuoteEvent(roomId, eventId));
            }}
            onOpenSenderProfile={(roomId, userId) => {
              runInBackground(openRoomUserProfile(roomId, userId));
            }}
            onStartDirectMessage={(userId, displayLabel) => {
              runInBackground(startDirectMessage(userId, displayLabel));
            }}
            onOpenSenderDeviceAdvisory={setSenderDeviceAdvisoryTarget}
            onReply={(roomId, eventId) => {
              runInBackground(setComposerReplyTarget(roomId, eventId));
            }}
            onRescheduleScheduledSend={(scheduledId, document, sendAtMs) => {
              runInBackground(rescheduleScheduledSend(scheduledId, document, sendAtMs));
            }}
            onScheduleSend={(sendAtMs, document) => {
              runInBackground(scheduleSend(sendAtMs, document));
            }}
            onStartPoll={startPoll}
            onSendText={sendText}
            onOpenContextMenu={openContextMenu}
            onRedactMessage={redactMessage}
            onResultSelect={selectSearchResult}
            onSetLocalUserAlias={(userId, alias) => {
              runInBackground(setLocalUserAlias(userId, alias));
            }}
            onOpenPinnedMessages={() => {
              const roomId = snapshot.state.ui.navigation.active_room_id;
              if (roomId) {
                runInBackground(openPinnedMessagesPanel(roomId));
              }
            }}
            onOpenPeople={() => {
              runInBackground(openPeoplePanel());
            }}
            onOpenThreads={() => {
              const roomId = snapshot.state.ui.navigation.active_room_id;
              if (roomId) {
                runInBackground(openThreadsListPanel({ kind: "room", room_id: roomId }));
              }
            }}
            onOpenRoomInfoSetting={() => {
              if (activeRoom) {
                setRoomInfoReveal({ roomId: activeRoom.room_id, setting: "joinRule" });
              }
              setRightPanelMode("roomInfo");
            }}
            onToggleRoomInfo={() => {
              if (rightPanelOpen) {
                if (effectiveRightPanelMode === "thread") {
                  runInBackground(closeThread());
                } else if (effectiveRightPanelMode === "roomInfo") {
                  runInBackground(setRightPanelModeClosingFocusedContext("closed"));
                } else {
                  runInBackground(setRightPanelModeClosingFocusedContext("roomInfo"));
                }
              } else {
                runInBackground(setRightPanelModeClosingFocusedContext("roomInfo"));
              }
            }}
            onTimelineDiagnosticsChange={updateTimelineDiagnostics}
            onTimelineDiagnosticLogEntry={appendDiagnosticLog}
          />
        )}
        <ContextualRightPanel
          onAcceptInvite={(roomId) => {
            runInBackground(acceptInvite(roomId));
          }}
          onJoinRoom={(roomId) => {
            runInBackground(joinRoom(roomId));
          }}
          activeRoom={activeRoom ?? null}
          activeSpace={activeSpace ?? null}
          activeSpaceName={activeSpaceName}
          accountManagementUrl={snapshot.state.domain.account_management_url}
          accountTabs={accountTabs}
          selectedAccountTabId={accountTabId}
          onSelectAccountTab={onSelectAccountTab}
          onAddAccountTab={onAddAccountTab}
          onRemoveSignedOutAccountTab={onRemoveSignedOutAccountTab}
          onAccountTabAction={onAccountTabAction}
          canRestartSync={syncStatePresentation(snapshot.state.domain.sync).restartable}
          onRestartSync={() => runInBackground(restartSync())}
          runtimeAlerts={runtimeAlerts}
          runtimeAlertRetrying={secureBackupInspectionRetrying}
          secureBackupNotice={secureBackupSendNotice}
          onRetryRuntimeAlert={(kind) => {
            if (kind === "secureBackup") {
              runInBackground(retrySecureBackupInspection());
            } else if (kind === "sync") {
              runInBackground(restartSync());
            }
          }}
          settingsScope={settingsScope ?? "account"}
          accountSettingsCategory={accountSettingsCategory}
          onRetrySecureBackupInspection={() =>
            runInBackground(retrySecureBackupInspection())
          }
          sendingAccount={sendingAccount}
          onSettingsScopeChange={requestSettingsScope}
          displayDensity={displayDensity}
          composerReadOnly={composerReadOnly}
          isRecoveryBusy={isBusy}
          mode={effectiveRightPanelMode}
          markdownDocument={markdownDocument}
          markdownDocumentDiff={markdownDocumentDiff}
          onReplyToMarkdownDocumentBlock={(source, block, formattedQuote) => {
            runInBackground(replyToMarkdownDocumentBlock(source, block, formattedQuote));
          }}
          threadsListScope={openThreadsListScope}
          peoplePanelScope={peoplePanelScope}
          selectedProfileUserId={selectedProfileUserId}
          onOpenMatrixTarget={(target) => {
            runInBackground(openMatrixTarget(target));
          }}
          recoverySecretFilled={recoverySecretFilled}
          recoverySecretInputRef={recoverySecretRef}
          snapshot={snapshot}
          timelineTransport={appTimelineTransport}
            onRequestHistoryKeys={requestHistoryKeys}
          searchIndexingPending={searchIndexingPending}
          searchPending={searchPending}
          searchTooShortMinChars={searchTooShortMinChars}
          searchQuery={searchResultsQuery}
          searchResults={searchResults}
          onCloseThread={() => {
            runInBackground(closeThread());
          }}
          onClosePanel={() => {
            if (effectiveRightPanelMode === "userSettings" || effectiveRightPanelMode === "keyboardSettings") {
              requestSettingsScope(null);
            }
            runInBackground(closeFocusedContextPanel());
          }}
          onOpenThread={(roomId, rootEventId, intent) => {
            runInBackground(openThreadInRoom(roomId, rootEventId, intent));
          }}
          onOpenFiles={(scope) => {
            runInBackground(openFilesView(scope));
          }}
          onOpenPinnedEvent={(roomId, eventId, threadRootEventId) => {
            runInBackground(openPinnedEvent(roomId, eventId, threadRootEventId));
          }}
          onUnpinPinnedEvent={(roomId, eventId) => {
            runInBackground(unpinPinnedEvent(roomId, eventId));
          }}
          onRefreshSavedMessages={() => {
            runInBackground(refreshSavedMessages());
          }}
          onOpenSavedMessage={(roomId, eventId) => {
            runInBackground(openSavedMessageEvent(roomId, eventId));
          }}
          onUnsaveMessage={(roomId, eventId) => {
            runInBackground(unsaveSavedMessage(roomId, eventId));
          }}
          onOpenContextMenu={openContextMenu}
          onOpenSpaceMembers={
            activeSpace
              ? (startInInviteMode = false) => {
                  runInBackground(openSpaceMembers("space_info", startInInviteMode));
                }
              : undefined
          }
          startSpaceMembersInInviteMode={startSpaceMembersInInviteMode}
          onDiagnostic={appendSpaceMembersDiagnosticLog}
          onInviteUserToSpace={(userId) => {
            runInBackground(inviteUserToSpace(userId, "inline"));
          }}
          onInviteSearchCandidateToSpace={(userId) => inviteUserToSpace(userId, "search")}
          onSearchSpaceInviteTargets={searchSpaceInviteTargets}
          onResetSpaceInviteSearch={resetSpaceInviteSearch}
          canInviteToSpace={canInviteToSpace}
          spaceInviteAvailabilityReason={spaceInviteAvailabilityReason}
          onCancelInvite={(userId) => {
            runInBackground(cancelSpaceInvite(userId, "inline"));
          }}
          canCancelInvite={canCancelInvite}
          cancelAvailabilityReason={cancelAvailabilityReason}
          cancelInviteFailure={cancelInviteFailure}
          roleUpdateFailure={
            spaceMembersRoleTransportFailure !== null &&
            spaceMembersSnapshotMatches(snapshot, spaceMembersRoleTransportFailure)
          }
          onUpdateSpaceMemberRole={(userId, option) => {
            runInBackground(updateSpaceMemberRole(userId, option));
          }}
          onReloadSpaceMemberRoles={() => {
            runInBackground(reloadSpaceMemberRoles());
          }}
          onOpenPeople={() => {
            runInBackground(openPeoplePanel());
          }}
          onOpenProfile={(userId) => {
            setSelectedProfileUserId(userId);
            runInBackground(setRightPanelModeClosingFocusedContext("profile"));
          }}
          onBackToPeople={() => {
            setSelectedProfileUserId(null);
            runInBackground(setRightPanelModeClosingFocusedContext("people"));
          }}
          onRefreshFilesView={(scope, filter, sort) => {
            runInBackground(refreshFilesView(scope, filter, sort));
          }}
          onPaginateThreadsList={(scope) => {
            runInBackground(paginateThreadsList(scope));
          }}
          onCancelScheduledSend={(scheduledId) => {
            runInBackground(cancelScheduledSend(scheduledId));
          }}
          onRescheduleScheduledSend={(scheduledId, document, sendAtMs) => {
            runInBackground(rescheduleScheduledSend(scheduledId, document, sendAtMs));
          }}
          scheduledSendNotice={scheduledSendNotice}
          onOpenRecovery={() => {
            runInBackground(setRightPanelModeClosingFocusedContext("recovery"));
          }}
          onManageAccount={() => {
            const url = snapshot.state.domain.account_management_url;
            if (url) {
              runInBackground(openExternalHttpUrl(url));
            }
          }}
          onRefreshCurrentSessionStatus={(trigger) => {
            settleCommandInBackground(api.refreshCurrentSessionStatus(trigger));
          }}
          sessionAccessTokenAvailable={snapshot.state.domain.session.kind === "ready"}
          onRetrieveSessionAccessToken={() => {
            const session = snapshot.state.domain.session;
            if (session.kind !== "ready") return Promise.reject(new Error("session unavailable"));
            return api.currentSessionAccessToken(session);
          }}
          onProbeLocalEncryption={() => {
            runInBackground(probeLocalEncryptionHealth());
          }}
          onResetLocalData={() => {
            setResetLocalDataConfirmOpen(true);
          }}
          onLogout={() => {
            runInBackground(requestLogout());
          }}
          onInviteUser={openInviteUserDialog}
          onReturnToInvite={() => {
            runInBackground(returnToInviteUserDialog());
          }}
          onModerateMember={(roomId, targetUserId, action, reason) => {
            runInBackground(moderateRoomMember(roomId, targetUserId, action, reason));
          }}
          onResolveKnockRequest={(roomId, targetUserId, decision) => {
            // #1421: accepting a knock invites the requester; declining kicks
            // the pending membership. Both reuse the existing command paths.
            // Refresh the member snapshot afterwards so a resolved request is
            // not left behind as a stale, re-actionable row.
            runInBackground(
              (async () => {
                if (decision === "accept") {
                  await settleCommand(api.inviteUser(roomId, targetUserId));
                } else {
                  await moderateRoomMember(roomId, targetUserId, "kick", null);
                }
                await settleCommand(api.loadRoomSettings(roomId)).catch(() => undefined);
              })()
            );
          }}
          onSetLocalUserAlias={(userId, alias) => {
            runInBackground(setLocalUserAlias(userId, alias));
          }}
          onRequestMemberAvatarThumbnail={
            AVATAR_THUMBNAIL_DOWNLOADS_ENABLED
              ? requestMemberAvatarThumbnail
              : undefined
          }
          onSetRoomNotificationMode={(roomId, mode) => {
            runInBackground(setRoomNotificationMode(roomId, mode));
          }}
          onRepairRoomTimeline={(roomId) => {
            runInBackground(repairRoomTimeline(roomId));
          }}
          onForceRotateOutboundSession={forceRotateOutboundSession}
          historyExportControls={historyExportControls}
          onOpenReplyQuote={(roomId, eventId) => {
            runInBackground(openReplyQuoteEvent(roomId, eventId));
          }}
          onOpenSenderProfile={(roomId, userId) => {
            runInBackground(openRoomUserProfile(roomId, userId));
          }}
          onStartDirectMessage={(userId, displayLabel) => {
            runInBackground(startDirectMessage(userId, displayLabel));
          }}
          onOpenSenderDeviceAdvisory={setSenderDeviceAdvisoryTarget}
          onUpdateMemberRole={(roomId, targetUserId, powerLevel) => {
            runInBackground(updateRoomMemberRole(roomId, targetUserId, powerLevel));
          }}
          onRecoverySecretPresenceChange={setRecoverySecretFilled}
          onReply={(roomId, eventId) => {
            runInBackground(setComposerReplyTarget(roomId, eventId));
          }}
          onResultSelect={selectSearchResult}
          onSubmitRecovery={(event) => runInBackground(submitRecovery(event))}
          onThreadComposerDocumentChange={(roomId, rootEventId, document) => {
            updateThreadComposerDraft(roomId, rootEventId, document);
          }}
          threadComposerDraftImeKey={threadComposerDraftImeKey}
          threadComposerDocumentOverride={threadComposerDocumentOverride}
          onDismissThreadAssistantDraft={() => {
            if (activeThreadTarget) void dismissAssistantDraftMarker(activeThreadTarget);
          }}
          threadComposerNotice={
            composerNotice &&
            activeThreadTarget &&
            noticeMatchesThreadComposer(
              composerNotice.key,
              activeThreadTarget.room_id,
              activeThreadTarget.root_event_id,
              currentComposerAccount?.userId ?? ""
            )
              ? composerNotice.message
              : null
          }
          onThreadMentionQueryChange={(roomId, surface, query) => {
            if (query !== null) {
              runInBackground(api.queryMentionCandidates(roomId, surface, query));
            }
          }}
          onThreadAttachFiles={(roomId, rootEventId, files) => {
            runInBackground(stageThreadUploadFiles(roomId, rootEventId, files));
          }}
          onThreadClearUploadStaging={(roomId, rootEventId) => {
            runInBackground(clearThreadUploadStaging(roomId, rootEventId));
          }}
          onThreadUpdateStagedUploadCaption={(roomId, rootEventId, stagedId, document) =>
            updateThreadStagedUploadCaption(roomId, rootEventId, stagedId, document)
          }
          onThreadSelectStagedUploadOutput={(roomId, rootEventId, stagedId, selection) => {
            runInBackground(selectThreadStagedUploadOutput(roomId, rootEventId, stagedId, selection));
          }}
          onThreadSendStagedAttachments={(roomId, rootEventId) => {
            runInBackground(sendThreadStagedAttachments(roomId, rootEventId));
          }}
          onThreadLoadStagedUploadPreview={loadThreadStagedUploadPreview}
          onThreadRetryStagedUploadPreparation={(roomId, rootEventId, stagedId) => {
            runInBackground(retryThreadStagedUploadPreparation(roomId, rootEventId, stagedId));
          }}
          onThreadUseOriginalStagedUpload={(roomId, rootEventId, stagedId) => {
            runInBackground(useOriginalThreadStagedUpload(roomId, rootEventId, stagedId));
          }}
          onThreadScheduleSend={(roomId, rootEventId, sendAtMs, document) => {
            runInBackground(scheduleThreadSend(roomId, rootEventId, sendAtMs, document));
          }}
          onThreadReplySend={(roomId, rootEventId, document) => {
            runInBackground(sendThreadReply(roomId, rootEventId, document));
          }}
          onThreadComposerReply={(roomId, rootEventId, eventId) => {
            runInBackground(setThreadComposerReplyTarget(roomId, rootEventId, eventId));
          }}
          onThreadComposerCancelReply={(roomId, rootEventId) => {
            runInBackground(cancelThreadComposerReply(roomId, rootEventId));
          }}
          onTimelineDiagnosticLogEntry={appendDiagnosticLog}
          onResolveComposerKeyAction={resolveComposerKeyAction}
          onAcceptVerification={(flowId) => {
            runInBackground(acceptVerification(flowId));
          }}
          onBootstrapCrossSigning={() => {
            runInBackground(bootstrapCrossSigning());
          }}
          onCancelVerification={(flowId) => {
            runInBackground(cancelVerification(flowId));
          }}
          onConfirmSasVerification={(flowId) => {
            runInBackground(confirmSasVerification(flowId));
          }}
          onChooseRoomKeyExportDestination={chooseRoomKeyExportDestination}
          onChooseRoomKeyImportSource={chooseRoomKeyImportSource}
          onExportRoomKeys={(destinationPath, passphrase) => {
            runInBackground(exportRoomKeys(destinationPath, passphrase));
          }}
          onImportRoomKeys={(sourcePath, passphrase) => {
            runInBackground(importRoomKeys(sourcePath, passphrase));
          }}
          onBootstrapSecureBackup={(passphrase, intent) => {
            runInBackground(bootstrapSecureBackup(passphrase, intent));
          }}
          onChangeSecureBackupPassphrase={(oldSecret, newPassphrase) => {
            runInBackground(changeSecureBackupPassphrase(oldSecret, newPassphrase));
          }}
          onSaveSecureBackupRecoveryKey={saveSecureBackupRecoveryKey}
          onConfirmSecureBackupRecoveryKeySaved={(revealRequestId) => {
            runInBackground(confirmSecureBackupRecoveryKeySaved(revealRequestId));
          }}
          onEnableKeyBackup={() => {
            runInBackground(enableKeyBackup());
          }}
          onResetIdentity={() => {
            runInBackground(resetIdentity());
          }}
          onCancelIdentityReset={(flowId) => {
            runInBackground(cancelIdentityReset(flowId));
          }}
          onSubmitIdentityResetOAuth={(flowId) => {
            runInBackground(submitIdentityResetOAuth(flowId));
          }}
          onSubmitIdentityResetPassword={(flowId, password) => {
            runInBackground(submitIdentityResetPassword(flowId, password));
          }}
          onSetAvatar={(file) => {
            runInBackground(setAvatar(file));
          }}
          onSetDisplayName={(displayName) => {
            runInBackground(setDisplayName(displayName));
          }}
          onUpdateSettings={(patch) => {
            const promise = updateSettings(patch);
            void promise.catch(() => undefined);
            return promise;
          }}
          notificationPermission={notificationPermission}
          onSetRoomUrlPreviewOverride={(roomId, enabled) => {
            runInBackground(setRoomUrlPreviewOverride(roomId, enabled));
          }}
          onLoadAccountManagementCapabilities={() => {
            runInBackground(loadAccountManagementCapabilities());
          }}
          onChangePassword={(newPassword) => {
            runInBackground(changePassword(newPassword));
          }}
          onSignOutOtherSessions={(deviceIds, password) => {
            runInBackground(signOutOtherSessions(deviceIds, password));
          }}
          onDeactivateAccount={(eraseData, password) => {
            runInBackground(deactivateAccount(eraseData, password));
          }}
          onSubmitAccountManagementUia={(flowId, password) => {
            runInBackground(submitAccountManagementUia(flowId, password));
          }}
          accountNotificationActions={accountNotificationActions}
          notificationDeliveryActions={notificationDeliveryActions}
          contactSecurityActions={contactSecurityActions}
          onUpdateRoomSetting={(roomId, change) => {
            runInBackground(updateRoomSetting(roomId, change));
          }}
          roomAccessPreview={roomAccessPreview}
          roomHistoryPreview={roomHistoryPreview}
          onSetRoomAccessDraft={(command) => {
            runInBackground(api.setRoomAccessDraft(command).then(() => undefined));
          }}
          roomInfoReveal={roomInfoReveal}
          onRoomInfoRevealHandled={() => setRoomInfoReveal(null)}
          onUpdateSpaceJoinRule={(spaceId, joinRule) => updateRoomSetting(spaceId, { joinRule })}
          onUpdateSpaceTopic={(spaceId, topic) => updateRoomSetting(spaceId, { topic })}
          onSetSpaceChildSuggested={(spaceId, childRoomId, suggested) => {
            // The saving/failed state is Rust's; the command returns at admission.
            runInBackground(settleCommand(api.setSpaceChildSuggested(spaceId, childRoomId, suggested)));
          }}
          onIgnoreUser={(userId) => {
            runInBackground(ignoreUser(userId));
          }}
          onUnignoreUser={(userId) => {
            runInBackground(unignoreUser(userId));
          }}
          onReportUser={(userId) => {
            openReportDialog({ kind: "user", userId });
          }}
          onStartCrawlRoom={(roomId) => {
            runInBackground(startRoomCrawl(roomId));
          }}
          onStopCrawlRoom={(roomId) => {
            runInBackground(stopRoomCrawl(roomId));
          }}
          onRebuildSearchIndex={() => {
            runInBackground(rebuildSearchIndex());
          }}
          onDisplayDensityChange={setDisplayDensity}
          onSetSpaceLocalOverride={updateSpaceLocalOverride}
          spaceLocalOverrides={spaceLocalOverrides}
        />
      </div>
      {contextMenu ? (
        <ContextMenuSurface
          items={contextMenu.items}
          x={contextMenu.x}
          y={contextMenu.y}
          onAction={runContextMenuAction}
          onClose={() => setContextMenu(null)}
        />
      ) : null}
      {snapshot.state.domain.directory.preview.kind !== "closed" ? (
        <DirectoryPreviewDialog
          isBusy={isBusy || snapshot.state.domain.directory.join.kind === "joining"}
          preview={snapshot.state.domain.directory.preview}
          onCancel={() => {
            runInBackground(dismissDirectoryPreview());
          }}
          onConfirm={() => {
            runInBackground(confirmDirectoryJoin());
          }}
        />
      ) : null}
      {createDialog ? (
        <CreateEntityDialog
          isBusy={isBusy || snapshot.state.ui.basic_operation.kind !== "idle"}
          kind={createDialog}
          roomOptions={displayedCreateRoomOptions}
          addressPreview={createRoomAddressPreview}
          targetSpaceName={activeSpace ? activeSpaceName : null}
          addressConflict={
            createRoomAliasCollision?.localpart === displayedCreateRoomOptions.aliasLocalpart
              ? createRoomAliasCollision
              : null
          }
          addressAvailability={shownRoomAddressAvailability}
          onUseSuggestedAddress={(localpart) => setCreateRoomManualAlias(localpart)}
          onOpenAddressHelp={(url) => runInBackground(openExternalHttpUrl(url))}
          value={createDraftName}
          onCancel={closeCreateDialog}
          roomAccessDraft={createRoomAccessDraft}
          createAccessPreview={createRoomAccessPreview}
          createAccessSessionId={createAccessSessionId}
          joinedSpaces={createRoomJoinedSpaces}
          onSetRoomAccessDraft={(command) => {
            runInBackground(api.setRoomAccessDraft(command).then(() => undefined));
          }}
          onRoomOptionsChange={(options) => {
            if (options.aliasLocalpart !== displayedCreateRoomOptions.aliasLocalpart) {
              setCreateRoomManualAlias(options.aliasLocalpart);
            }
            setCreateRoomDraftOptions(options);
          }}
          onSubmit={() => {
            runInBackground(submitCreateDialog());
          }}
          onValueChange={setCreateDraftName}
        />
      ) : null}
      {addExistingRoomSpaceId && snapshot.sidebar.space_add_rooms?.space_id === addExistingRoomSpaceId ? (
        <AddExistingRoomDialog
          model={snapshot.sidebar.space_add_rooms}
          spaceLabelsByRoomId={roomSpaceLabelsByRoomId(
            snapshot.state.domain.rooms,
            snapshot.state.domain.spaces
          )}
          spaceName={
            snapshot.sidebar.space_rail.find((space) => space.space_id === addExistingRoomSpaceId)
              ?.display_name ?? ""
          }
          busy={
            snapshot.state.ui.basic_operation.kind !== "idle" &&
            snapshot.state.ui.basic_operation.kind !== "linkingSpaceChild"
          }
          onAdd={(roomId) => addExistingRoomToSpace(addExistingRoomSpaceId, roomId)}
          onClose={() => setAddExistingRoomSpaceId(null)}
        />
      ) : null}
      {createdRoomLinkFailure ? (
        <ModalDialog
          title={t("spaceAddRooms.createdLinkFailedTitle")}
          className="confirmation-modal"
          onClose={() => setCreatedRoomLinkFailure(null)}
        >
          <div className="confirmation-content">
            <p role="alert">
              {!createdRoomLinkFailure.roomName
                ? createdRoomLinkFailure.reason === "forbidden"
                  ? t("spaceAddRooms.createdLinkFailedForbiddenUnnamed", {
                      spaceName: createdRoomLinkFailure.spaceName
                    })
                  : t("spaceAddRooms.createdLinkFailedUnnamed", {
                      spaceName: createdRoomLinkFailure.spaceName,
                      reason: operationFailureLabel(createdRoomLinkFailure.reason)
                    })
                : createdRoomLinkFailure.reason === "forbidden"
                ? t("spaceAddRooms.createdLinkFailedForbidden", {
                    roomName: createdRoomLinkFailure.roomName,
                    spaceName: createdRoomLinkFailure.spaceName
                  })
                : t("spaceAddRooms.createdLinkFailed", {
                    roomName: createdRoomLinkFailure.roomName,
                    spaceName: createdRoomLinkFailure.spaceName,
                    reason: operationFailureLabel(createdRoomLinkFailure.reason)
                  })}
            </p>
            <div className="dialog-actions">
              <button type="button" className="dialog-button" onClick={() => setCreatedRoomLinkFailure(null)}>
                {t("action.done")}
              </button>
              <button
                type="button"
                className="dialog-button is-primary"
                onClick={() => {
                  const spaceId = createdRoomLinkFailure.spaceId;
                  setCreatedRoomLinkFailure(null);
                  setAddExistingRoomSpaceId(spaceId);
                }}
              >
                {t("spaceAddRooms.action")}
              </button>
            </div>
          </div>
        </ModalDialog>
      ) : null}
      {directMessageConfirmation ? (
        <StartDirectMessageDialog
          name={directMessageConfirmation.name}
          userId={directMessageConfirmation.userId}
          isBusy={directMessageConfirmBusy}
          onCancel={() => setDirectMessageConfirmation(null)}
          onConfirm={() => {
            runInBackground(confirmDirectMessage());
          }}
        />
      ) : null}
      {senderDeviceAdvisoryTarget ? (
        <SenderDeviceAdvisoryDialog
          senderDisplayLabel={senderDeviceAdvisoryTarget.senderDisplayLabel}
          onClose={() => setSenderDeviceAdvisoryTarget(null)}
          onOpenUserInfo={() => {
            runInBackground(
              openRoomUserProfile(
                senderDeviceAdvisoryTarget.roomId,
                senderDeviceAdvisoryTarget.userId
              )
            );
          }}
          onSendAdvisory={(text, createIfMissing) =>
            startAdvisoryDirectMessage(senderDeviceAdvisoryTarget.userId, text, createIfMissing)
          }
        />
      ) : null}
      {newDmDialogOpen ? (
        <UserIdDialog
          isBusy={isBusy}
          inputLabel={t("dialog.matrixUserId")}
          submitLabel={t("dialog.startDm")}
          title={t("dialog.newDmTitle")}
          value={newDmDraftUserId}
          onCancel={closeNewDmDialog}
          onSubmit={() => {
            runInBackground(submitNewDmDialog());
          }}
          onValueChange={setNewDmDraftUserId}
        />
      ) : null}
      {inviteUserDialog && inviteUserDialogVisible ? (
        <InviteTargetsDialog
          isBusy={isBusy}
          query={inviteUserDraftQuery}
          title={inviteUserDialog.title}
          workflow={snapshot?.state.domain.invite_workflow ?? DEFAULT_INVITE_WORKFLOW}
          onCancel={() => {
            runInBackground(closeInviteUserDialog());
          }}
          onOpenRecovery={() => {
            runInBackground(openRecoveryFromInvite());
          }}
          onQueryChange={(value) => {
            runInBackground(updateInviteUserQuery(value));
          }}
          onRemoveTarget={(userId) => {
            runInBackground(removeInviteTarget(userId));
          }}
          onOpenRoomInfo={() => {
            runInBackground(openRoomInfoFromInvite());
          }}
          onScopeChange={(scope) => {
            runInBackground(selectInviteScope(scope));
          }}
          onSelectCandidate={(userId) => {
            runInBackground(selectInviteTarget(userId));
          }}
          onSubmit={() => {
            runInBackground(submitInviteUserDialog());
          }}
        />
      ) : null}
      {reportDialog ? (
        <ReportReasonDialog
          reason={reportReasonDraft}
          title={t("dialog.reportReasonTitle")}
          onCancel={closeReportDialog}
          onReasonChange={setReportReasonDraft}
          onSubmit={submitReportDialog}
        />
      ) : null}
      {resetLocalDataConfirmOpen ? (
        <ResetLocalDataConfirmationDialog
          isBusy={snapshot.state.domain.local_encryption.kind === "resetting"}
          onCancel={() => setResetLocalDataConfirmOpen(false)}
          onConfirm={() => {
            runInBackground(resetLocalData());
          }}
        />
      ) : null}
      {pendingRoomLeave ? (
        <ResetLocalDataConfirmationDialog
          isBusy={roomLeaveInFlight}
          title={t(
            pendingRoomLeave.isDm ? "room.leaveConfirmTitleDm" : "room.leaveConfirmTitle",
            { name: roomLeaveDisplayName(pendingRoomLeave.roomId) }
          )}
          copy={t(
            pendingRoomLeave.isDm ? "room.leaveConfirmCopyDm" : "room.leaveConfirmCopy",
            { name: roomLeaveDisplayName(pendingRoomLeave.roomId) }
          )}
          confirmLabel={t(
            pendingRoomLeave.isDm ? "room.leaveConfirmActionDm" : "room.leaveConfirmAction"
          )}
          onCancel={() => setPendingRoomLeave(null)}
          onConfirm={() => {
            runInBackground(leavePendingRoom());
          }}
        />
      ) : null}
      {(() => {
        // Issue #1410: the one-time suggested-rooms offer is Rust state; it
        // outlives the Space selection, so it is rendered at the App level.
        const offer = snapshot.state.domain.space_children.suggested_offer;
        if (!offer || offer.kind === "none") {
          return null;
        }
        const offerSpaceName =
          snapshot.sidebar.space_rail.find((space) => space.space_id === offer.space_id)
            ?.display_name ?? offer.space_id;
        return (
          <SuggestedRoomsDialog
            key={offer.space_id}
            offer={offer}
            spaceName={offerSpaceName}
            onJoinAll={() => {
              runInBackground(settleCommand(api.joinSuggestedSpaceRooms(offer.space_id)));
            }}
            onDismiss={() => {
              runInBackground(settleCommand(api.dismissSuggestedSpaceRooms(offer.space_id)));
            }}
          />
        );
      })()}
      {(() => {
        // #1505: the own-session check's popup, naming the account it is about.
        const trust = snapshot.state.domain.e2ee_trust;
        const alert = trust.unverified_own_sessions_alert;
        const session = currentSavedSession(snapshot);
        if (!alert || !session) {
          return null;
        }
        const dismiss = () =>
          runInBackground(settleCommand(api.dismissUnverifiedOwnSessionsAlert()));
        return (
          <UnverifiedOwnSessionsDialog
            account={snapshot.state.domain.profile.own.display_name?.trim() || session.user_id}
            userId={session.user_id}
            homeserver={session.homeserver}
            alert={alert}
            devices={trust.devices}
            signOutRoute={ownSessionsSignOutRoute(
              toExternalHttpUrl(snapshot.state.domain.account_management_url) !== null,
              snapshot.state.domain.account_management_capabilities.sign_out_other_sessions.kind
            )}
            onLater={dismiss}
            onReview={() => {
              dismiss();
              openAccountSettings("sessions");
            }}
          />
        );
      })()}
      {pendingSpaceLeave ? (() => {
        const railItem = snapshot.sidebar.space_rail.find(
          (space) => space.space_id === pendingSpaceLeave.spaceId
        );
        if (!railItem) {
          return null;
        }
        return (
          <LeaveSpaceDialog
            key={pendingSpaceLeave.spaceId}
            spaceName={railItem.display_name}
            candidates={railItem.leave_candidates ?? []}
            isBusy={spaceLeaveInFlight}
            onCancel={() => setPendingSpaceLeave(null)}
            onConfirm={(childRoomIds) => {
              runInBackground(leavePendingSpace(childRoomIds));
            }}
          />
        );
      })() : null}
      {diagnosticsOpen ? (
        <DiagnosticDialog
          report={diagnosticSample ? diagnosticReportFor(snapshot, diagnosticSample) : null}
          onClose={closeDiagnostics}
          onSaveReport={isTauriRuntime() ? saveDiagnosticsReport : undefined}
        />
      ) : null}
      </div>
    </ImagePacksRuntimeContext.Provider>
    </ComposerPreviewRendererContext.Provider>
    </MarkdownDocumentDiffOpenerContext.Provider>
    </MarkdownDocumentOpenerContext.Provider>
    </TimelineStoreContext.Provider>
    </ActiveLocaleContext.Provider>
  );
}

// Preserve App.tsx's original public export surface; these components now live in
// dedicated modules under ./components.
export { Composer } from "./components/composer";
export { ContextualRightPanel } from "./components/rightPanel";
export { PersistentAccountShell, TopBar, WorkspaceRail } from "./components/Shell";
export { ResetLocalDataConfirmationDialog } from "./components/dialogs";
export {
  SessionVerificationGate,
  type SessionVerificationGateOperations
} from "./components/SessionVerificationGate";
