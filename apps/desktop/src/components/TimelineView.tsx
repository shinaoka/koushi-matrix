import { trackScroller } from "../domain/scrollerDiagnostics";
import { webviewRecreateBoot } from "../backend/tauri/webviewRecreatePort";
import { viewportRestorePathFromReentry } from "../domain/webviewRecreate";
import { observeSettledReplyEnds } from "./timeline/settledReplyVisibility";
import { useAppStore } from "../domain/appStore";
import { canRetrySend, isUnsentForDisplay } from "./timeline/sendStateNeeds";
import { NativeModal } from "./ModalDialog";
import {
TimelineItemRow,
aliasTargetIsActive,
type OpenSenderDeviceAdvisory,
type TimelineAliasTarget,
type TimelineRowActionHandlers,
type TimelineThreadAttention
} from "./timeline/TimelineItemRow";
import type { ReactionSenderProfile } from "./timeline/ReactionSenders";
import type { TimelineTransport } from "./timeline/TimelineTransport";
import { useTimelineEventSubscription } from "./timeline/useTimelineEventSubscription";
import {
  ProjectionSnapshotBoundary,
  projectionStructureChanged,
  stableProjectionAnchorRowIds,
  timelineProjectionSignature,
  type TimelineProjectionSnapshot
} from "./timeline/TimelineProjectionBoundary";
export {
  clearTimelineViewportSessionMemoryForTests,
  setTimelineViewportSessionAnchorForTests
} from "./timeline/TimelineViewportAnchors";
import {
  beginHoverScroll,
  endHoverScroll,
  getHoverIntentSnapshot,
  subscribeHoverIntent
} from "./hoverIntent";
import {
  isScrolledToBottom,
  scrollContainerToBottom,
  SCROLL_EDGE_TOLERANCE_PX,
  timelineBackfillThreshold,
  timelineKeyShouldReleaseViewportIntent
} from "./timeline/TimelineViewportObservation";
export { timelineBackfillThresholdForTests } from "./timeline/TimelineViewportObservation";
import {
  canonicalTimelineContainsActivityEventId,
  captureAnchor,
  captureRoomScrollAnchor,
  centerTimelineRow,
  findTimelineEventNode,
  measureAnchorDelta,
  partitionHeightChangesByAnchor,
  wholePixelScrollTop,
  roomScrollAnchorSignature,
  roomScrollAnchorStableSignature,
  restoreRoomScrollAnchor,
  timelineRowFullyInsideViewport,
  timelineRowInsideViewport,
  timelineSessionAnchorAgeBucket,
  timelineViewportSessionMemory,
  type HeightChangesByAnchor,
  type ScrollAnchor,
  type TimelineSessionAnchorAgeBucket
} from "./timeline/TimelineViewportAnchors";
import {
  emitTimelineEventDiagnosticLog,
  latestEventBackedItemId,
  paginationStateDiagnosticLabel,
  timelineBackfillCompletionReason,
  timelineDiffsContainOwnOutgoingItem,
  timelineDiffsContainReset,
  timelineKindDiagnosticLabel,
  timelineRowsArePurePrepend
} from "./timeline/TimelineEventProjection";
export { timelineRowsArePurePrependForTests } from "./timeline/TimelineEventProjection";
import { displaySourceRevision } from "../domain/displayDemand";
import {
  allocateDisplayDemandPane,
  DisplayDemandViewClient
} from "./timeline/displayDemandClient";
import { VisibleRequests } from "./timeline/visibleRequests";
import {
  collectDisplaySlots,
  displayRowIdentity,
  pruneRevealedSpoilers,
  recordRevealedSpoiler,
  type ScopedRevealedSpoilers,
  type SpoilerRevealRegion
} from "./timeline/displayDemandSlots";
import {
  buildTimelineHeightModel, calculateTimelineVirtualRange,
  EMPTY_TIMELINE_RANGE, FOCUSED_TARGET_PLACEMENT_ATTEMPTS,
  freezeEstimatedItemHeight,
  timelineIndexAtOffset,
  timelineItemHeightAtIndex,
  timelineLiveEdgeScrollTop, timelineRangeIncludingIndex, TIMELINE_ESTIMATED_ITEM_HEIGHT_PX,
  timelineVisibleItemRange, virtualRangeEquals,
  type TimelineHeightModel, type TimelineScheduledFrame,
  type TimelineViewportMetrics, type TimelineViewportModel, type TimelineVirtualRangeState, type TimelineVirtualWindow
} from "./timeline/TimelineViewportVirtualization";
import {
  createTimelineViewportScheduler,
  type TimelineViewportScheduler
} from "./timeline/TimelineViewportScheduler";
import { timelineViewportFactsFromModel } from "./timeline/TimelineViewportRows";
import { createTimelineViewportTransactionController, VIEWPORT_ANCHOR_TOLERANCE_PX } from "./timeline/TimelineViewportTransaction";
export { TimelineItemRow };
export type { OpenSenderDeviceAdvisory, TimelineRowActionHandlers, TimelineThreadAttention };
export type { TimelineTransport } from "./timeline/TimelineTransport";

/**
 * TimelineView: the event-driven timeline message list.
 *
 * Pure transport client of koushi-core: renders ONLY from the
 * timeline store fed by `koushi-desktop://event` CoreEvent payloads — never
 * from AppState timeline fields (Async rule 4).
 *
 * Viewport/Scrollback contract (docs/architecture/overview.md):
 *  - Before a prepend (backward-pagination) batch affects the viewport, an
 *    anchor is captured: first fully-or-partially visible stable item id plus
 *    its pixel offset from the scroll container top.
 *  - The diff is applied to React state; after React commits, the anchor is
 *    restored in a layout effect by adjusting scrollTop so the anchor item
 *    sits at the same pixel offset.
 *  - The next automatic backfill request is blocked until that restoration
 *    has completed.
 *  - EndReached (per-direction PaginationStateChanged) stops automatic
 *    backward pagination; Paginating drives the spinner.
 *
 * Transport abstraction: the component takes a `TimelineTransport` so the
 * same code runs against real Tauri IPC, the browser fixture preview, and
 * the headless test harness (mock IPC).
 */

import {
ArrowDown,
RefreshCw,
Trash2
} from "lucide-react";
import {
memo,
useCallback,
useEffect,
useLayoutEffect,
useMemo,
useRef,
useState,
type Dispatch,
type FormEvent,
type KeyboardEvent,
type PointerEvent as ReactPointerEvent,
type SetStateAction,
type WheelEvent as ReactWheelEvent
} from "react";
import { flushSync } from "react-dom";

import {
  peopleFacingLabel,
  type MentionCandidate,
  type OpenContextMenu
} from "../app/uiShared";
import type { DiagnosticLogEntry } from "../domain/diagnostics";
import { useActiveLocaleKey } from "../i18n/activeLocaleContext";
import { t } from "../i18n/messages";

import type {
MediaTransferProgress,
CoreEventPayload,
ReceiptSourceRef,
TimelineBottomArrival,
ReplyQuote,
TimelineItem,
TimelineKey,
TimelineMessageSource,
TimelineReadStateSync
} from "../domain/coreEvents";
import {
timelineItemDomId,
timelineKeyEquals,
timelineKeyIdentity,
timelineKeyRoomId
} from "../domain/coreEvents";
import type { TimelineForwardDestination } from "../domain/projectionTypes";
import {
clearsExternalTransitionFence,
evaluateTimelineBackfill,
externalTransitionAutoRetryDelayMs,
shouldRequestTimelineForwardFill,
type TimelineBackfillDemand,
type TimelineBackfillEvaluationTrigger
} from "../domain/timelineBackfillPolicy";
import {
  TimelineRowHeightCache,
  noteTimelineFontsLoaded,
  rowHeightsSettledAbove,
  rowHeightsUnpublished
} from "./timeline/TimelineRowHeightCache";
import {
  insertTimelineGapItems,
  projectNoticeGroups,
  projectTimelineDisplayRows,
  type TimelineDisplayRow
} from "../domain/timelineDisplayProjection";
import {
createInitialTimelineScrollDiagnostics,
recordTimelineScrollCommit,
recordTimelineScrollFrame,
recordTimelineScrollHeightCommit,
recordTimelineScrollMeasurementFlush,
recordTimelineScrollRangeCommit,
recordTimelineScrollWrite,
type TimelineScrollDiagnostics,
type TimelineScrollWriteReason,
type TimelineViewportIntentKind
} from "../domain/timelineScrollDiagnostics";

/** Scroll writes that place the viewport somewhere the client chose (#872). */
const CLIENT_PLACEMENT_SCROLL_WRITES: ReadonlySet<TimelineScrollWriteReason> = new Set([
  "liveEdge",
  "jumpToEvent",
  "jumpToBottom",
  "roomRestore",
  "editReveal"
]);
/** Gap kept between an inline edit form's actions and the viewport bottom. */
const EDIT_REVEAL_MARGIN_PX = 8;
import {
applyGlobalResync,
applyRoomKeyRequestStateChanged,
applyTimelineEvent,
batchContainsBackfillProjection,
batchContainsPrepend,
classifyTimelineItemsUpdatedApplication,
createTimelineStore,
getItems,
getKeyState,
getMediaUploadProgress,
getFocusedLiveTailEventId,
getPaginationState,
timelineStoreKeyId,
timelineStoreLookupDiagnosticMessage,
type TimelineStoreState
} from "../domain/timelineStore";
import {
recordTimelineEventReceived,
recordTimelineInitialItems,
recordTimelineKeyMismatch,
recordTimelineResync
} from "../domain/timelineTransportStats";
import type {
  DisplayDensity,
  LiveReadReceipt,
  LiveSignalsState,
  MentionSurface,
  ResolveComposerKeyAction,
RoomLatestEventSummary,
TimelineContinuityState,
TimelineMediaDownloadState,
TimelineMediaGalleryItem,
TimelineMediaKind,
TimelineScrollAnchor,
TextRange,
UserProfile
} from "../domain/types";
import { ImeSafeForm,ImeTextField } from "./ImeTextControl";
import {
receiptDisplayName
} from "./timeline/ReceiptReaders";
import {
  MediaViewer,
  imageViewerEntriesFromGallery,
  mediaViewerEntryFromGallery,
  type MediaViewerActions,
  type MediaViewerEntry
} from "./mediaViewer";
import { TimelineMediaAttachment } from "./timeline/TimelineMedia";
import { PdfViewerHost } from "./timeline/PdfViewerContext";
import { useTimelineStoreContext } from "./timelineStoreContext";
import {
  replyQuoteHasThumbnail,
  replyQuoteMediaLabel
} from "./timeline/ReplyQuoteThumbnail";
import {
  timelineAvatarDiagnostics,
  timelineRenderedAvatarDiagnostics,
  type TimelineDiagnostics
} from "./timeline/TimelineDiagnostics";
export type { TimelineDiagnostics };
export { MessageMeta } from "./timeline/MessageMeta";
export { timelineMediaDisplayBoxForTests } from "./timeline/TimelineMedia";
export { receiptDisplayName };

import {
renderTimelineMessageText,
type OpenMatrixTargetHandler
} from "./timeline/TimelineMessageBody";
import { MessageSourceDialog } from "./timeline/MessageSourceDialog";
import { useTimelineRowTransportActions } from "./timeline/useTimelineRowTransportActions";
import { TouchpadScrollResampler, nestedScrollerTakesWheel } from "./timeline/touchpadScrollResampler";
export { MessageSourceDialog };
export { renderTimelineMessageText };
export type { OpenMatrixTargetHandler };

export type { TimelineForwardDestination } from "../domain/projectionTypes";

/**
 * Returns an authoritative display event ID from a room summary.
 *
 * The SDK summary describes the latest Matrix event, not the final projected
 * timeline row. A relation target therefore cannot prove that its target is
 * the display tail, so relation summaries remain unknown until the backend
 * exposes that fact directly.
 */
export function roomLatestDisplayEventId(
  summary: RoomLatestEventSummary | null | undefined
): string | null {
  if (!summary || summary.is_redacted) {
    return null;
  }
  if (summary.relation_type || summary.thread_root_event_id) {
    return null;
  }
  return summary.event_id || null;
}

export type ReturnToLiveHandler = () => void | Promise<void>;

/** Keep UI event handlers from leaking rejected async navigation callbacks. */
export function invokeReturnToLiveSafely(handler: ReturnToLiveHandler): void {
  void Promise.resolve()
    .then(() => handler())
    .catch(() => undefined);
}

type TimelineBackfillRequestEpoch = {
  id: number;
  timelineKeyHash: string;
  demand: TimelineBackfillDemand;
  paginatingReceived: boolean;
  projectionObserved: boolean;
  terminalReceived: boolean;
};

type TimelineBackfillRetryFence =
  | "external_transition"
  | "gap_repair_release";

/** #1473: bounded automatic retries of an `external_transition` fence. */
type TimelineBackfillFenceAutoRetry = {
  attemptsUsed: number;
  timer: ReturnType<typeof setTimeout> | null;
};

function cancelBackfillFenceAutoRetry(
  state: TimelineBackfillFenceAutoRetry,
  resetAttempts: boolean
): void {
  if (state.timer !== null) {
    clearTimeout(state.timer);
    state.timer = null;
  }
  if (resetAttempts) {
    state.attemptsUsed = 0;
  }
}

function armBackfillFenceAutoRetry(
  state: TimelineBackfillFenceAutoRetry,
  onElapsed: () => void
): void {
  if (state.timer !== null) {
    return;
  }
  const delayMs = externalTransitionAutoRetryDelayMs(state.attemptsUsed);
  if (delayMs === null) {
    return;
  }
  state.timer = setTimeout(() => {
    state.timer = null;
    state.attemptsUsed += 1;
    onElapsed();
  }, delayMs);
}

type PendingTimelineBackfillEvaluation = {
  trigger: TimelineBackfillEvaluationTrigger;
  genuineUserScroll: boolean;
};

type TimelineBackfillMetrics = {
  scrollTop: number;
  scrollHeight: number;
  clientHeight: number;
  projectedContentHeight: number;
  threshold: number;
  maxScrollTop: number;
};

// #1892: TimelineItemRow is memoized, so every default and empty value handed
// to a row must keep its identity across renders. A fresh `[]` or `{}` per
// render would re-render every mounted row on any shell-level update.
// These are shared and must never be mutated.
const EMPTY_STRINGS: string[] = [];
const NO_EXPANDED_NOTICE_GROUPS: ReadonlySet<string> = new Set();
const EMPTY_TEXT_RANGES: TextRange[] = [];
const EMPTY_REVEALED_SPOILERS: ReadonlyMap<string, ScopedRevealedSpoilers> = new Map();
const EMPTY_RECEIPTS: LiveReadReceipt[] = [];
const EMPTY_DISPLAY_IDS: ReadonlySet<string> = new Set();
const EMPTY_PROFILE_USERS: Record<string, UserProfile> = {};
const EMPTY_FORWARD_DESTINATIONS: readonly TimelineForwardDestination[] = [];
const EMPTY_SEARCH_HIGHLIGHTS: Record<string, { snippet: string; ranges: TextRange[] }> = {};
const EMPTY_MEDIA_DOWNLOADS: Record<string, TimelineMediaDownloadState> = {};
const EMPTY_REPLY_QUOTE_THUMBNAILS: Record<string, TimelineMediaDownloadState> = {};
const EMPTY_MENTION_CANDIDATES: MentionCandidate[] = [];
/** #2111: label and avatar identity, so a stable map keeps memoized rows stable. */
function shallowEqualReactionSenders(
  left: Readonly<Record<string, ReactionSenderProfile>>,
  right: Readonly<Record<string, ReactionSenderProfile>>
): boolean {
  const leftKeys = Object.keys(left);
  if (leftKeys.length !== Object.keys(right).length) {
    return false;
  }
  return leftKeys.every((key) => {
    const other = right[key];
    return (
      other !== undefined && left[key].label === other.label && left[key].avatar === other.avatar
    );
  });
}

const ignoreOpenThread: NonNullable<TimelineRowActionHandlers["onOpenThread"]> = () => undefined;
const TIMELINE_SCROLL_IDLE_FLUSH_MS = 100;
const TIMELINE_SCROLL_MAX_DEFER_MS = 500;
/**
 * #1892: a scroll-observed room anchor is sent to the core only once the
 * scroll has been quiet this long. Each update is a core command whose
 * snapshot re-renders the shell, so one per scroll frame capped scrolling far
 * below the display rate.
 */
const TIMELINE_SCROLL_ANCHOR_SETTLE_MS = 250;
const ignoreComposerKeyAction: ResolveComposerKeyAction = async () => "noop";

/** #1810: a quoted image opens in the viewer at its quoted media kind. */
function quotedMediaKind(media: ReplyQuote["media"]): TimelineMediaKind {
  switch (media?.kind) {
    case "video":
      return "Video";
    case "file":
      return "File";
    case "audio":
      return "Audio";
    default:
      return "Image";
  }
}

type ViewportIntent = { kind: "free-scroll" } | { kind: "live-edge" };

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

export type TimelineDiagnosticLogEntry = DiagnosticLogEntry;

/** #2605: transport retries for a viewer's media handle (0.5 s, 1 s, 2 s). */
const MEDIA_HANDLE_OPEN_RETRIES = 3;
const MEDIA_HANDLE_OPEN_RETRY_BASE_MS = 500;

export const TimelineView = memo(function TimelineView({
  timelineKey,
  accountTabId,
  roomId,
  presentationContext = "room",
  transport,
  onReply,
  onOpenMatrixTarget,
  onOpenReplyQuote,
  onOpenSenderProfile,
  onStartDirectMessage,
  senderDeviceAdvisoryUserIds,
  onOpenSenderDeviceAdvisory,
  onOpenThread = ignoreOpenThread,
  resolveComposerKeyAction = ignoreComposerKeyAction,
  liveSignals,
  profileUsers = EMPTY_PROFILE_USERS,
  ownAvatar,
  pinnedEventIds = EMPTY_STRINGS,
  savedEventIds = EMPTY_STRINGS,
  forwardDestinations = EMPTY_FORWARD_DESTINATIONS,
  onSetLocalUserAlias,
  onOpenContextMenu,
  currentUserId,
  ignoredUserIds = EMPTY_STRINGS,
  suppressPaginationUi = false,
  automaticBackfillEligible = true,
  initialTargetEventId = null,
  inPlaceTarget = null,
  isAnchored = false,
  onReturnToLive,
  liveLatestEventId = null,
  codeBlockWrap = true,
  recentEmojis = EMPTY_STRINGS,
  onRecentEmojisChange,
  mathModeEnabled = true,
  onMathModeChange,
  canWrite = true,
  searchHighlightsByEventId = EMPTY_SEARCH_HIGHLIGHTS,
  composerQuote,
  onComposerGrant,
  displayMedia = EMPTY_MEDIA_DOWNLOADS,
  mediaDownloads = EMPTY_MEDIA_DOWNLOADS,
  mediaGallery = [],
  onLoadOlderMedia,
  replyQuoteThumbnails = EMPTY_REPLY_QUOTE_THUMBNAILS,
  continuity = { kind: "unknown" },
  roomScrollAnchor: _persistedRoomScrollAnchor = null,
  density = "default",
  enableAvatarThumbnailDownloads = true,
  onRequestAvatarThumbnail,
  onDiagnosticsChange,
  onScrollDiagnosticsChange,
  onDiagnosticLogEntry,
  touchpadScrollResampling = false,
  timelineStore,
  setTimelineStore,
  viewportScheduler: injectedViewportScheduler,
  listRefCallback,
  onRegisterJumpToLatest,
  onRegisterOpenGalleryItem,
  editMentionCandidates = EMPTY_MENTION_CANDIDATES,
  editMentionCandidatesLoading = false,
  onMentionQueryChange,
  onRequestHistoryKeys,
  historyKeyRecovery
}: {
  timelineKey: TimelineKey;
  onRequestHistoryKeys?: (roomId: string, forceAll?: boolean) => void;
  historyKeyRecovery?: import("../domain/types").HistoryKeyRecoveryState;
  accountTabId?: string;
  roomId: string;
  presentationContext?: "room" | "thread" | "focused";
  transport: TimelineTransport;
  onReply: TimelineRowActionHandlers["onReply"];
  onOpenMatrixTarget?: TimelineRowActionHandlers["onOpenMatrixTarget"];
  /** #1592: opens the message a reply quote previews. */
  onOpenReplyQuote?: TimelineRowActionHandlers["onOpenReplyQuote"];
  onOpenSenderProfile?: TimelineRowActionHandlers["onOpenSenderProfile"];
  onStartDirectMessage?: (userId: string, displayLabel: string) => void;
  /** #1494: `sender_device_advisories.rooms[roomId]`, rendered as-is. */
  senderDeviceAdvisoryUserIds?: readonly string[];
  onOpenSenderDeviceAdvisory?: OpenSenderDeviceAdvisory;
  onOpenThread?: TimelineRowActionHandlers["onOpenThread"];
  resolveComposerKeyAction?: ResolveComposerKeyAction;
  liveSignals?: LiveSignalsState;
  profileUsers?: Record<string, UserProfile>;
  ownAvatar?: UserProfile["avatar"];
  pinnedEventIds?: readonly string[];
  savedEventIds?: readonly string[];
  forwardDestinations?: readonly TimelineForwardDestination[];
  onSetLocalUserAlias?: TimelineRowActionHandlers["onSetLocalUserAlias"];
  onOpenContextMenu?: OpenContextMenu;
  currentUserId?: string;
  ignoredUserIds?: string[];
  suppressPaginationUi?: boolean;
  automaticBackfillEligible?: boolean;
  /** Event ID to center once a thread timeline has materialized its rows. */
  initialTargetEventId?: string | null;
  /**
   * #1981: Rust's in-place event-navigation target for the live room view: the
   * content event of a row this view already shows. Scrolled into view and
   * emphasized once per `generation`.
   */
  inPlaceTarget?: { eventId: string; generation: number } | null;
  // #161: main pane is anchored to a jump-to-date event; the live-edge control
  // returns to the live timeline instead of scrolling within the focused window.
  isAnchored?: boolean;
  onReturnToLive?: ReturnToLiveHandler;
  liveLatestEventId?: string | null;
  codeBlockWrap?: boolean;
  recentEmojis?: string[];
  onRecentEmojisChange?: (emojis: string[]) => void | Promise<void>;
  /**
   * Composer math mode reaches the inline message edit so an edit formats its
   * replacement body the way the main composer would. Leaving it unset made
   * the edit form show math mode ON and ignore the setting.
   */
  mathModeEnabled?: boolean;
  onMathModeChange?: (enabled: boolean) => void | Promise<void>;
  /** #1748: Rust's send admission; false hides message write affordances. */
  canWrite?: boolean;
  searchHighlightsByEventId?: Record<string, { snippet: string; ranges: TextRange[] }>;
  composerQuote?: ReplyQuote | null;
  onComposerGrant?: (id: string | null) => void;
  displayMedia?: Record<string, TimelineMediaDownloadState>;
  mediaDownloads?: Record<string, TimelineMediaDownloadState>;
  /**
   * #1810: the room media sequence (`ui.timeline.media_gallery`). The image
   * viewer resolves the opened image's previous/next against it, so React never
   * invents an order. Absent when the mount has no room sequence (thread panes,
   * tests), which leaves the viewer in the single-image mode of #163.
   */
  mediaGallery?: readonly TimelineMediaGalleryItem[];
  /** #1969: pages the room media browser on the viewer's near-oldest trigger;
   * only set while pagination is idle, so a failed page waits for an explicit
   * Retry (#1971). */
  onLoadOlderMedia?: () => void;
  replyQuoteThumbnails?: Record<string, TimelineMediaDownloadState>;
  continuity?: TimelineContinuityState;
  roomScrollAnchor?: TimelineScrollAnchor | null;
  density?: DisplayDensity;
  /** Tests may disable avatar thumbnail demand discovery to isolate unrelated behavior. */
  enableAvatarThumbnailDownloads?: boolean;
  /** Core-owned visible avatar demand callback shared with sidebar/member surfaces. */
  onRequestAvatarThumbnail?: (mxcUri: string) => void | Promise<void | (() => void)>;
  onDiagnosticsChange?: (diagnostics: TimelineDiagnostics) => void;
  onScrollDiagnosticsChange?: (diagnostics: TimelineScrollDiagnostics) => void;
  onDiagnosticLogEntry?: (entry: TimelineDiagnosticLogEntry) => void;
  /**
   * Linux WebKitGTK only: resample touchpad wheel input onto frames, scaled
   * and with a fling, as Chromium does (see `touchpadScrollResampler.ts`).
   */
  touchpadScrollResampling?: boolean;
  /**
   * Optional App-level timeline store. When supplied, the view renders from
   * this store and leaves reducer application to the owner. It still listens for
   * view-local side-effect events such as source dialogs and anchor completion.
   */
  timelineStore?: TimelineStoreState;
  /**
   * Updater for the optional App-level store. Must be supplied together with
   * `timelineStore` by tests that explicitly own reducer application.
   */
  setTimelineStore?: Dispatch<SetStateAction<TimelineStoreState>>;
  /**
   * Test-only scheduler injection. Production views create their own scheduler.
   */
  viewportScheduler?: TimelineViewportScheduler;
  /**
   * Optional callback receiving the timeline list element so parent chrome can
   * inspect the committed list node without owning viewport semantics.
   */
  listRefCallback?: (element: HTMLDivElement | null) => void;
  /**
   * Optional callback registering the TimelineView-owned live-edge jump action
   * for parent chrome controls.
   */
  onRegisterJumpToLatest?: (handler: (() => void) | null) => void;
  /**
   * #2317: registers the opener the room media gallery calls for a clicked
   * tile, so the gallery opens each attachment through the timeline's own
   * viewer and card (one dispatch path) instead of a viewer of its own.
   */
  onRegisterOpenGalleryItem?: (handler: ((item: TimelineMediaGalleryItem) => void) | null) => void;
  /** Thread attention counters for the root row in the currently selected room. */
  threadAttention?: TimelineThreadAttention | null;
  editMentionCandidates?: MentionCandidate[];
  editMentionCandidatesLoading?: boolean;
  onMentionQueryChange?: (
    roomId: string,
    surface: MentionSurface,
    query: string | null
  ) => void;
}) {
  // #1557: re-render this memoised view when the catalog locale changes.
  useActiveLocaleKey();
  // Persisted restart anchors are intentionally ignored for restoration:
  // first entry after app startup goes to live edge, while in-session room
  // switches use timelineViewportSessionMemory. persistViewportAnchor still
  // writes these anchors for diagnostics and future cross-restart design work.
  void _persistedRoomScrollAnchor;
  const timelineStoreContext = useTimelineStoreContext();
  const viewportSchedulerRef = useRef<TimelineViewportScheduler | null>(null);
  if (viewportSchedulerRef.current === null) {
    viewportSchedulerRef.current =
      injectedViewportScheduler ?? createTimelineViewportScheduler();
  }
  const timelineViewportScheduler = viewportSchedulerRef.current;
  const viewportSchedulerLifecycleRef = useRef(0);
  useEffect(() => {
    const lifecycle = ++viewportSchedulerLifecycleRef.current;
    return () => {
      Promise.resolve().then(() => {
        if (viewportSchedulerLifecycleRef.current === lifecycle) {
          timelineViewportScheduler.dispose();
        }
      });
    };
  }, [timelineViewportScheduler]);
  const [localStore, localSetStore] = useState<TimelineStoreState>(createTimelineStore);
  const store = timelineStore ?? timelineStoreContext?.store ?? localStore;
  const renderedStoreRef = useRef(store);
  useLayoutEffect(() => { renderedStoreRef.current = store; }, [store]);
  const setStore = setTimelineStore ?? timelineStoreContext?.setStore ?? localSetStore;
  const isAppLevelStore = timelineStore !== undefined || timelineStoreContext !== null;
  const [messageSource, setMessageSource] = useState<TimelineMessageSource | null>(null);
  // #2136: the docked unsent bar's measured footprint (its height plus the gap
  // to the scroller's bottom edge), kept as an in-flow spacer at the end of the
  // list so the newest row can scroll clear of the overlay.
  const [unsentBarClearance, setUnsentBarClearance] = useState(0);
  const unsentBarRef = useRef<HTMLDivElement | null>(null);
  const [mediaViewer, setMediaViewer] = useState<{
    /** The image the viewer shows, by identity: the sequence stays the DTO's. */
    eventId: string;
    /** The opened image itself, for one outside the room sequence (#163). */
    single: MediaViewerEntry;
  } | null>(null);
  const [pendingQuotedMediaViewer, setPendingQuotedMediaViewer] = useState<ReplyQuote | null>(null);
  const [viewportAtBottom, setViewportAtBottom] = useState(false);
  const [aliasTarget, setAliasTarget] = useState<TimelineAliasTarget | null>(null);
  const [aliasDraft, setAliasDraft] = useState("");
  const viewportMetricsRef = useRef<TimelineViewportMetrics>({
    scrollTop: 0,
    clientHeight: 0,
    listOffsetTop: 0
  });
  const [virtualRange, setVirtualRange] =
    useState<TimelineVirtualRangeState>(EMPTY_TIMELINE_RANGE);
  const virtualRangeModelRef = useRef<ReturnType<typeof buildTimelineHeightModel> | null>(null);
  const virtualRangeRowsRef = useRef<readonly TimelineDisplayRow[] | null>(null);
  const [projectionSettlementRevision, setProjectionSettlementRevision] = useState(0);
  const virtualRangeRef = useRef<TimelineVirtualRangeState>(EMPTY_TIMELINE_RANGE);
  // #2545: the rows of the measured viewport for the committed range, with a
  // visible (non-zero) height. Display media demand derives from these rows
  // only, never from the resident projection or the mounted overscan. A
  // hidden pane or a zero-height viewport has none.
  const [measuredVisibleIds, setMeasuredVisibleIds] =
    useState<ReadonlySet<string>>(EMPTY_DISPLAY_IDS);
  const measuredVisibleIdsRef = useRef<ReadonlySet<string>>(EMPTY_DISPLAY_IDS);
  const zeroMeasuredRowIdsRef = useRef<ReadonlySet<string>>(new Set());
  const pendingScrollFrameRef = useRef<TimelineScheduledFrame | null>(null);
  const rangeModelEpochRef = useRef(0);
  /**
   * #1890 §2.3: frozen from the first measurements of an open, and reset only
   * when the timeline key changes (the same place the measurement cache is
   * cleared). See `freezeEstimatedItemHeight`.
   */
  const [frozenEstimate, setFrozenEstimate] = useState<{
    timelineKeyHash: string;
    height: number;
  } | null>(null);
  const frozenEstimateRef = useRef<typeof frozenEstimate>(null);
  frozenEstimateRef.current = frozenEstimate;
  const [measuredHeightVersion, setMeasuredHeightVersion] = useState(0);
  const [viewportTransactionRevision, setViewportTransactionRevision] = useState(0);
  const containerRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const element = containerRef.current;
    return element ? trackScroller(element) : undefined;
  }, []);
  const listRef = useRef<HTMLDivElement>(null);
  const rowHeightCacheRef = useRef<TimelineRowHeightCache | null>(null);
  if (rowHeightCacheRef.current === null) {
    rowHeightCacheRef.current = new TimelineRowHeightCache();
  }
  const rowHeights = rowHeightCacheRef.current;
  /**
   * #1890: what the height model may read. The cache keeps measurements for rows
   * that are no longer mounted, but only a commit (the flush, or the idle mount
   * pass) publishes them here and bumps `measuredHeightVersion`, so a measurement
   * recorded mid-scroll cannot move the layout outside the anchor transaction.
   */
  const committedHeightsRef = useRef<ReadonlyMap<string, number>>(new Map());
  const committedVisibleRowsRef = useRef<{
    timelineKeyHash: string;
    generation: number;
    rows: readonly TimelineDisplayRow[];
  } | null>(null);
  const viewportDiagnosticCallbackRef = useRef(onDiagnosticLogEntry);
  viewportDiagnosticCallbackRef.current = onDiagnosticLogEntry;
  const viewportTransactionRef = useRef(createTimelineViewportTransactionController((message) => {
    viewportDiagnosticCallbackRef.current?.({ timestampMs: Date.now(), source: "timeline.viewport_transaction", message });
  }));
  const viewportSettlementFrameRef = useRef<TimelineScheduledFrame | null>(null);
  // The gate is presentation-only DOM state, not React product state: writing
  // it directly keeps a scrolling timeline from re-rendering every row and
  // every tooltip on each gesture start/stop.
  useLayoutEffect(() => {
    const container = containerRef.current;
    if (!container) {
      return undefined;
    }
    const sync = () => {
      const { pointerMovedSinceScroll, scrolling } = getHoverIntentSnapshot();
      if (scrolling) {
        container.setAttribute("data-scroll-active", "true");
      } else {
        container.removeAttribute("data-scroll-active");
      }
      if (!scrolling && pointerMovedSinceScroll) {
        container.setAttribute("data-hover-armed", "true");
      } else {
        container.removeAttribute("data-hover-armed");
      }
    };
    sync();
    return subscribeHoverIntent(sync);
  }, []);
  const viewportSettlementAttemptRef = useRef<(() => void) | null>(null);
  const viewerGalleryEntries = useMemo(
    () => imageViewerEntriesFromGallery(mediaGallery),
    [mediaGallery]
  );
  const openMediaViewer = useCallback(
    (entry: MediaViewerEntry) => {
      // #1810: the opened image is located in the room sequence by `event_id`.
      // An image outside it (quoted media, a lagging gallery projection, or a
      // mount with no sequence) opens alone with navigation hidden (#163).
      setMediaViewer({ eventId: entry.eventId, single: entry });
    },
    []
  );
  // The navigable sequence is read from the gallery on every render, so an
  // image the projection adds or drops while the viewer is open is honoured.
  const mediaViewerEntries = useMemo(() => {
    if (!mediaViewer) {
      return [];
    }
    return viewerGalleryEntries.some((entry) => entry.eventId === mediaViewer.eventId)
      ? viewerGalleryEntries
      : [mediaViewer.single];
  }, [mediaViewer, viewerGalleryEntries]);
  const mediaViewerIndex = mediaViewer
    ? Math.max(
        0,
        mediaViewerEntries.findIndex((entry) => entry.eventId === mediaViewer.eventId)
      )
    : 0;
  const [launchedGalleryItem, setLaunchedGalleryItem] =
    useState<TimelineMediaGalleryItem | null>(null);
  const launchedGalleryDocumentSource = useMemo(
    () =>
      launchedGalleryItem
        ? { roomId, eventId: launchedGalleryItem.event_id }
        : undefined,
    [launchedGalleryItem, roomId]
  );
  const openGalleryItem = useCallback(
    (item: TimelineMediaGalleryItem) => {
      if (item.media.kind === "Image" || item.media.kind === "Sticker") {
        openMediaViewer(mediaViewerEntryFromGallery(item));
      } else {
        setLaunchedGalleryItem(item);
      }
    },
    [openMediaViewer]
  );
  useEffect(() => {
    onRegisterOpenGalleryItem?.(openGalleryItem);
    return () => onRegisterOpenGalleryItem?.(null);
  }, [onRegisterOpenGalleryItem, openGalleryItem]);
  // NativeModal owns focus restoration, including when the opener scrolls away.
  const closeMediaViewer = useCallback(() => setMediaViewer(null), []);
  const quotedMediaViewerEntry = useCallback(
    (quote: ReplyQuote, state: TimelineMediaDownloadState): MediaViewerEntry | null => {
      if (state.kind !== "ready") {
        return null;
      }
      return {
        eventId: quote.event_id,
        filename: quote.body_preview ?? replyQuoteMediaLabel(quote.media) ?? "image",
        kind: quotedMediaKind(quote.media),
        size: null,
        width: state.width,
        height: state.height,
        mimetype: state.mime_type,
        encrypted: false,
        saveName: null
      };
    },
    []
  );
  const openQuotedMedia = useCallback(
    (quote: ReplyQuote) => {
      const entry = quotedMediaViewerEntry(
        quote,
        mediaDownloads[quote.event_id] ?? { kind: "notRequested" }
      );
      if (entry) {
        openMediaViewer(entry);
        return;
      }
      setPendingQuotedMediaViewer(quote);
      // media-boundary: explicit user open of a quoted media item (viewer consumer).
      void transport.downloadMedia(roomId, quote.event_id, timelineKey).catch(() => {
        setPendingQuotedMediaViewer(null);
      });
    },
    [mediaDownloads, openMediaViewer, quotedMediaViewerEntry, roomId, timelineKey, transport]
  );
  useEffect(() => {
    if (!pendingQuotedMediaViewer) {
      return;
    }
    const entry = quotedMediaViewerEntry(
      pendingQuotedMediaViewer,
      mediaDownloads[pendingQuotedMediaViewer.event_id] ?? { kind: "notRequested" }
    );
    if (entry) {
      setPendingQuotedMediaViewer(null);
      openMediaViewer(entry);
    }
  }, [mediaDownloads, openMediaViewer, pendingQuotedMediaViewer, quotedMediaViewerEntry]);
  /** True while the live-room scroll anchor is being restored. */
  const roomScrollAnchorRestorePendingRef = useRef(false);
  /**
   * True while a programmatic jump (jump-to-event/bottom) owns the viewport.
   * A jump centers/targets a specific row and runs its own follow-up
   * re-centering across measurement frames, so free-scroll resize anchoring
   * must stand down until the user scrolls and takes control again. Otherwise
   * the two corrections fight and the jump target drifts.
   */
  const jumpViewportControlRef = useRef(false);
  /** Suppresses capture while programmatic scroll adjustments are running. */
  const suppressScrollAnchorCaptureRef = useRef(false);
  /** #1001: the event whose open inline edit form is kept in view, until the
   * reader scrolls or the form closes. */
  const editRevealRef = useRef<string | null>(null);
  const [editingRowIds, setEditingRowIds] = useState<ReadonlySet<string>>(() => new Set());
  const onEditFormOpenChange = useCallback((eventId: string, open: boolean) => {
    if (open) editRevealRef.current = eventId;
    else if (editRevealRef.current === eventId) editRevealRef.current = null;
    setEditingRowIds((prev) => {
      if (open ? prev.has(eventId) : !prev.has(eventId)) return prev;
      const next = new Set(prev);
      if (open) next.add(eventId);
      else next.delete(eventId);
      return next;
    });
  }, []);

  const lastPersistedViewportAnchorSignatureRef = useRef<string | null>(null);
  /** #1892: the newest scroll-observed anchor, waiting for the scroll to settle. */
  const pendingScrollAnchorRef = useRef<{
    transport: TimelineTransport;
    roomId: string;
    anchor: TimelineScrollAnchor;
  } | null>(null);
  const scrollAnchorSettleTimerRef = useRef<number | null>(null);
  const restoredRoomScrollAnchorSignatureRef = useRef<string | null>(null);
  const anchorAsyncGenerationRef = useRef(0);
  /** Tracks whether the current key already got its first live-edge scroll. */
  const initialLiveEdgeScrollAppliedRef = useRef<string | null>(null);
  /** Tracks whether the current focused key already centered its target row. */
  const focusedTargetRestoreAppliedRef = useRef<string | null>(null);
  const focusedTargetPlacementAttemptsRef = useRef(0);
  /** #1981: the in-place navigation generation already scrolled into view. */
  const inPlaceTargetAppliedRef = useRef<number | null>(null);
  /** #1981: bounded placement attempts for the current in-place generation. */
  const inPlaceTargetAttemptsRef = useRef({ generation: -1, attempts: 0 });
  /** #1987: the height model the in-place settle last verified its row against. */
  const inPlaceTargetSettledModelRef = useRef<ReturnType<typeof buildTimelineHeightModel> | null>(
    null
  );
  const initialThreadTargetRestoreAppliedRef = useRef<string | null>(null);
  /** Deduplicates privacy-safe focused-target restoration diagnostics. */
  const lastFocusedTargetRestoreDiagnosticRef = useRef<string | null>(null);
  /** Keeps the live edge pinned when measured virtual heights change. */
  const stickToBottomAfterMeasurementRef = useRef(false);
  /** Viewport intent that survives timeline re-renders until user scroll input changes it. */
  const viewportIntentRef = useRef<ViewportIntent>({ kind: "free-scroll" });
  const scrollActivityRef = useRef<"idle" | "active">("idle");
  const scrollIdleTimerRef = useRef<number | null>(null);
  const scrollMaxDeferTimerRef = useRef<number | null>(null);
  // #1890: a measured height is recorded in the cache as soon as it is read; only
  // the height-model commit (the version bump) waits for the scroll to settle. This
  // counts the recorded heights the model has not been rebuilt for yet.
  const pendingMeasurementCountRef = useRef(0);
  const measurementEpochRef = useRef(0);
  const visibleRowsRef = useRef<readonly TimelineDisplayRow[]>([]);
  /**
   * #1890 item 5: the model the current render's spacers were written from.
   * Assigned next to `visibleRowsRef`, so the pair always describes one render,
   * and kept in a ref so the capture and observation callbacks (which run
   * outside render) can answer "which rows are on screen" without a DOM scan.
   */
  const heightModelRef = useRef<TimelineHeightModel>({
    fallbackHeight: TIMELINE_ESTIMATED_ITEM_HEIGHT_PX,
    offsets: [0],
    totalHeight: 0
  });
  /**
   * #1890 item 5: the geometry a rect-free viewport read needs, as refs so the
   * scroll callbacks can ask outside render: the rows and model the committed
   * window was built from (whose indices the mounted rows follow), and the
   * metrics the last frame read. Asking costs no layout at all.
   */
  const viewportModel = useCallback(
    (): TimelineViewportModel => ({
      rows: virtualRangeRowsRef.current ?? visibleRowsRef.current,
      model: virtualRangeModelRef.current ?? heightModelRef.current,
      metrics: viewportMetricsRef.current
    }),
    []
  );
  const visibleRowsByIdRef = useRef<Map<string, TimelineDisplayRow>>(new Map());
  const mountedItemDomIdsRef = useRef<Set<string>>(new Set());
  /** Set by wheel/touch/keyboard/scrollbar intent; consumed by the next scroll event. */
  const userScrollInputPendingRef = useRef(false);
  const touchpadResamplerRef = useRef<TouchpadScrollResampler | null>(null);
  /**
   * #872: how the viewport reached its current position. A pane the client
   * scrolled itself — the thread open-time snap and its measured follow-up — is
   * not the reader reading, so the read state may not take it as one. Starts at
   * "user": content the client never had to scroll is on screen as rendered.
   */
  const bottomArrivalRef = useRef<TimelineBottomArrival>("user");
  const pendingScrollFrameUserInputRef = useRef(false);
  /** Coalesces ResizeObserver-driven live-edge corrections. */
  const viewportIntentResizeFrameRef = useRef<TimelineScheduledFrame | null>(null);
  const scrollFollowUpFramesRef = useRef<Set<TimelineScheduledFrame>>(new Set());
  /** Accepted backward-pagination command awaiting a terminal timeline event. */
  const backfillRequestEpochRef = useRef<TimelineBackfillRequestEpoch | null>(null);
  /** A rejected request must wait for the transition that releases its owner. */
  const backfillRetryFenceRef = useRef<TimelineBackfillRetryFence | null>(null);
  const backfillFenceAutoRetryRef = useRef<TimelineBackfillFenceAutoRetry>({
    attemptsUsed: 0,
    timer: null
  });
  const nextBackfillRequestEpochRef = useRef(1);
  const pendingBackfillEvaluationRef = useRef<PendingTimelineBackfillEvaluation | null>(null);
  const evaluateAndMaybeRequestBackfillRef = useRef<
    (trigger: TimelineBackfillEvaluationTrigger, genuineUserScroll?: boolean) => void
  >(() => undefined);
  const lastBackfillEvaluationDiagnosticSignatureRef = useRef<string | null>(null);
  const lastViewportObservationRef = useRef<string | null>(null);
  // #1892: one viewport observation per frame. Scroll events and layout effects
  // can ask many times inside one frame; the visible range is read and sent once.
  const pendingViewportObservationFrameRef = useRef<TimelineScheduledFrame | null>(null);
  const runViewportObservationRef = useRef<((settledReplyIds?: string[]) => boolean | undefined) | null>(null);
  const flushViewportObservationRef = useRef<(() => void) | null>(null);
  const requestViewportObservationRef = useRef<(() => void) | null>(null);
  const autoReturnToLiveIdentityRef = useRef<string | null>(null);
  const autoReturnToLiveKeyRef = useRef<string | null>(null);
  const [previewRequests] = useState(() => new VisibleRequests());
  const [quoteRequests] = useState(() => new VisibleRequests());
  const initialItemsSeenForTimelineKeyRef = useRef<string | null>(null);
  const lastDiagnosticsEmissionRef = useRef<{
    callback: (diagnostics: TimelineDiagnostics) => void;
    signature: string;
  } | null>(null);
  const lastStoreLookupDiagnosticRef = useRef<string | null>(null);
  const lastThreadCommitDiagnosticRef = useRef<string | null>(null);
  const scrollDiagnosticsRef = useRef<TimelineScrollDiagnostics>(
    createInitialTimelineScrollDiagnostics()
  );
  const onScrollDiagnosticsChangeRef = useRef(onScrollDiagnosticsChange);
  onScrollDiagnosticsChangeRef.current = onScrollDiagnosticsChange;
  const profileUsersRef = useRef(profileUsers);
  profileUsersRef.current = profileUsers;
  const timelineKeyRef = useRef(timelineKey);
  timelineKeyRef.current = timelineKey;
  const timelineKeyHash = timelineStoreKeyId(timelineKey);
  // Keyed, not just reset: the mount pass that freezes runs before the effects
  // that clear the previous room's value, so a value from another key must not
  // build this room's model.
  const frozenEstimateForThisKey =
    frozenEstimate?.timelineKeyHash === timelineKeyHash ? frozenEstimate.height : null;
  const virtualItemHeight = frozenEstimateForThisKey ?? TIMELINE_ESTIMATED_ITEM_HEIGHT_PX;
  const timelineKeyHashRef = useRef(timelineKeyHash);
  useLayoutEffect(() => { timelineKeyHashRef.current = timelineKeyHash; }, [timelineKeyHash]);
  const sessionRoomScrollAnchorRef = useRef<TimelineScrollAnchor | null>(null);
  const initialRoomScrollAnchorPresentRef = useRef<boolean | null>(null);
  const roomReentrySessionModeRef = useRef<"none" | "live_edge" | "anchor">("none");
  const roomReentryAnchorAgeRef = useRef<TimelineSessionAnchorAgeBucket>("none");
  const roomReentryDiagnosticKeyRef = useRef<string | null>(null);
  const roomTimelineRoomId = "Room" in timelineKey.kind ? timelineKey.kind.Room.room_id : null;
  const viewportTimelineRoomId =
    "Room" in timelineKey.kind
      ? timelineKey.kind.Room.room_id
      : "Thread" in timelineKey.kind
        ? timelineKey.kind.Thread.room_id
        : null;
  const viewportThreadRootEventId =
    "Thread" in timelineKey.kind ? timelineKey.kind.Thread.root_event_id : null;
  const focusedTimelineTargetEventId =
    "Focused" in timelineKey.kind ? timelineKey.kind.Focused.event_id : null;
  // The event this view exists to show: a Focused navigation target, or the
  // pinned reply a thread pane was opened on.
  const pinnedTargetEventId =
    focusedTimelineTargetEventId ??
    (presentationContext === "thread" ? initialTargetEventId : null);
  // #1981: only a live room view shows the rows Core matched by content id.
  const inPlaceTargetEventId =
    roomTimelineRoomId !== null && presentationContext === "room"
      ? (inPlaceTarget?.eventId ?? null)
      : null;
  const inPlaceTargetGeneration =
    inPlaceTargetEventId !== null ? (inPlaceTarget?.generation ?? null) : null;
  const items = getItems(store, timelineKey);
  const navigationSnapshot = store.keys.get(timelineKeyHash)?.navigation ?? null;
  const displayWindow = navigationSnapshot?.display_window ?? null;
  const roomSignals = liveSignals?.rooms[roomId] ?? null;
  const unreadMarkerEventId = navigationSnapshot?.first_unread_display_event_id ?? null;
  const readMarkerDisplayEventId =
    navigationSnapshot?.read_marker_display_event_id ??
    navigationSnapshot?.read_marker_event_id ??
    ("Thread" in timelineKey.kind ? null : roomSignals?.fully_read_event_id) ??
    null;
  // Physical bottom can be the end of a historical window, not the live edge.
  // Refs also fence delayed callbacks that captured the previous navigation DTO.
  const returnToLivePendingRef = useRef<{ key: string } | null>(null);
  const windowReachesLiveEndRef = useRef(true);
  // #1668: a focused timeline reaches the live end only when Rust reports
  // forward EndReached; before that its loaded bottom is anchored history.
  const forwardState = getPaginationState(store, timelineKey, "Forward");
  // #1676: Core's live-tail report; a Focused key returns to live only on it.
  const focusedLiveTailEventId = getFocusedLiveTailEventId(store, timelineKey);
  windowReachesLiveEndRef.current =
    displayWindow?.reaches_live_end ??
    (focusedTimelineTargetEventId === null || forwardState === "EndReached");
  /** Key hash of the accepted forward page awaiting its terminal state. */
  const forwardFillRequestKeyRef = useRef<string | null>(null);
  useLayoutEffect(() => { returnToLivePendingRef.current = null; }, [timelineKeyHash]);

  // Issue #460: immediate acknowledgment on the user's "Request keys and
  // retry" click: a toast + a local pending marker, until Rust publishes a
  // terminal request state via the timeline DTO. Presentation-only.
  const [keyRequestToast, setKeyRequestToast] = useState<string | null>(null);
  const [pendingKeyRequests, setPendingKeyRequests] = useState<Set<string>>(new Set());
  // Account switch: the same room/event may open under a different account
  // (the pane component is keyed by room/anchor, not account). Rust-owned
  // request state is per-actor, so the previous account's local optimistic
  // marker must not suppress the new account's legitimate request. The epoch
  // also fences delayed rejections across A->B->A navigation (same key hash).
  const previousTimelineKeyHashRef = useRef<string | null>(null);
  const keyRequestEpochRef = useRef(0);
  useEffect(() => {
    if (
      previousTimelineKeyHashRef.current !== null &&
      previousTimelineKeyHashRef.current !== timelineKeyHash
    ) {
      setPendingKeyRequests(new Set());
      setKeyRequestToast(null);
      keyRequestEpochRef.current += 1;
    }
    previousTimelineKeyHashRef.current = timelineKeyHash;
  }, [timelineKeyHash]);
  useEffect(() => {
    if (!keyRequestToast) {
      return undefined;
    }
    const timer = setTimeout(() => setKeyRequestToast(null), 4000);
    return () => clearTimeout(timer);
  }, [keyRequestToast]);
  // Clear the local pending marker only on a terminal Rust outcome or a
  // rejection: while Rust reports sent/automatic/still_waiting the request is
  // still pending, so repeat clicks must stay suppressed (no duplicate
  // commands while pending). The Rust-published waiting copy renders from the
  // DTO regardless of the local marker.
  const KEY_REQUEST_TERMINAL_STAGES = [
    "withheld",
    "decryption_recovered",
    "send_failed"
  ];
  useEffect(() => {
    if (pendingKeyRequests.size === 0) {
      return;
    }
    const settled = new Set<string>();
    for (const key of pendingKeyRequests) {
      for (const item of items) {
        if (`event:${timelineItemDomId(item.id)}` !== key) {
          continue;
        }
        if (
          item.request_state &&
          KEY_REQUEST_TERMINAL_STAGES.includes(item.request_state.stage)
        ) {
          settled.add(key);
        }
      }
    }
    if (settled.size > 0) {
      const next = new Set(pendingKeyRequests);
      for (const key of settled) {
        next.delete(key);
      }
      setPendingKeyRequests(next);
    }
  }, [items, pendingKeyRequests]);
  // #1892: every row receives this map, and it is rebuilt whenever `items`
  // changes. Keep the previous object while its contents are equal, so a new
  // message or one row's diff does not re-render every memoized row.
  const reactionSendersRef = useRef<Readonly<Record<string, ReactionSenderProfile>>>({});
  // A reaction preview can omit its display label even when the sender is
  // already represented in this room's timeline. Keep a room-scoped fallback so
  // the chip's tooltip does not regress to "Unknown user" while profile data
  // catches up. #2111: the same map feeds the right-click list, which also wants
  // the person's avatar, so both surfaces read one identity per user.
  const reactionSendersByUserId = useMemo(() => {
    const senders: Record<string, ReactionSenderProfile> = {};
    for (const profile of Object.values(profileUsers)) {
      // A profile without a name still has an avatar, and the list draws one.
      senders[profile.user_id] = {
        label: profile.display_label?.trim() || null,
        avatar: profile.avatar
      };
    }
    for (const item of items) {
      const label = item.sender_label?.trim();
      if (item.sender && label && !senders[item.sender]) {
        senders[item.sender] = { label, avatar: null };
      }
    }
    const previous = reactionSendersRef.current;
    if (shallowEqualReactionSenders(previous, senders)) {
      return previous;
    }
    reactionSendersRef.current = senders;
    return senders;
  }, [items, profileUsers]);
  const timelineKeyState = getKeyState(store, timelineKey);
  const generation = timelineKeyState?.generation ?? 0;
  useLayoutEffect(() => () => {
    previewRequests.clear();
    quoteRequests.clear();
  }, [previewRequests, quoteRequests, timelineKeyHash, generation, timelineKeyState?.actorGeneration]);
  const receiptProjectionRequestId = timelineKeyState?.projectionRequestId ?? null;
  // #1892: one stable ReceiptSourceRef per event for the current projection,
  // so memoized rows keep their props across renders.
  const receiptProjectionConnectionId = receiptProjectionRequestId?.connection_id ?? null;
  const receiptProjectionSequence = receiptProjectionRequestId?.sequence ?? null;
  // Keyed by identity, not object: the parent may pass an equal key object per render.
  const receiptTimelineKeyIdentity = timelineKeyIdentity(timelineKey);
  const receiptTimelineKeyRef = useRef(timelineKey);
  receiptTimelineKeyRef.current = timelineKey;
  const receiptSourceForEvent = useMemo(() => {
    const cache = new Map<string, ReceiptSourceRef>();
    return (eventId: string | null): ReceiptSourceRef | undefined => {
      if (!eventId || receiptProjectionConnectionId === null || receiptProjectionSequence === null) {
        return undefined;
      }
      let source = cache.get(eventId);
      if (!source) {
        source = {
          key: receiptTimelineKeyRef.current,
          projection_request_id: {
            connection_id: String(receiptProjectionConnectionId),
            sequence: String(receiptProjectionSequence)
          },
          generation: String(generation),
          event_id: eventId
        };
        cache.set(eventId, source);
      }
      return source;
    };
  }, [receiptTimelineKeyIdentity, receiptProjectionConnectionId, receiptProjectionSequence, generation]);
  const timelineGenerationRef = useRef(generation);
  useLayoutEffect(() => { timelineGenerationRef.current = generation; }, [generation]);
  const stableAnchor = viewportTransactionRef.current.stableAnchor;
  const rememberStableAnchor = useCallback((anchor: ScrollAnchor | null, container: HTMLElement) => {
    viewportTransactionRef.current.rememberStableAnchor({
      key: timelineKeyHashRef.current, generation: timelineGenerationRef.current,
      anchor, scrollTop: container.scrollTop
    });
  }, []);
  const captureStableAnchor = useCallback((container: HTMLElement) => {
    const previous = stableAnchor();
    const fresh = captureAnchor(container, viewportModel());
    const residual = previous ? measureAnchorDelta(container, previous) ?? 0 : 0;
    rememberStableAnchor(fresh ? { ...fresh, offsetTop: fresh.offsetTop - residual } : null, container);
  }, [rememberStableAnchor, stableAnchor, viewportModel]);
  const emitDiagnosticLog = useCallback(
    (source: string, message: string) => {
      onDiagnosticLogEntry?.({
        timestampMs: Date.now(),
        source,
        message
      });
    },
    [onDiagnosticLogEntry]
  );
  useEffect(() => {
    if (!("Focused" in timelineKey.kind)) {
      return;
    }
    const message = timelineStoreLookupDiagnosticMessage(store, timelineKey);
    if (lastStoreLookupDiagnosticRef.current === message) {
      return;
    }
    lastStoreLookupDiagnosticRef.current = message;
    emitDiagnosticLog("timeline.store", message);
  }, [emitDiagnosticLog, store, timelineKey, timelineKeyHash]);
  useLayoutEffect(() => {
    if (!("Thread" in timelineKey.kind) || !timelineKeyState) {
      return;
    }
    const signature = [
      timelineKeyHash,
      timelineKeyState.actorGeneration,
      timelineKeyState.generation,
      timelineKeyState.lastAppliedBatchId ?? "none",
      items.length
    ].join(":");
    if (lastThreadCommitDiagnosticRef.current === signature) {
      return;
    }
    lastThreadCommitDiagnosticRef.current = signature;
    emitDiagnosticLog(
      "thread.timeline",
      `stage=committed actor=${timelineKeyState.actorGeneration} ` +
        `generation=${timelineKeyState.generation} ` +
        `batch=${timelineKeyState.lastAppliedBatchId ?? "none"} items=${items.length}`
    );
  }, [
    emitDiagnosticLog,
    items.length,
    timelineKey.kind,
    timelineKeyHash,
    timelineKeyState
  ]);
  const emitScrollDiagnostics = useCallback(() => {
    onScrollDiagnosticsChangeRef.current?.(scrollDiagnosticsRef.current);
  }, []);
  const updateScrollDiagnostics = useCallback(
    (update: (current: TimelineScrollDiagnostics) => TimelineScrollDiagnostics) => {
      scrollDiagnosticsRef.current = update(scrollDiagnosticsRef.current);
      emitScrollDiagnostics();
    },
    [emitScrollDiagnostics]
  );
  const cancelPendingScrollFrame = useCallback(() => {
    if (pendingScrollFrameRef.current !== null) {
      pendingScrollFrameRef.current.cancel();
      pendingScrollFrameRef.current = null;
    }
    pendingScrollFrameUserInputRef.current = false;
  }, []);
  const cancelScrollFollowUpFrames = useCallback(() => {
    for (const frame of scrollFollowUpFramesRef.current) {
      frame.cancel();
    }
    scrollFollowUpFramesRef.current.clear();
  }, []);
  const scheduleScrollFollowUpFrame = useCallback((callback: FrameRequestCallback) => {
    const frameRef: { current: TimelineScheduledFrame | null } = { current: null };
    let completed = false;
    const epoch = timelineViewportScheduler.currentEpoch();
    const frame = timelineViewportScheduler.schedule(epoch, (timestamp) => {
      completed = true;
      if (frameRef.current) {
        scrollFollowUpFramesRef.current.delete(frameRef.current);
      }
      callback(timestamp);
    });
    frameRef.current = frame;
    if (!completed) {
      scrollFollowUpFramesRef.current.add(frame);
    }
    return frame;
  }, [timelineViewportScheduler]);
  const advanceViewportEpoch = useCallback(() => {
    const epoch = timelineViewportScheduler.advance();
    timelineViewportScheduler.cancelBefore(epoch);
    cancelPendingScrollFrame();
    cancelScrollFollowUpFrames();
    // A coalesced observation belongs to the epoch it was asked in; the newest
    // range is asked for again in this handler by its own callers.
    pendingViewportObservationFrameRef.current = null;
    viewportIntentResizeFrameRef.current = null;
    viewportSettlementAttemptRef.current = null;
    if (viewportSettlementFrameRef.current !== null) {
      viewportSettlementFrameRef.current.cancel();
      viewportSettlementFrameRef.current = null;
    }
    return epoch;
  }, [cancelPendingScrollFrame, cancelScrollFollowUpFrames, timelineViewportScheduler]);
  const scheduleViewportFrame = useCallback(
    (
      callback: FrameRequestCallback,
      epoch = timelineViewportScheduler.currentEpoch()
    ) => timelineViewportScheduler.schedule(epoch, callback),
    [timelineViewportScheduler]
  );
  const clearMeasurementTimers = useCallback(() => {
    if (scrollIdleTimerRef.current !== null) {
      window.clearTimeout(scrollIdleTimerRef.current);
      scrollIdleTimerRef.current = null;
    }
    if (scrollMaxDeferTimerRef.current !== null) {
      window.clearTimeout(scrollMaxDeferTimerRef.current);
      scrollMaxDeferTimerRef.current = null;
    }
  }, []);
  const clearPendingMeasurementDiagnostics = useCallback(() => {
    if (scrollDiagnosticsRef.current.pendingMeasuredRows === 0) {
      return;
    }
    scrollDiagnosticsRef.current = {
      ...scrollDiagnosticsRef.current,
      pendingMeasuredRows: 0
    };
    emitScrollDiagnostics();
  }, [emitScrollDiagnostics]);
  const markScrollActivityIdle = useCallback(() => {
    scrollActivityRef.current = "idle";
    endHoverScroll();
  }, []);

  const resetActiveMeasurementDeferral = useCallback(
    (options: { clearMountedIds?: boolean } = {}) => {
      clearMeasurementTimers();
      markScrollActivityIdle();
      measurementEpochRef.current += 1;
      // #1890: recorded heights stay in the cache; a reset only drops the owed
      // commit marker, and the next pass publishes whatever the model has not seen
      // yet (see `residentHeightsUnpublished`).
      pendingMeasurementCountRef.current = 0;
      if (options.clearMountedIds) {
        mountedItemDomIdsRef.current = new Set();
      }
      clearPendingMeasurementDiagnostics();
    },
    [clearMeasurementTimers, clearPendingMeasurementDiagnostics, markScrollActivityIdle]
  );
  useLayoutEffect(() => {
    advanceViewportEpoch();
    resetActiveMeasurementDeferral({ clearMountedIds: true });
  }, [advanceViewportEpoch, generation, resetActiveMeasurementDeferral]);
  // #1890: a font that finishes loading changes every row's metrics, so heights
  // measured under the old ones are stale and get re-measured on their next mount.
  useEffect(() => {
    const fonts = "fonts" in document ? document.fonts : null;
    if (!fonts) {
      return;
    }
    const onLoadingDone = () => noteTimelineFontsLoaded();
    fonts.addEventListener("loadingdone", onLoadingDone);
    return () => fonts.removeEventListener("loadingdone", onLoadingDone);
  }, []);
  /**
   * How far the row list starts below the scroll container's content origin. The
   * list sits inside the container below its chrome, so `offsetTop` alone is only
   * this distance when the container is the list's own offset parent; its raw
   * value is otherwise measured from a higher ancestor (the app grid), which is
   * short by the container's own offset. The rect fallback covers a list whose
   * offset parent is unrelated, where neither static offset is comparable.
   */
  const listContentOffsetTop = useCallback((): number => {
    const container = containerRef.current;
    const list = listRef.current;
    if (!container || !list) {
      return 0;
    }
    if (list.offsetParent === container) {
      return list.offsetTop;
    }
    if (list.offsetParent === container.offsetParent) {
      return list.offsetTop - container.offsetTop;
    }
    return Math.round(
      list.getBoundingClientRect().top - container.getBoundingClientRect().top + container.scrollTop
    );
  }, []);
  const readViewportMetrics = useCallback((): TimelineViewportMetrics => {
    const container = containerRef.current;
    if (!container) {
      return viewportMetricsRef.current;
    }
    const next = {
      scrollTop: container.scrollTop,
      clientHeight: container.clientHeight,
      listOffsetTop: listContentOffsetTop()
    };
    viewportMetricsRef.current = next;
    return next;
  }, [listContentOffsetTop]);

  /** Send the anchor a settling scroll left behind, if any. Reads no layout. */
  const flushPendingScrollAnchor = useCallback(() => {
    if (scrollAnchorSettleTimerRef.current !== null) {
      window.clearTimeout(scrollAnchorSettleTimerRef.current);
      scrollAnchorSettleTimerRef.current = null;
    }
    const pending = pendingScrollAnchorRef.current;
    pendingScrollAnchorRef.current = null;
    if (!pending?.transport.updateScrollAnchor) return;
    void pending.transport.updateScrollAnchor(pending.roomId, pending.anchor).catch(() => undefined);
  }, []);
  // A room change or unmount sends what the reader last scrolled to, for the
  // room it was taken in; the stored anchor needs no DOM read at that point.
  // The viewport observation cannot be flushed from here: this is a passive
  // cleanup and React has already detached the container ref, so the last range
  // of a room the reader leaves inside one frame of its last scroll is not sent.
  useEffect(() => {
    flushPendingScrollAnchor();
    return flushPendingScrollAnchor;
  }, [flushPendingScrollAnchor, roomId]);

  const persistViewportAnchor = useCallback((options?: {
    allowSuppressed?: boolean;
    /** #1892: from a scroll event; send once the scroll settles. */
    deferUntilScrollSettles?: boolean;
  }): boolean => {
    if (!transport.updateScrollAnchor || roomTimelineRoomId !== roomId) {
      return false;
    }
    if (
      viewportTransactionRef.current.active() !== null ||
      roomScrollAnchorRestorePendingRef.current ||
      (!options?.allowSuppressed && suppressScrollAnchorCaptureRef.current)
    ) {
      return false;
    }
    const container = containerRef.current;
    if (!container) {
      return false;
    }
    const captured = captureRoomScrollAnchor(container, viewportModel());
    if (!captured) {
      return false;
    }
    // Persist the observed viewport for diagnostics/future cross-restart use.
    // The active in-session viewport state is updated only when viewport intent
    // changes, not from every incidental scroll event.
    const stableSignature = roomScrollAnchorStableSignature(roomId, captured);
    if (lastPersistedViewportAnchorSignatureRef.current === stableSignature) {
      return false;
    }
    lastPersistedViewportAnchorSignatureRef.current = stableSignature;
    const anchor = { ...captured, updated_at_ms: Date.now() };
    if (options?.deferUntilScrollSettles) {
      pendingScrollAnchorRef.current = { transport, roomId, anchor };
      if (scrollAnchorSettleTimerRef.current !== null) {
        window.clearTimeout(scrollAnchorSettleTimerRef.current);
      }
      scrollAnchorSettleTimerRef.current = window.setTimeout(
        flushPendingScrollAnchor,
        TIMELINE_SCROLL_ANCHOR_SETTLE_MS
      );
      return true;
    }
    // An immediate anchor supersedes a pending one for the same room; a
    // pending anchor for another room is still sent first.
    if (pendingScrollAnchorRef.current?.roomId === roomId) {
      pendingScrollAnchorRef.current = null;
    }
    flushPendingScrollAnchor();
    void transport.updateScrollAnchor(roomId, anchor).catch(() => undefined);
    return true;
  }, [flushPendingScrollAnchor, roomId, roomTimelineRoomId, transport, viewportModel]);

  const runWithScrollWriteReason = useCallback(
    (reason: TimelineScrollWriteReason, action: () => void, transactionId: number | null = null) => {
      const container = containerRef.current;
      if (!container) return;
      const owner = viewportTransactionRef.current;
      if (transactionId === null) {
        owner.invalidate(reason === "liveEdge" ? "live-edge" : "jump");
        userScrollInputPendingRef.current = false;
        // A jump, restore or live-edge write takes the viewport: stop any
        // touchpad glide. Transaction compensation (prepend anchoring) keeps it.
        touchpadResamplerRef.current?.cancel();
      }
      const asyncGeneration = anchorAsyncGenerationRef.current;
      suppressScrollAnchorCaptureRef.current = true;
      try {
        const changed = owner.write({
          key: timelineKeyHashRef.current,
          generation,
          transactionId,
          scrollTop: container.scrollTop,
          scrollHeight: container.scrollHeight
        }, () => {
          action();
          return { scrollTop: container.scrollTop, scrollHeight: container.scrollHeight };
        });
        if (changed) {
          updateScrollDiagnostics((current) => recordTimelineScrollWrite(current, reason));
          // Compensation writes preserve the reader's position; only a placement
          // the client chose (live edge, jump, restore) changes who arrived here.
          if (CLIENT_PLACEMENT_SCROLL_WRITES.has(reason)) {
            bottomArrivalRef.current = "programmatic";
            // A placement the reader did not scroll to still has to be reported,
            // and with the arrival source that placement set. A browser follows
            // the write with a scroll event that does this; jsdom does not, and
            // waiting for that event made the report depend on frame ordering.
            requestViewportObservationRef.current?.();
          }
        }
        // A placement write moves the reader on purpose; the stable anchor must
        // follow it, or the next resize would scroll back to the old position.
        if (reason === "roomRestore" || reason === "editReveal") captureStableAnchor(container);
      } finally {
        const writeGeneration = owner.currentWriteGeneration();
        scheduleViewportFrame(() => {
          if (anchorAsyncGenerationRef.current === asyncGeneration && owner.currentWriteGeneration() === writeGeneration) {
            suppressScrollAnchorCaptureRef.current = false;
          }
        });
      }
    },
    [captureStableAnchor, generation, scheduleViewportFrame, updateScrollDiagnostics]
  );

  const setViewportIntentToLiveEdge = useCallback(() => {
    if (!windowReachesLiveEndRef.current) {
      viewportIntentRef.current = { kind: "free-scroll" };
      stickToBottomAfterMeasurementRef.current = false;
      return;
    }
    if (viewportIntentRef.current.kind !== "live-edge") viewportTransactionRef.current.invalidate("live-edge");
    viewportIntentRef.current = { kind: "live-edge" };
    timelineViewportSessionMemory.set(timelineKeyHash, { mode: "live-edge" });
  }, [timelineKeyHash]);

  const releaseDeferredPrepend = useCallback((): boolean => {
    const owner = viewportTransactionRef.current;
    const transaction = owner.active();
    if (!transaction || transaction.phase !== "waiting-prepend") {
      return false;
    }
    const container = containerRef.current;
    if (container) {
      const fresh = captureAnchor(container, viewportModel());
      const pendingDelta = transaction.anchor ? measureAnchorDelta(container, transaction.anchor) : 0;
      if (fresh && pendingDelta !== null) owner.rebase(transaction.id, { ...fresh, offsetTop: fresh.offsetTop - pendingDelta });
    }
    owner.markSettling(transaction.id);
    setViewportTransactionRevision((current) => current + 1);
    return true;
  }, [viewportModel]);

  // Whether a height commit finds the reader at the live end, judged where the
  // anchor compensation of the same commit will leave them. Rows mounted or
  // measured above a free-scroll reader can shrink the list, and the browser
  // then clamps scrollTop to the new bottom before that compensation runs: a
  // reader just above the edge reads as "at bottom" in the clamped layout. Taking
  // that for live-edge intent would drop the anchor, skip the compensation and
  // pin the reader to the bottom, undoing their scroll.
  const readerAtLiveEnd = useCallback((container: HTMLElement): boolean => {
    const anchor =
      viewportIntentRef.current.kind === "free-scroll" &&
      !jumpViewportControlRef.current &&
      !roomScrollAnchorRestorePendingRef.current
        ? viewportTransactionRef.current.active()?.anchor ?? stableAnchor()
        : null;
    const compensation = anchor ? measureAnchorDelta(container, anchor) ?? 0 : 0;
    return (
      container.scrollHeight - container.clientHeight - (container.scrollTop + compensation) <=
      SCROLL_EDGE_TOLERANCE_PX
    );
  }, [stableAnchor]);

  const flushPendingMeasurements = useCallback(
    (reason: "idle" | "maxDefer" | "layout") => {
      // Timers from a previous render must not apply old-generation geometry or
      // replace a transaction for the current timeline generation.
      if (generation !== timelineGenerationRef.current) {
        return;
      }
      if (userScrollInputPendingRef.current) {
        viewportTransactionRef.current.accountForInput(containerRef.current?.scrollTop ?? 0);
        if (reason !== "layout") userScrollInputPendingRef.current = false;
      }
      const pending = pendingMeasurementCountRef.current;
      if (pending === 0 && reason !== "layout") {
        clearMeasurementTimers();
        markScrollActivityIdle();
        clearPendingMeasurementDiagnostics();
        releaseDeferredPrepend();
        return;
      }

      // #1890: every height read below is recorded now, whether or not its row is
      // still mounted when the commit happens. A measurement taken at this width,
      // on the current item, is valid after the row leaves the window — that is
      // what lets a reader wheel through history without losing what they passed.
      let changedRows = pending;
      pendingMeasurementCountRef.current = 0;
      rowHeights.retainResident(visibleRowsRef.current);
      const mountedDomIds = new Set<string>();
      const list = listRef.current;
      const listWidth = list?.clientWidth ?? 0;
      if (list) {
        // #2545: rows the DOM laid out at zero height have no visible area. The
        // height cache keeps their estimate (a zero rect may mean "no layout at
        // all"), so the demand side tracks them here — only when the same pass
        // measured some row with a real height, i.e. layout exists.
        const zeroMeasured = new Set<string>();
        let laidOut = false;
        for (const node of Array.from(list.querySelectorAll<HTMLElement>(".timeline-item-frame"))) {
          const domId =
            node.dataset["frameItemId"] ??
            node.querySelector<HTMLElement>("[data-item-id]")?.dataset["itemId"];
          if (!domId) {
            continue;
          }
          mountedDomIds.add(domId);
          const row = visibleRowsByIdRef.current.get(domId);
          if (!row) {
            continue;
          }
          const measuredHeight = node.getBoundingClientRect().height;
          if (measuredHeight > 0) {
            laidOut = true;
          } else {
            zeroMeasured.add(row.row_id);
          }
          if (rowHeights.record(row, measuredHeight, listWidth)) {
            changedRows += 1;
          }
        }
        mountedItemDomIdsRef.current = mountedDomIds;
        zeroMeasuredRowIdsRef.current = laidOut ? zeroMeasured : new Set();
      } else {
        for (const domId of mountedItemDomIdsRef.current) {
          mountedDomIds.add(domId);
        }
      }
      if (reason !== "layout") {
        clearMeasurementTimers();
        markScrollActivityIdle();
      }
      releaseDeferredPrepend();

      const nextHeights = rowHeights.heightsFor(visibleRowsRef.current);
      if (
        changedRows === 0 &&
        !rowHeightsUnpublished(nextHeights, committedHeightsRef.current)
      ) {
        clearPendingMeasurementDiagnostics();
        return;
      }

      const container = containerRef.current;
      const measuredAtBottom = Boolean(windowReachesLiveEndRef.current && container && readerAtLiveEnd(container));
      stickToBottomAfterMeasurementRef.current = measuredAtBottom;
      if (measuredAtBottom) {
        setViewportIntentToLiveEdge();
      }

      const heightAnchor =
        container &&
        viewportIntentRef.current.kind === "free-scroll" &&
        !jumpViewportControlRef.current &&
        !roomScrollAnchorRestorePendingRef.current
          ? stableAnchor()
          : null;
      const owner = viewportTransactionRef.current;
      const transaction = owner.active();
      if (
        transaction &&
        transaction.key === timelineKeyHashRef.current &&
        transaction.generation === generation
      ) {
        owner.markMeasurementPending(transaction.id, rangeModelEpochRef.current + 1);
      } else if (heightAnchor) {
        const joined = owner.join({
          key: timelineKeyHashRef.current,
          generation,
          anchor: heightAnchor,
          scrollTop: container?.scrollTop ?? 0,
          phase: "waiting-measurement",
          layoutRevision: rangeModelEpochRef.current + 1
        });
        owner.markMeasurementPending(joined.id, rangeModelEpochRef.current + 1);
      }

      committedHeightsRef.current = nextHeights;
      updateScrollDiagnostics((current) =>
        ({
          ...recordTimelineScrollMeasurementFlush(
            recordTimelineScrollHeightCommit(current, reason === "layout" ? "layout" : "idleFlush"),
            changedRows
          ),
          pendingMeasuredRows: 0
        })
      );
      setMeasuredHeightVersion((current) => current + 1);

      if (reason === "maxDefer") {
        emitDiagnosticLog("timeline.scroll", "measurement flush reason=max_defer");
      }
    },
    [
      clearMeasurementTimers,
      clearPendingMeasurementDiagnostics,
      generation,
      emitDiagnosticLog,
      markScrollActivityIdle,
      readerAtLiveEnd,
      releaseDeferredPrepend,
      setViewportIntentToLiveEdge,
      stableAnchor,
      updateScrollDiagnostics
    ]
  );

  const markScrollActivityActive = useCallback(() => {
    if (scrollActivityRef.current !== "active") beginHoverScroll();
    const measurementEpoch = measurementEpochRef.current;
    const flush = (reason: "idle" | "maxDefer") => {
      if (measurementEpoch === measurementEpochRef.current) flushPendingMeasurements(reason);
      // #1892: the range the reader stopped on is the one that matters, and it is
      // only settled now; send it even when no further frame was requested.
      if (reason === "idle") flushViewportObservationRef.current?.();
    };
    scrollActivityRef.current = "active";
    if (scrollIdleTimerRef.current !== null) {
      window.clearTimeout(scrollIdleTimerRef.current);
    }
    scrollIdleTimerRef.current = window.setTimeout(
      () => flush("idle"),
      TIMELINE_SCROLL_IDLE_FLUSH_MS
    );
    if (scrollMaxDeferTimerRef.current === null) {
      scrollMaxDeferTimerRef.current = window.setTimeout(
        () => flush("maxDefer"),
        TIMELINE_SCROLL_MAX_DEFER_MS
      );
    }
  }, [flushPendingMeasurements]);

  const setViewportIntentToFreeScroll = useCallback(() => {
    viewportIntentRef.current = { kind: "free-scroll" };
    stickToBottomAfterMeasurementRef.current = false;
  }, []);

  const releaseViewportIntent = useCallback(() => {
    setViewportIntentToFreeScroll();
    userScrollInputPendingRef.current = false;
  }, [setViewportIntentToFreeScroll]);

  useLayoutEffect(() => {
    if (!displayWindow?.reaches_live_end && displayWindow !== null) {
      setViewportIntentToFreeScroll();
    }
  }, [displayWindow, setViewportIntentToFreeScroll]);

  const noteUserViewportInput = useCallback(() => {
    const owner = viewportTransactionRef.current;
    const container = containerRef.current;
    const transaction = owner.active();
    const scrollTop = container?.scrollTop ?? 0;
    let rebased = transaction?.anchor ?? null;
    if (transaction && !transaction.projectionCommitted && container && (rebased === null || scrollTop !== transaction.scrollTop)) {
      const movement = scrollTop - transaction.scrollTop;
      const measuredDelta = rebased ? measureAnchorDelta(container, rebased) : null;
      const fresh = captureAnchor(container, viewportModel());
      // Recapture the OLD projection, retaining any height displacement that
      // still needs compensation rather than mistaking it for user movement.
      if (fresh && (rebased === null || measuredDelta !== null)) rebased = { ...fresh, offsetTop: fresh.offsetTop - (measuredDelta === null ? 0 : measuredDelta + movement) };
      else if (rebased) rebased = { ...rebased, offsetTop: rebased.offsetTop - movement };
    }
    owner.userInput(scrollTop);
    if (transaction && !transaction.projectionCommitted && rebased) owner.rebase(transaction.id, rebased);
  }, [viewportModel]);
  const markUserScrollInput = useCallback((options: { keepLiveEdgeAtBottom?: boolean } = {}) => {
    returnToLivePendingRef.current = null;
    // Input belongs to the user even when it leaves the logical intent kind
    // unchanged (for example another free-scroll wheel event). A queued
    // projection frame must never reclaim that viewport position.
    advanceViewportEpoch();
    // The reader took over: an open edit form is no longer kept in view.
    editRevealRef.current = null;
    // The programmatic write already completed synchronously. Its epoch-cancelled
    // cleanup frame must not leave later genuine anchor capture suppressed.
    suppressScrollAnchorCaptureRef.current = false;
    const container = containerRef.current;
    if (viewportIntentRef.current.kind === "live-edge") viewportTransactionRef.current.invalidate("input");
    noteUserViewportInput();
    userScrollInputPendingRef.current = true;
    bottomArrivalRef.current = "user";
    markScrollActivityActive();
    if (
      options.keepLiveEdgeAtBottom &&
      windowReachesLiveEndRef.current &&
      container &&
      isScrolledToBottom(container)
    ) {
      return;
    }
    setViewportIntentToFreeScroll();
  }, [advanceViewportEpoch, markScrollActivityActive, noteUserViewportInput, setViewportIntentToFreeScroll]);

  const applyViewportIntent = useCallback((): boolean => {
    const container = containerRef.current;
    if (!container || !windowReachesLiveEndRef.current || viewportIntentRef.current.kind !== "live-edge") {
      return false;
    }
    const targetScrollTop = Math.max(0, container.scrollHeight - container.clientHeight);
    let changed = false;
    if (Math.abs(container.scrollTop - targetScrollTop) > SCROLL_EDGE_TOLERANCE_PX) {
      runWithScrollWriteReason("liveEdge", () => {
        container.scrollTop = targetScrollTop;
      });
      changed = true;
    }
    return persistViewportAnchor({ allowSuppressed: true }) || changed;
  }, [persistViewportAnchor, runWithScrollWriteReason]);

  const scheduleBackfillEvaluation = useCallback(
    (
      trigger: TimelineBackfillEvaluationTrigger,
      genuineUserScroll = false
    ) => {
      const retryFence = backfillRetryFenceRef.current;
      if (
        trigger === "gap_repair_released" ||
        (retryFence === "external_transition" &&
          clearsExternalTransitionFence(trigger, genuineUserScroll))
      ) {
        backfillRetryFenceRef.current = null;
        cancelBackfillFenceAutoRetry(
          backfillFenceAutoRetryRef.current,
          trigger !== "retry_backoff_elapsed"
        );
      }
      pendingBackfillEvaluationRef.current = { trigger, genuineUserScroll };
      setProjectionSettlementRevision((current) => current + 1);
    },
    []
  );

  const armExternalTransitionFence = useCallback(() => {
    backfillRetryFenceRef.current = "external_transition";
    armBackfillFenceAutoRetry(backfillFenceAutoRetryRef.current, () => {
      if (backfillRetryFenceRef.current === "external_transition") {
        scheduleBackfillEvaluation("retry_backoff_elapsed");
      }
    });
  }, [scheduleBackfillEvaluation]);

  useEffect(() => {
    scrollDiagnosticsRef.current = recordTimelineScrollCommit(scrollDiagnosticsRef.current);
  });

  // --- Event subscription: local stores apply reducers; App stores keep view effects here. ---
  const handleTimelineCoreEvent = useCallback((payload: CoreEventPayload) => {
      if (payload.kind === "ResyncMarker") {
        // EventStreamLag: the core event broadcast overflowed and dropped
        // events for this consumer (likely including this room's InitialItems).
        // Clear, then RE-SUBSCRIBE so the core re-emits a fresh InitialItems;
        // clearing alone would leave the timeline permanently blank.
        advanceViewportEpoch();
        recordTimelineResync();
        viewportTransactionRef.current.invalidate("generation");
        roomScrollAnchorRestorePendingRef.current = false;
        viewportIntentRef.current = { kind: "free-scroll" };
        userScrollInputPendingRef.current = false;
        backfillRequestEpochRef.current = null;
        backfillRetryFenceRef.current = null;
        resetActiveMeasurementDeferral({ clearMountedIds: true });
        lastPersistedViewportAnchorSignatureRef.current = null;
        restoredRoomScrollAnchorSignatureRef.current = null;
        if (!isAppLevelStore) {
          setStore((current) => applyGlobalResync(current));
        }
        scheduleBackfillEvaluation("timeline_reset");
        void transport.ensureSubscribed?.(timelineKeyRef.current).catch(() => undefined);
        return;
      }
      // Issue #460: Rust-published room-key request transitions update the
      // displayed item directly (a static timeline emits no diff for the
      // to-device withheld / operational-timeout outcomes).
      if (
        payload.kind === "Room" &&
        typeof payload.event === "object" &&
        payload.event !== null &&
        "RoomKeyRequestStateChanged" in payload.event
      ) {
        const change = payload.event.RoomKeyRequestStateChanged;
        if (!timelineKeyEquals(timelineKeyRef.current, change.key)) {
          return;
        }
        if (!isAppLevelStore) {
          setStore((current) => {
            return applyRoomKeyRequestStateChanged(
              current,
              change.key,
              change.event_id,
              change.stage,
              change.withheld_code
            );
          });
        }
        return;
      }
      if (payload.kind !== "Timeline") {
        return;
      }
      recordTimelineEventReceived();
      const event = payload.event;

      if ("DisplayLabelsUpdated" in event || "DisplayPolicyUpdated" in event) {
        if (!isAppLevelStore) {
          setStore((current) => {
            return applyTimelineEvent(current, event);
          });
        }
        return;
      }

      // Key filter: only this timeline's events.
      const eventKey =
        "InitialItems" in event
          ? event.InitialItems.key
          : "ItemsUpdated" in event
            ? event.ItemsUpdated.key
            : "PaginationStateChanged" in event
              ? event.PaginationStateChanged.key
                : "SendCompleted" in event
                  ? event.SendCompleted.key
                  : "MediaSendQueued" in event
                    ? event.MediaSendQueued.key
                  : "SubmissionAccepted" in event
                    ? event.SubmissionAccepted.key
                    : "SubmissionRejected" in event
                      ? event.SubmissionRejected.key
                  : "MediaUploadProgress" in event
                    ? event.MediaUploadProgress.key
                    : "MediaDownloadProgress" in event
                      ? event.MediaDownloadProgress.key
                      : "MediaDownloadCompleted" in event
                        ? event.MediaDownloadCompleted.key
                        : "MediaDownloadFailed" in event
                          ? event.MediaDownloadFailed.key
                          : "MessageForwarded" in event
                            ? event.MessageForwarded.key
                            : "MessageSourceLoaded" in event
                            ? event.MessageSourceLoaded.key
                              : "NavigationUpdated" in event
                                ? event.NavigationUpdated.key
                                : "GapPositionsUpdated" in event
                                    ? event.GapPositionsUpdated.key
                                    : "GapRepairReleased" in event
                                      ? event.GapRepairReleased.key
                                      : "FocusedLiveTailReached" in event
                                        ? event.FocusedLiveTailReached.key
                                        : "PollStarted" in event
                                          ? event.PollStarted.key
                                          : "PollVoteCast" in event
                                            ? event.PollVoteCast.key
                                            : "PollEnded" in event
                                              ? event.PollEnded.key
                                              : event.ResyncRequired.key;
      if (!timelineKeyEquals(eventKey, timelineKeyRef.current)) {
        const currentKey = timelineKeyRef.current;
        const currentKind = timelineKindDiagnosticLabel(currentKey);
        const eventKind = timelineKindDiagnosticLabel(eventKey);
        const accountMatch = currentKey.account_key === eventKey.account_key;
        const roomMatch = timelineKeyRoomId(currentKey) === timelineKeyRoomId(eventKey);
        if (recordTimelineKeyMismatch(currentKind, eventKind, accountMatch, roomMatch)) {
          emitDiagnosticLog(
            "timeline.key",
            [
              "stage=event_dropped_summary",
              `current_kind=${currentKind}`,
              `event_kind=${eventKind}`,
              `account_match=${accountMatch}`,
              `room_match=${roomMatch}`
            ].join(" ")
          );
        }
        return;
      }
      const application = "ItemsUpdated" in event
        ? classifyTimelineItemsUpdatedApplication(renderedStoreRef.current, event.ItemsUpdated)
        : null;
      const stabilizeUpdate = application === "applied" || application === "missing_initial";
      if (application === "generation_mismatch" || application === "awaiting_resync" ||
          (application === "duplicate_batch" && !isAppLevelStore)) return;
      // An App-owned cache may already have applied the batch before this
      // listener runs. Its commit snapshot owns geometry capture in that case.
      emitTimelineEventDiagnosticLog(event, eventKey, emitDiagnosticLog);
      if ("SubmissionAccepted" in event || "SubmissionRejected" in event) {
        return;
      }
      if ("InitialItems" in event) {
        backfillRequestEpochRef.current = null;
        backfillRetryFenceRef.current = null;
        initialItemsSeenForTimelineKeyRef.current = timelineKeyHashRef.current;
        const entryAnchor = sessionRoomScrollAnchorRef.current;
        initialRoomScrollAnchorPresentRef.current = entryAnchor
          ? canonicalTimelineContainsActivityEventId(event.InitialItems.items, entryAnchor.event_id)
          : null;
        recordTimelineInitialItems(event.InitialItems.items.length);
        advanceViewportEpoch();
        resetActiveMeasurementDeferral({ clearMountedIds: true });
        scheduleBackfillEvaluation("initial_projection");
      }
      if (
        "ItemsUpdated" in event && stabilizeUpdate &&
        timelineDiffsContainReset(event.ItemsUpdated.diffs)
      ) {
        advanceViewportEpoch();
        resetActiveMeasurementDeferral({ clearMountedIds: true });
      }
      if ("GapPositionsUpdated" in event) {
        scheduleBackfillEvaluation("gap_projection_changed");
      }
      if ("GapRepairReleased" in event) {
        scheduleBackfillEvaluation("gap_repair_released");
      }
      if (
        "PaginationStateChanged" in event &&
        event.PaginationStateChanged.direction === "Forward" &&
        event.PaginationStateChanged.state !== "Paginating"
      ) {
        forwardFillRequestKeyRef.current = null;
      }
      if (
        "PaginationStateChanged" in event &&
        event.PaginationStateChanged.direction === "Backward" &&
        event.PaginationStateChanged.state === "Paginating" &&
        backfillRequestEpochRef.current !== null
      ) {
        backfillRetryFenceRef.current = null;
        backfillRequestEpochRef.current.paginatingReceived = true;
      }
      const backfillCompletionReason = timelineBackfillCompletionReason(event);
      if (backfillCompletionReason !== null) {
        const epoch = backfillRequestEpochRef.current;
        if (epoch !== null) {
          emitDiagnosticLog(
            "timeline.backfill",
            `stage=complete reason=${backfillCompletionReason}`
          );
        }
        const terminalCanPrecedeProjection =
          "PaginationStateChanged" in event &&
          event.PaginationStateChanged.state === "Idle";
        const acceptedIdle =
          epoch !== null &&
          terminalCanPrecedeProjection &&
          (epoch.paginatingReceived || epoch.projectionObserved);
        const acceptedIdleWithoutPrepend =
          acceptedIdle &&
          "PaginationStateChanged" in event &&
          event.PaginationStateChanged.prepend_expected === false;
        if (
          epoch !== null &&
          acceptedIdle &&
          !acceptedIdleWithoutPrepend &&
          !epoch.projectionObserved
        ) {
          epoch.terminalReceived = true;
        } else {
          backfillRequestEpochRef.current = null;
        }
        if (
          "PaginationStateChanged" in event &&
          event.PaginationStateChanged.state !== "EndReached" &&
          !acceptedIdle
        ) {
          if (
            event.PaginationStateChanged.state === "Idle" &&
            event.PaginationStateChanged.prepend_expected == null
          ) {
            backfillRetryFenceRef.current = "gap_repair_release";
          } else {
            armExternalTransitionFence();
          }
        } else if (acceptedIdle || ("PaginationStateChanged" in event &&
          event.PaginationStateChanged.state === "EndReached")) {
          cancelBackfillFenceAutoRetry(backfillFenceAutoRetryRef.current, true);
        }
        const shouldReevaluate =
          "ResyncRequired" in event ||
          ("PaginationStateChanged" in event &&
            ((acceptedIdle &&
              (acceptedIdleWithoutPrepend || epoch?.projectionObserved === true)) ||
              event.PaginationStateChanged.state === "EndReached"));
        if (shouldReevaluate) {
          scheduleBackfillEvaluation(
            "PaginationStateChanged" in event ? "pagination_terminal" : "timeline_reset"
          );
        }
      }

      // Backfill projections release the pending request epoch. This must
      // accept Insert at any index: a thread timeline pins its root at index 0,
      // so its older replies never arrive as a PushFront/Insert-at-0 prepend.
      // Prepend batches additionally capture the anchor BEFORE the diff is
      // applied to React state, so the layout effect can restore it after
      // commit.
      if (
        "ItemsUpdated" in event &&
        (batchContainsBackfillProjection(event.ItemsUpdated.diffs) ||
          timelineDiffsContainReset(event.ItemsUpdated.diffs))
      ) {
        const epoch = backfillRequestEpochRef.current;
        if (epoch !== null) {
          epoch.projectionObserved = true;
          if (epoch.terminalReceived) {
            backfillRequestEpochRef.current = null;
          }
        }
        if (stabilizeUpdate && batchContainsPrepend(event.ItemsUpdated.diffs)) {
          const container = containerRef.current;
          if (container && userScrollInputPendingRef.current) viewportTransactionRef.current.accountForInput(container.scrollTop);
          if (container && !viewportTransactionRef.current.active()) captureStableAnchor(container);
          const anchor = viewportTransactionRef.current.active()?.anchor ?? stableAnchor();
          viewportTransactionRef.current.join({
            key: timelineKeyHashRef.current,
            generation: event.ItemsUpdated.generation,
            anchor,
            scrollTop: container?.scrollTop ?? 0,
            phase: scrollActivityRef.current === "active" ? "waiting-prepend" : "settling"
          });
          setViewportTransactionRevision((current) => current + 1);
        }
        scheduleBackfillEvaluation("prepend_settled");
      }

      if ("ResyncRequired" in event) {
        advanceViewportEpoch();
        viewportTransactionRef.current.invalidate("generation");
        roomScrollAnchorRestorePendingRef.current = false;
        viewportIntentRef.current = { kind: "free-scroll" };
        userScrollInputPendingRef.current = false;
        resetActiveMeasurementDeferral({ clearMountedIds: true });
        lastPersistedViewportAnchorSignatureRef.current = null;
      }

      if ("MessageSourceLoaded" in event) {
        setMessageSource(event.MessageSourceLoaded.source);
        return;
      }

      if ("MessageForwarded" in event) {
        return;
      }

      if (
        "ItemsUpdated" in event &&
        timelineDiffsContainOwnOutgoingItem(event.ItemsUpdated.diffs, currentUserId)
      ) {
        setViewportIntentToLiveEdge();
        stickToBottomAfterMeasurementRef.current = windowReachesLiveEndRef.current;
      }

      if (!isAppLevelStore) {
        setStore((current) => {
          return applyTimelineEvent(current, event);
        });
      }
  }, [
    advanceViewportEpoch,
    armExternalTransitionFence,
    captureStableAnchor,
    currentUserId,
    emitDiagnosticLog,
    isAppLevelStore,
    resetActiveMeasurementDeferral,
    scheduleBackfillEvaluation,
    setViewportIntentToLiveEdge,
    stableAnchor,
    timelineKeyHash,
    transport
  ]);

  useTimelineEventSubscription({
    transport,
    onEvent: handleTimelineCoreEvent,
    itemCount: items.length,
    timelineKeyHash,
    timelineKeyHashRef,
    timelineKeyRef,
    initialItemsSeenForTimelineKeyRef
  });

  useEffect(
    () => () => {
      cancelPendingScrollFrame();
      cancelScrollFollowUpFrames();
      resetActiveMeasurementDeferral({ clearMountedIds: true });
    },
    [cancelPendingScrollFrame, cancelScrollFollowUpFrames, resetActiveMeasurementDeferral]
  );

  useLayoutEffect(() => {
    advanceViewportEpoch();
    const sessionViewport = timelineViewportSessionMemory.get(timelineKeyHash) ?? null;
    sessionRoomScrollAnchorRef.current =
      sessionViewport?.mode === "anchor" ? sessionViewport.anchor : null;
    initialRoomScrollAnchorPresentRef.current = null;
    roomReentrySessionModeRef.current =
      sessionViewport?.mode === "anchor"
        ? "anchor"
        : sessionViewport?.mode === "live-edge"
          ? "live_edge"
          : "none";
    roomReentryAnchorAgeRef.current = timelineSessionAnchorAgeBucket(
      sessionViewport?.mode === "anchor" ? sessionViewport.anchor : null
    );
    roomReentryDiagnosticKeyRef.current = null;
    anchorAsyncGenerationRef.current += 1;
    viewportTransactionRef.current.invalidate("key");
    committedVisibleRowsRef.current = null;
    roomScrollAnchorRestorePendingRef.current = false;
    jumpViewportControlRef.current = false;
    suppressScrollAnchorCaptureRef.current = false;
    restoredRoomScrollAnchorSignatureRef.current = null;
    viewportIntentRef.current =
      sessionViewport?.mode === "anchor" ? { kind: "free-scroll" } : { kind: "live-edge" };
    resetActiveMeasurementDeferral({ clearMountedIds: true });
    userScrollInputPendingRef.current = false;
    pendingScrollFrameUserInputRef.current = false;
    backfillRequestEpochRef.current = null;
    backfillRetryFenceRef.current = null;
    cancelBackfillFenceAutoRetry(backfillFenceAutoRetryRef.current, true);
    pendingBackfillEvaluationRef.current = {
      trigger: "timeline_reset",
      genuineUserScroll: false
    };
    lastPersistedViewportAnchorSignatureRef.current = null;
    measuredVisibleIdsRef.current = EMPTY_DISPLAY_IDS;
    zeroMeasuredRowIdsRef.current = new Set();
    setMeasuredVisibleIds(EMPTY_DISPLAY_IDS);
  }, [
    advanceViewportEpoch,
    resetActiveMeasurementDeferral,
    timelineKeyHash
  ]);

  useEffect(() => {
    const sessionViewport = timelineViewportSessionMemory.get(timelineKeyHash) ?? null;
    sessionRoomScrollAnchorRef.current =
      sessionViewport?.mode === "anchor" ? sessionViewport.anchor : null;
    initialRoomScrollAnchorPresentRef.current = null;
    roomReentrySessionModeRef.current =
      sessionViewport?.mode === "anchor"
        ? "anchor"
        : sessionViewport?.mode === "live-edge"
          ? "live_edge"
          : "none";
    roomReentryAnchorAgeRef.current = timelineSessionAnchorAgeBucket(
      sessionViewport?.mode === "anchor" ? sessionViewport.anchor : null
    );
    roomReentryDiagnosticKeyRef.current = null;
    setViewportAtBottom(false);
    lastViewportObservationRef.current = null;
    initialItemsSeenForTimelineKeyRef.current = null;
    lastDiagnosticsEmissionRef.current = null;
    initialLiveEdgeScrollAppliedRef.current = null;
    focusedTargetRestoreAppliedRef.current = null;
    focusedTargetPlacementAttemptsRef.current = 0;
    lastFocusedTargetRestoreDiagnosticRef.current = null;
    stickToBottomAfterMeasurementRef.current = false;
    resetActiveMeasurementDeferral({ clearMountedIds: true });
    rowHeights.clear();
    frozenEstimateRef.current = null;
    setFrozenEstimate(null);
    committedHeightsRef.current = new Map();
    committedVisibleRowsRef.current = null;
    viewportTransactionRef.current.invalidate("key");
    measuredVisibleIdsRef.current = EMPTY_DISPLAY_IDS;
    zeroMeasuredRowIdsRef.current = new Set();
    setMeasuredVisibleIds(EMPTY_DISPLAY_IDS);
    roomScrollAnchorRestorePendingRef.current = false;
    suppressScrollAnchorCaptureRef.current = false;
    viewportIntentRef.current =
      sessionViewport?.mode === "anchor" ? { kind: "free-scroll" } : { kind: "live-edge" };
    userScrollInputPendingRef.current = false;
    pendingScrollFrameUserInputRef.current = false;
    backfillRequestEpochRef.current = null;
    lastBackfillEvaluationDiagnosticSignatureRef.current = null;
    lastPersistedViewportAnchorSignatureRef.current = null;
    restoredRoomScrollAnchorSignatureRef.current = null;
    if (viewportIntentResizeFrameRef.current !== null) {
      viewportIntentResizeFrameRef.current.cancel();
      viewportIntentResizeFrameRef.current = null;
    }
    if (viewportSettlementFrameRef.current !== null) {
      viewportSettlementFrameRef.current.cancel();
      viewportSettlementFrameRef.current = null;
    }
    setMeasuredHeightVersion((current) => current + 1);
    scheduleBackfillEvaluation("timeline_reset");
  }, [resetActiveMeasurementDeferral, scheduleBackfillEvaluation, timelineKeyHash]);

  useEffect(
    () => () => {
      anchorAsyncGenerationRef.current += 1;
      viewportTransactionRef.current.invalidate("unmount");
      viewportSettlementAttemptRef.current = null;
      committedVisibleRowsRef.current = null;
      roomScrollAnchorRestorePendingRef.current = false;
      suppressScrollAnchorCaptureRef.current = false;
      viewportIntentRef.current = { kind: "free-scroll" };
      resetActiveMeasurementDeferral({ clearMountedIds: true });
      userScrollInputPendingRef.current = false;
      pendingScrollFrameUserInputRef.current = false;
      backfillRequestEpochRef.current = null;
      backfillRetryFenceRef.current = null;
      cancelBackfillFenceAutoRetry(backfillFenceAutoRetryRef.current, true);
      pendingBackfillEvaluationRef.current = null;
      lastPersistedViewportAnchorSignatureRef.current = null;
      if (viewportIntentResizeFrameRef.current !== null) {
        viewportIntentResizeFrameRef.current.cancel();
        viewportIntentResizeFrameRef.current = null;
      }
      if (viewportSettlementFrameRef.current !== null) {
        viewportSettlementFrameRef.current.cancel();
        viewportSettlementFrameRef.current = null;
      }
    },
    [resetActiveMeasurementDeferral]
  );

  const visibleItems = useMemo(() => items.filter((item) => !item.is_hidden), [items]);
  // #2041: which notice groups the user opened. Session memory only, and the
  // pane keys this view by room, so switching rooms starts collapsed again.
  const [expandedNoticeGroups, setExpandedNoticeGroups] =
    useState<ReadonlySet<string>>(NO_EXPANDED_NOTICE_GROUPS);
  const toggleNoticeGroup = useCallback((groupId: string) => {
    setExpandedNoticeGroups((current) => {
      const next = new Set(current);
      if (!next.delete(groupId)) next.add(groupId);
      return next;
    });
  }, []);
  // The SDK-owned store stays canonical. Only these presentation rows feed
  // rendering, measuring, and virtualization for this timeline.
  // #2041: a collapsed group draws its head only. Core already keeps the
  // unread divider's row at a group head, so only a navigation target has to
  // force a group open here.
  const noticeGroups = useMemo(() => {
    const itemsWithGaps = insertTimelineGapItems(
      items,
      timelineKeyState?.gapPositions ?? [],
      timelineKeyState?.gapGeneration ?? 0
    );
    const rows = projectTimelineDisplayRows(itemsWithGaps).filter(
      (row) => !row.item.is_hidden
    );
    return projectNoticeGroups(rows, expandedNoticeGroups, [
      inPlaceTargetEventId,
      pinnedTargetEventId
    ]);
  }, [
    expandedNoticeGroups,
    inPlaceTargetEventId,
    items,
    pinnedTargetEventId,
    timelineKeyState
  ]);
  const projectedVisibleRows = noticeGroups.rows;
  // #2181: the bar acts on the room's send table, not on whichever rows the
  // bounded display window happens to hold. Core publishes that table in the
  // navigation snapshot, so evicting a failed row cannot strand its send.
  const notSentTransactionIds = (navigationSnapshot?.pending_send_transactions ?? [])
    .filter((transaction) => isUnsentForDisplay(transaction.send_state.kind, canWrite))
    .map((transaction) => transaction.transaction_id);
  const backwardState = getPaginationState(store, timelineKey, "Backward");
  const isPaginating = automaticBackfillEligible && backwardState === "Paginating";
  const endReached = backwardState === "EndReached" && continuity.kind === "healthy" && continuity.authoritative_start;
  // #1443: the SDK start proves the canonical timeline starts there; Core proves
  // the displayed window reaches it by keeping the timeline-start row out of the
  // display until a front insertion is boundary-adjacent. The marker needs both.
  const displayedStartReached = items.some(
    (item) => "Synthetic" in item.id && item.id.Synthetic.synthetic_id === "timeline-start"
  );
  const canRenderRoomNavigation = roomTimelineRoomId === roomId;
  const canJumpToBottom = Boolean(navigationSnapshot?.can_jump_to_bottom &&
    (navigationSnapshot.newer_event_count > 0 || navigationSnapshot.unread_event_count > 0));
  const readStateStatusMessage = navigationSnapshot ? readStateStatusMessageForSync(navigationSnapshot.read_state_sync) : null;
  const showPaginationSpinner = !suppressPaginationUi && isPaginating;
  const showTimelineStart = presentationContext !== "thread" && !suppressPaginationUi && endReached && displayedStartReached;
  const showUnsentBar = notSentTransactionIds.length > 0;
  useLayoutEffect(() => {
    const bar = unsentBarRef.current;
    const scroller = containerRef.current;
    if (!showUnsentBar || !bar || !scroller) {
      setUnsentBarClearance(0);
      return;
    }
    const measure = () => {
      const clearance = Math.max(0, Math.ceil(scroller.getBoundingClientRect().bottom - bar.getBoundingClientRect().top));
      setUnsentBarClearance((previous) => (previous === clearance ? previous : clearance));
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(bar);
    observer.observe(scroller);
    return () => observer.disconnect();
  }, [showUnsentBar]);
  const anchoredNavigation = isAnchored ? onReturnToLive : undefined;
  const chromeSignature = [
    canRenderRoomNavigation, canJumpToBottom, canJumpToBottom ? navigationSnapshot?.newer_event_count ?? 0 : 0,
    Boolean(anchoredNavigation), showPaginationSpinner, showTimelineStart,
    showUnsentBar, readStateStatusMessage ?? ""
  ].join("\u0000");
  const committedProjection =
    committedVisibleRowsRef.current?.timelineKeyHash === timelineKeyHash &&
    committedVisibleRowsRef.current.generation === generation
      ? committedVisibleRowsRef.current.rows
      : projectedVisibleRows;
  const pendingViewportTransaction = viewportTransactionRef.current.active();
  const deferPurePrepend =
    scrollActivityRef.current === "active" &&
    (pendingViewportTransaction === null || pendingViewportTransaction.phase === "waiting-prepend") &&
    !pendingViewportTransaction?.rangePrepared &&
    timelineRowsArePurePrepend(
      committedProjection.map((row) => row.row_id),
      projectedVisibleRows.map((row) => row.row_id)
    );
  const visibleRows = deferPurePrepend ? committedProjection : projectedVisibleRows;
  useLayoutEffect(() => {
    if (deferPurePrepend) {
      const active = viewportTransactionRef.current.active();
      if (active && (active.rangePrepared || active.phase !== "waiting-prepend")) {
        setViewportTransactionRevision((revision) => revision + 1);
        return;
      }
      const container = containerRef.current;
      if (container && userScrollInputPendingRef.current) viewportTransactionRef.current.accountForInput(container.scrollTop);
      if (container && !viewportTransactionRef.current.active()) captureStableAnchor(container);
      viewportTransactionRef.current.join({
        key: timelineKeyHash,
        generation,
        anchor: viewportTransactionRef.current.active()?.anchor ?? stableAnchor() ??
          (container ? captureAnchor(container, viewportModel()) : null),
        scrollTop: container?.scrollTop ?? 0,
        phase: "waiting-prepend"
      });
      return;
    }
    const transaction = viewportTransactionRef.current.active();
    if (transaction && transaction.key === timelineKeyHash && transaction.generation === generation) {
      viewportTransactionRef.current.markProjectionCommitted(transaction.id, rangeModelEpochRef.current);
    }
    committedVisibleRowsRef.current = {
      timelineKeyHash,
      generation,
      rows: projectedVisibleRows
    };
  }, [captureStableAnchor, deferPurePrepend, generation, projectedVisibleRows, stableAnchor, timelineKeyHash, viewportModel]);
  const projectionSnapshot = useMemo<TimelineProjectionSnapshot>(
    () => ({
      timelineKeyHash,
      generation,
      signature: timelineProjectionSignature(visibleRows),
      chromeSignature,
      rows: visibleRows
    }),
    [chromeSignature, generation, timelineKeyHash, visibleRows]
  );
  const captureProjectionLayoutTransaction = useCallback(
    (previous: TimelineProjectionSnapshot, next: TimelineProjectionSnapshot) => {
      if (next.timelineKeyHash !== previous.timelineKeyHash) {
        viewportTransactionRef.current.invalidate("key");
        return;
      }
      if (next.generation !== previous.generation) {
        viewportTransactionRef.current.invalidate("generation");
        return;
      }
      if (!projectionStructureChanged(previous, next)) return;
      const container = containerRef.current;
      const owner = viewportTransactionRef.current;
      if (container && userScrollInputPendingRef.current) owner.accountForInput(container.scrollTop);
      const stableRowIds = stableProjectionAnchorRowIds(previous.rows, next.rows);
      const purePrepend = timelineRowsArePurePrepend(
        previous.rows.map((row) => row.row_id),
        next.rows.map((row) => row.row_id)
      );
      const heldAnchor = owner.active()?.anchor ?? stableAnchor();
      const heldAnchorSurvives = heldAnchor && stableRowIds.has(heldAnchor.itemId);
      const anchor =
        !heldAnchorSurvives && container && (viewportIntentRef.current.kind !== "live-edge" || !windowReachesLiveEndRef.current)
          ? purePrepend
            ? captureAnchor(container, viewportModel())
            : captureAnchor(container, viewportModel(), {
                isEligible: (row) => stableRowIds.has(row.row_id)
              })
          : null;
      const pendingDelta = !heldAnchorSurvives && heldAnchor && container
        ? measureAnchorDelta(container, heldAnchor) ?? 0 : 0;
      const transactionInput = {
        key: next.timelineKeyHash,
        generation: next.generation,
        anchor: heldAnchorSurvives ? heldAnchor : anchor ? { ...anchor, offsetTop: anchor.offsetTop - pendingDelta } : null,
        scrollTop: container?.scrollTop ?? 0,
        phase: "settling" as const,
        layoutRevision: rangeModelEpochRef.current
      };
      const transaction = heldAnchor && !heldAnchorSurvives ? owner.begin(transactionInput) : owner.join(transactionInput);
      if (previous.chromeSignature !== next.chromeSignature) owner.markRangePrepared(transaction.id);
    },
    [stableAnchor, viewportModel]
  );
  const visibleRowsById = useMemo(
    () => new Map(visibleRows.map((row) => [row.row_id, row])),
    [visibleRows]
  );
  /** The measurement paths run inside callbacks, so they read the current rows by ref. */
  visibleRowsRef.current = visibleRows;
  visibleRowsByIdRef.current = visibleRowsById;
  const timelineHeightModel = useMemo(
    () =>
      buildTimelineHeightModel(
        visibleRows,
        committedHeightsRef.current,
        virtualItemHeight
      ),
    [measuredHeightVersion, visibleRows, virtualItemHeight]
  );
  heightModelRef.current = timelineHeightModel;
  useLayoutEffect(() => {
    rangeModelEpochRef.current += 1;
  }, [timelineHeightModel, visibleRows]);
  const timelineInitialized = Boolean(timelineKeyState && !timelineKeyState.awaitingResync);
  // Stable, render-visible timeline generation for this key. Bumps when the
  // store replaces the list for a new generation (InitialItems / resync), so
  // tests can poll a concrete attribute instead of sleeping. 0 is a valid
  // Core generation; use timelineInitialized to distinguish "not initialized".
  const initialLiveEdgeScrollKey = timelineInitialized
    ? `${timelineKeyHash}:${generation}`
    : null;
  // A jump places its target from the height model, and measuring the rows it
  // reached can shrink the window past that target; keep the target inside the
  // committed range while the jump owns the viewport. Once a real user scroll
  // takes the viewport back, the target is history and the window follows the
  // viewport like any other, so it must not stay pinned to the target index.
  const pinnedTargetWideningIndex = useCallback(
    (rows: readonly TimelineDisplayRow[]) => {
      if (!jumpViewportControlRef.current) {
        return -1;
      }
      if (pinnedTargetEventId !== null) {
        return rows.findIndex((row) => row.activity_event_id === pinnedTargetEventId);
      }
      if (inPlaceTargetEventId !== null) {
        return rows.findIndex((row) => row.content_event_id === inPlaceTargetEventId);
      }
      return -1;
    },
    [inPlaceTargetEventId, pinnedTargetEventId]
  );
  const commitVirtualRangeForMetrics = useCallback(
    (metrics: TimelineViewportMetrics) => {
      const transaction = viewportTransactionRef.current.active();
      const anchor = transaction?.anchor;
      // The virtual spacers keep scrollHeight at the modelled resident height,
      // but before the opening live-edge snap the physical scrollTop still
      // points at the top. Derive the edge from the model for that first commit
      // so the room opens on the tail, not on its top screen. Later live-edge
      // commits follow the physical scrollTop, so a jump away from the edge
      // still recomposes the window and lets the snap correct it.
      const openingLiveEdge =
        viewportIntentRef.current.kind === "live-edge" &&
        initialLiveEdgeScrollAppliedRef.current !== initialLiveEdgeScrollKey;
      if (openingLiveEdge) {
        metrics = { ...metrics, scrollTop: timelineLiveEdgeScrollTop(timelineHeightModel, metrics) };
      } else if (
        transaction && anchor &&
        transaction.key === timelineKeyHash &&
        transaction.generation === generation
      ) {
        const anchorIndex = visibleRows.findIndex((row) => row.row_id === anchor.itemId);
        const requestedRange = calculateTimelineVirtualRange({
          visibleItemsLength: visibleRows.length,
          metrics,
          model: timelineHeightModel
        });
        if (anchorIndex >= 0 && requestedRange.virtualized &&
            (anchorIndex < requestedRange.startIndex || anchorIndex >= requestedRange.endIndex)) {
          // Measurements can move the prepared window away from physical
          // scrollTop before the transaction's final correction. Mount around
          // its anchor until settlement, rather than evicting that anchor.
          metrics = {
            ...metrics,
            scrollTop: Math.max(0, metrics.listOffsetTop +
              (timelineHeightModel.offsets[anchorIndex] ?? 0) - anchor.offsetTop)
          };
        }
      }
      // #2545: the measured visible rows of this commit, recomputed whenever
      // the visible boundaries move, even when the mounted range does not.
      const visibleItemRange = timelineVisibleItemRange(
        timelineHeightModel,
        metrics,
        visibleRows.length
      );
      const nextMeasuredVisibleIds = new Set<string>();
      for (
        let index = visibleItemRange.startIndex;
        index < visibleItemRange.endIndex;
        index += 1
      ) {
        const row = visibleRows[index];
        const height =
          (timelineHeightModel.offsets[index + 1] ?? 0) - (timelineHeightModel.offsets[index] ?? 0);
        // Only rows the DOM has measured count: an estimated height is not a
        // measured viewport, and a row laid out at zero has no visible area.
        if (
          row &&
          height > 0 &&
          rowHeightCacheRef.current?.heightFor(row) !== undefined &&
          !zeroMeasuredRowIdsRef.current.has(row.row_id)
        ) {
          nextMeasuredVisibleIds.add(row.row_id);
        }
      }
      const previousIds = measuredVisibleIdsRef.current;
      if (previousIds.size !== nextMeasuredVisibleIds.size ||
          ![...nextMeasuredVisibleIds].every((id) => previousIds.has(id))) {
        measuredVisibleIdsRef.current = nextMeasuredVisibleIds;
        setMeasuredVisibleIds(nextMeasuredVisibleIds);
      }

      const next = timelineRangeIncludingIndex(
        timelineHeightModel,
        calculateTimelineVirtualRange({
          visibleItemsLength: visibleRows.length,
          metrics,
          model: timelineHeightModel
        }),
        pinnedTargetWideningIndex(visibleRows)
      );
      virtualRangeModelRef.current = timelineHeightModel;
      virtualRangeRowsRef.current = visibleRows;
      if (virtualRangeEquals(virtualRangeRef.current, next)) {
        return next;
      }
      virtualRangeRef.current = next;
      updateScrollDiagnostics(recordTimelineScrollRangeCommit);
      setVirtualRange(next);
      return next;
    },
    [
      pinnedTargetWideningIndex,
      generation,
      initialLiveEdgeScrollKey,
      timelineHeightModel,
      timelineKeyHash,
      updateScrollDiagnostics,
      visibleRows
    ]
  );
  const updateViewportMetrics = useCallback(() => {
    const metrics = readViewportMetrics();
    commitVirtualRangeForMetrics(metrics);
  }, [commitVirtualRangeForMetrics, readViewportMetrics]);
  const virtualWindow = useMemo<TimelineVirtualWindow>(() => {
    const transaction = viewportTransactionRef.current.active();
    let range: TimelineVirtualRangeState;
    if (virtualRange.virtualized && virtualRangeModelRef.current === timelineHeightModel) {
      range = virtualRange;
    } else if (transaction || (virtualRange.virtualized && virtualRangeRowsRef.current !== visibleRows)) {
      // A prepend or height change can make the committed range refer to an
      // older row model after its rows change, even if its transaction has
      // settled. Derive a bounded window around the held or stable anchor
      // until the layout effect commits a range for these rows.
      const metrics = viewportMetricsRef.current;
      const anchor = transaction?.anchor ?? stableAnchor();
      const anchorIndex = anchor
        ? visibleRows.findIndex((row) => row.row_id === anchor.itemId)
        : -1;
      const scrollTop =
        viewportIntentRef.current.kind === "live-edge"
          ? timelineLiveEdgeScrollTop(timelineHeightModel, metrics)
          : anchorIndex >= 0 && anchor
            ? metrics.listOffsetTop +
              (timelineHeightModel.offsets[anchorIndex] ?? 0) - anchor.offsetTop
            : metrics.scrollTop;
      range = timelineRangeIncludingIndex(
        timelineHeightModel,
        calculateTimelineVirtualRange({
          visibleItemsLength: visibleRows.length,
          metrics: { ...metrics, scrollTop: Math.max(0, scrollTop) },
          model: timelineHeightModel
        }),
        pinnedTargetWideningIndex(visibleRows)
      );
    } else {
      // An initial projection or a height-only update has no shifted row
      // indices to repair. Its viewport metrics settle in the layout effect.
      range = virtualRange;
    }

    return {
      ...range,
      items: visibleRows.slice(range.startIndex, range.endIndex)
    };
  }, [pinnedTargetWideningIndex, stableAnchor, timelineHeightModel, virtualRange, visibleRows]);
  useLayoutEffect(() => {
    commitVirtualRangeForMetrics(readViewportMetrics());
  }, [commitVirtualRangeForMetrics, readViewportMetrics]);
  useEffect(() => {
    if (
      virtualWindow.virtualized &&
      virtualWindow.endIndex === 0
    ) {
      return;
    }
    const intentKind: TimelineViewportIntentKind =
      viewportIntentRef.current.kind === "live-edge" ? "liveEdge" : "freeScroll";
    updateScrollDiagnostics((current) =>
      recordTimelineScrollFrame(current, {
        scrollActivity: "idle",
        viewportIntent: intentKind,
        userInputPending: userScrollInputPendingRef.current,
        virtualized: virtualWindow.virtualized,
        startIndex: virtualWindow.startIndex,
        endIndex: virtualWindow.endIndex,
        paddingTop: virtualWindow.paddingTop,
        paddingBottom: virtualWindow.paddingBottom,
        changedMeasuredRowCount: 0,
        heightDeltaAboveViewportPx: 0,
        heightDeltaInsideViewportPx: 0,
        heightDeltaBelowViewportPx: 0,
        anchorTopDeltaPx: 0
      })
    );
  }, [
    measuredHeightVersion,
    updateScrollDiagnostics,
    virtualWindow.endIndex,
    virtualWindow.paddingBottom,
    virtualWindow.paddingTop,
    virtualWindow.startIndex,
    virtualWindow.virtualized
  ]);
  // Every row resource uses the same measured, mounted viewport. Take the
  // current item from the projection even if measurement predates an edit.
  const displayRows = useMemo(
    () => virtualWindow.items.filter((row) => measuredVisibleIds.has(row.row_id)),
    [measuredVisibleIds, virtualWindow.items]
  );
  useEffect(() => {
    const avatarDiagnostics = timelineAvatarDiagnostics(
      visibleRows.map((row) => row.item),
      profileUsers,
      ownAvatar
    );
    const downloadedEventIds = new Set<string>();
    for (const item of items) {
      if ("Event" in item.id) {
        downloadedEventIds.add(item.id.Event.event_id);
      }
    }
    const diagnostics = {
      visibleItems: visibleRows.length,
      downloadedItems: downloadedEventIds.size,
      backfill: paginationStateDiagnosticLabel(getPaginationState(store, timelineKey, "Backward")),
      ...avatarDiagnostics,
      ...timelineRenderedAvatarDiagnostics(containerRef.current)
    };
    if (!onDiagnosticsChange) {
      lastDiagnosticsEmissionRef.current = null;
      return;
    }
    const diagnosticsSignature = `${timelineKeyHash}\u0000${JSON.stringify(diagnostics)}`;
    const lastEmission = lastDiagnosticsEmissionRef.current;
    if (
      lastEmission?.callback === onDiagnosticsChange &&
      lastEmission.signature === diagnosticsSignature
    ) {
      return;
    }
    lastDiagnosticsEmissionRef.current = {
      callback: onDiagnosticsChange,
      signature: diagnosticsSignature
    };
    onDiagnosticsChange(diagnostics);
  }, [
    items,
    onDiagnosticsChange,
    profileUsers,
    ownAvatar,
    store,
    timelineKeyHash,
    visibleRows
  ]);
  // Issue #1255: each timeline reads receipts from its own scope. The timeline
  // key is authoritative, so a focused permalink on a thread reply reads its
  // focused scope and never the thread root's.
  const scopedReceiptsByEvent = roomSignals
    ? "Thread" in timelineKey.kind
      ? roomSignals.thread_receipts_by_event?.[timelineKey.kind.Thread.root_event_id]
      : "Focused" in timelineKey.kind
        ? roomSignals.focused_receipts_by_event?.[timelineKey.kind.Focused.event_id]
        : roomSignals.receipts_by_event
    : null;
  const displayDemandPort = transport.displayDemand;
  const gifPickerEnabled = useAppStore(
    (s) => s.snapshot?.state.domain.settings?.values.gif_picker?.enabled ?? true
  );
  const [revealedSpoilersState, setRevealedSpoilersState] = useState<{
    timelineKeyHash: string;
    rows: ReadonlyMap<string, ScopedRevealedSpoilers>;
  }>(() => ({ timelineKeyHash, rows: EMPTY_REVEALED_SPOILERS }));
  const activeRevealedSpoilers = useMemo(() => {
    if (revealedSpoilersState.timelineKeyHash !== timelineKeyHash) {
      return EMPTY_REVEALED_SPOILERS;
    }
    return pruneRevealedSpoilers(revealedSpoilersState.rows, virtualWindow.items);
  }, [revealedSpoilersState, timelineKeyHash, virtualWindow.items]);
  if (
    revealedSpoilersState.timelineKeyHash !== timelineKeyHash ||
    activeRevealedSpoilers !== revealedSpoilersState.rows
  ) {
    setRevealedSpoilersState({ timelineKeyHash, rows: activeRevealedSpoilers });
  }
  const onRowSpoilerRevealed = useCallback(
    (
      rowIdentity: string,
      region: SpoilerRevealRegion,
      spoilerKey: string,
      scope: string | undefined
    ) => {
      const activeKeyHash = timelineKeyHashRef.current;
      setRevealedSpoilersState((prev) => {
        const base =
          prev.timelineKeyHash === activeKeyHash ? prev.rows : EMPTY_REVEALED_SPOILERS;
        const nextRows = recordRevealedSpoiler(base, rowIdentity, region, spoilerKey, scope);
        if (prev.timelineKeyHash === activeKeyHash && nextRows === prev.rows) return prev;
        return { timelineKeyHash: activeKeyHash, rows: nextRows };
      });
    },
    []
  );
  // Every automatic resource of a measured row leaves with that row.
  const displaySlots = useMemo(
    () =>
      collectDisplaySlots(
        displayRows,
        composerQuote,
        enableAvatarThumbnailDownloads,
        profileUsers,
        scopedReceiptsByEvent,
        { gifPickerEnabled, revealedSpoilersByRow: activeRevealedSpoilers, editingRowIds }
      ),
    [
      activeRevealedSpoilers,
      composerQuote,
      displayRows,
      editingRowIds,
      enableAvatarThumbnailDownloads,
      gifPickerEnabled,
      profileUsers,
      scopedReceiptsByEvent
    ]
  );
  useEffect(() => {
    const active = displayDemandPort ? [] : displaySlots
      .filter(({ purpose }) => purpose === "inlineMedia" || purpose === "filePreview")
      .map(({ sourceEventId }) => sourceEventId);
    previewRequests.replace(active, (id) => {
      const state = mediaDownloads[id]?.kind;
      if (state === "ready" || state === "pending") return undefined;
      // media-boundary: no-port fallback only (displayDemandPort absent): visible inline/file slots, replaced per visible set.
      return transport.downloadMedia(roomId, id);
    });
  }, [mediaDownloads, roomId, displaySlots, displayDemandPort, transport, previewRequests]);
  const displayDemandPaneRef = useRef<string | null>(null);
  displayDemandPaneRef.current ??= allocateDisplayDemandPane();
  const displayDemandActorGeneration = timelineKeyState?.actorGeneration ?? 0;
  const hasTimelineProjection = timelineKeyState != null;
  const [grantRevision, setGrantRevision] = useState(0);
  const [displayDemandClient, setDisplayDemandClient] =
    useState<DisplayDemandViewClient | null>(null);
  useEffect(() => {
    if (!displayDemandPort || !hasTimelineProjection) {
      setDisplayDemandClient(null);
      return;
    }
    const client = new DisplayDemandViewClient({
      port: displayDemandPort,
      onGrantsChanged: () => setGrantRevision((value) => value + 1),
      pane: displayDemandPaneRef.current!,
      timelineKey: timelineKeyRef.current,
      actorGeneration: displayDemandActorGeneration,
      timelineGeneration: generation
    });
    setDisplayDemandClient(client);
    return () => client.dispose();
  }, [
    displayDemandActorGeneration,
    displayDemandPort,
    generation,
    hasTimelineProjection,
    timelineKeyHash
  ]);
  useLayoutEffect(() => {
    displayDemandClient?.setSlots(displaySlots);
  }, [displayDemandClient, displaySlots]);
  useEffect(() => {
    // Interim path for a transport without display demand (browser fake,
    // tests): the same visible slots, requested once per quoted event.
    const needed = displayDemandPort ? [] : displaySlots
      .filter(({ purpose }) => purpose === "quoteThumbnail")
      .map((slot) => slot.sourceEventId)
      .filter((id) => (replyQuoteThumbnails[id]?.kind ?? "notRequested") === "notRequested");
    quoteRequests.replace(needed, (id) =>
      // media-boundary: no-port fallback only (displayDemandPort absent): visible quote slots, replaced per visible set.
      transport.requestReplyQuoteThumbnail?.(roomId, id, timelineKey)
    );
  }, [displayDemandPort, quoteRequests, replyQuoteThumbnails, roomId, timelineKey, transport, displaySlots]);
  const grantedRows = useMemo(() => {
    const rows = new Map<string, Record<string, TimelineMediaDownloadState>>();
    if (!displayDemandClient) return rows;
    for (const slot of displaySlots) {
      if (!displayDemandClient.permits(slot)) continue;
      const { row, sourceEventId: id, sourceRevision, purpose } = slot;
      const state = purpose === "quoteThumbnail" ? replyQuoteThumbnails[id]
        : displayMedia[purpose === "inlineMedia" || purpose === "filePreview" ? `${id}:${sourceRevision}` : id];
      const entries = rows.get(row) ?? {};
      entries[slot.slot] = state ?? { kind: "notRequested" };
      rows.set(row, entries);
    }
    return rows;
  }, [displayDemandClient, displaySlots, displayMedia, replyQuoteThumbnails, grantRevision]);
  const grantedComposerId = composerQuote && grantedRows.get(composerQuote.event_id)?.composer
    ? composerQuote.event_id : null;
  useLayoutEffect(() => {
    onComposerGrant?.(grantedComposerId);
    return () => onComposerGrant?.(null);
  }, [grantedComposerId, onComposerGrant]);

  // #2605: Bind the active MediaViewer selection to an explicit MediaHandle in
  // Core's display-demand ledger. Row exit never releases the handle; selection
  // change or viewer close releases it, and a late acquisition after close is
  // released immediately.
  const activeViewerEventId = mediaViewer?.eventId ?? null;
  // The handle names the exact source revision Core projected. Without one
  // (neither the row nor the gallery item is known yet) no handle is opened:
  // a revision-0 guess would only be refused. The effect re-runs once known.
  const activeViewerSourceRevision = useMemo(() => {
    if (!activeViewerEventId) return null;
    const row =
      visibleRowsById.get(activeViewerEventId)?.item ??
      items.find(
        (candidate) =>
          "Event" in candidate.id && candidate.id.Event.event_id === activeViewerEventId
      );
    const fromRow = row?.media?.source_revision;
    if (fromRow !== undefined) return fromRow;
    const gallery = mediaGallery.find((entry) => entry.event_id === activeViewerEventId);
    return gallery ? displaySourceRevision(gallery.media.source.mxc_uri) : null;
  }, [activeViewerEventId, items, mediaGallery, visibleRowsById]);
  useEffect(() => {
    if (!displayDemandPort || !activeViewerEventId || activeViewerSourceRevision === null) {
      return;
    }
    let closed = false;
    let openedHandle: string | null = null;
    let retryTimer: ReturnType<typeof setTimeout> | null = null;
    const view = displayDemandClient?.currentView() ?? null;
    const rowAttachment = view
      ? displayDemandClient?.attachmentOf(activeViewerEventId, "inline") ?? null
      : null;
    const origin =
      view && rowAttachment
        ? ({
            kind: "row",
            view,
            slot: { row: activeViewerEventId, slot: "inline" },
            attachment: rowAttachment
          } as const)
        : ({ kind: "explicit" } as const);
    // A transport failure is retried with a short bounded backoff while the
    // viewer still shows this item; Core's `unavailable` answer is final.
    const open = (attempt: number): void => {
      void displayDemandPort
        .openMediaHandle({
          origin,
          source_event_id: activeViewerEventId,
          source_revision: String(activeViewerSourceRevision)
        })
        .then((outcome) => {
          if (outcome.kind !== "handle") return;
          if (closed) {
            void displayDemandPort
              .closeMediaHandle({ handle: outcome.handle })
              .catch(() => undefined);
            return;
          }
          openedHandle = outcome.handle;
        })
        .catch(() => {
          if (closed || attempt >= MEDIA_HANDLE_OPEN_RETRIES) return;
          retryTimer = setTimeout(
            () => open(attempt + 1),
            MEDIA_HANDLE_OPEN_RETRY_BASE_MS * 2 ** attempt
          );
        });
    };
    open(0);
    return () => {
      closed = true;
      if (retryTimer !== null) clearTimeout(retryTimer);
      if (openedHandle !== null) {
        void displayDemandPort.closeMediaHandle({ handle: openedHandle }).catch(() => undefined);
      }
    };
  }, [activeViewerEventId, activeViewerSourceRevision, displayDemandClient, displayDemandPort]);
  const latestReadableEventId = latestEventBackedItemId(items);
  const latestViewportEventId = visibleRows.at(-1)?.activity_event_id ?? null;
  useEffect(() => {
    const anchorEventId = focusedTimelineTargetEventId ?? initialTargetEventId ?? "anchored";
    const identityKey = [roomId, anchorEventId].join("\u0000");
    if (!isAnchored) {
      autoReturnToLiveIdentityRef.current = null;
      autoReturnToLiveKeyRef.current = null;
      return;
    }
    if (autoReturnToLiveIdentityRef.current !== identityKey) {
      autoReturnToLiveIdentityRef.current = identityKey;
      autoReturnToLiveKeyRef.current = null;
    }
    // A Focused key returns on Core's live-tail report: its focused cache never
    // takes newer live messages, so the room's latest event cannot prove it.
    const liveTailEventId =
      focusedTimelineTargetEventId !== null ? focusedLiveTailEventId : liveLatestEventId;
    if (
      !onReturnToLive ||
      !viewportAtBottom ||
      !latestReadableEventId ||
      !liveTailEventId ||
      latestReadableEventId !== liveTailEventId
    ) {
      return;
    }
    // #1676: viewportAtBottom is the last observation's answer and can be a
    // frame old. Only a reader whose pane is scrolled to the live end right now
    // returns to live.
    const container = containerRef.current;
    if (!container || !windowReachesLiveEndRef.current || !isScrolledToBottom(container)) {
      return;
    }

    const key = [identityKey, liveTailEventId].join("\u0000");
    if (autoReturnToLiveKeyRef.current === key) {
      return;
    }
    autoReturnToLiveKeyRef.current = key;
    void Promise.resolve()
      .then(() => onReturnToLive())
      .catch(() => {
        if (autoReturnToLiveKeyRef.current === key) {
          autoReturnToLiveKeyRef.current = null;
        }
      });
  }, [
    focusedLiveTailEventId,
    focusedTimelineTargetEventId,
    initialTargetEventId,
    isAnchored,
    latestReadableEventId,
    liveLatestEventId,
    onReturnToLive,
    roomId,
    viewportAtBottom
  ]);
  const timelineDiagnosticKind = timelineKindDiagnosticLabel(timelineKey);
  const rowTransportActions = useTimelineRowTransportActions(
    transport,
    timelineDiagnosticKind,
    onDiagnosticLogEntry
  );
  const { onRetrySend, onCancelSend } = rowTransportActions;
  const onRetryAllNotSent = useCallback(() => {
    for (const transactionId of notSentTransactionIds) {
      onRetrySend(roomId, transactionId);
    }
  }, [notSentTransactionIds, onRetrySend, roomId]);
  const onCancelAllNotSent = useCallback(() => {
    for (const transactionId of notSentTransactionIds) {
      onCancelSend(roomId, transactionId);
    }
  }, [notSentTransactionIds, onCancelSend, roomId]);
  const onRequestRoomKey = useCallback(
    (targetRoomId: string, eventId: string) => {
      // User-triggered "Request keys and retry" action: immediate visible
      // acknowledgment, then the Rust command confirms the lifecycle. While a
      // request for this event is already pending locally, a repeat click only
      // re-shows the toast — no duplicate command is dispatched (the pending
      // marker is exactly the in-flight command marker). On rejection
      // (IPC/command failure) the optimistic marker and toast are reverted so
      // the UI never shows a stuck "waiting" state.
      const pendingKey = `event:${eventId}`;
      const capturedEpoch = keyRequestEpochRef.current;
      if (targetRoomId === roomId) {
        setKeyRequestToast(t("timeline.keyRequestToast"));
        if (pendingKeyRequests.has(pendingKey)) {
          return;
        }
        setPendingKeyRequests((current) => {
          const next = new Set(current);
          next.add(pendingKey);
          return next;
        });
      }
      void transport
        .requestRoomKey(targetRoomId, eventId, "user", timelineKey)
        .catch(() => {
          // Fence by timeline key AND view epoch: a delayed rejection from a
          // previous account/room — or an earlier visit to the same key
          // (A->B->A) — must not clear the current view's marker/toast.
          if (
            targetRoomId === roomId &&
            timelineKeyHashRef.current === timelineKeyHash &&
            keyRequestEpochRef.current === capturedEpoch
          ) {
            setPendingKeyRequests((current) => {
              const next = new Set(current);
              next.delete(pendingKey);
              return next;
            });
            setKeyRequestToast(null);
          }
        });
    },
    [pendingKeyRequests, roomId, t, timelineKey, transport]
  );
  const openAliasDialog = useCallback((target: TimelineAliasTarget) => {
    setAliasTarget(target);
    setAliasDraft(aliasTargetIsActive(target) ? target.displayLabel : "");
  }, []);
  const closeAliasDialog = useCallback(() => {
    setAliasTarget(null);
    setAliasDraft("");
  }, []);
  useEffect(closeAliasDialog, [closeAliasDialog, timelineKeyHash]);
  const submitAliasDialog = useCallback(
    (event: FormEvent<HTMLFormElement>) => {
      event.preventDefault();
      if (aliasTarget) {
        onSetLocalUserAlias?.(aliasTarget.userId, aliasDraft.trim() || null);
      }
      closeAliasDialog();
    },
    [aliasDraft, aliasTarget, closeAliasDialog, onSetLocalUserAlias]
  );
  const effectiveForwardDestinations = useMemo(
    () =>
      forwardDestinations.length > 0
        ? forwardDestinations
        : [{ room_id: roomId, display_name: roomId }],
    [forwardDestinations, roomId]
  );
  /**
   * #1810: the per-image actions the shared viewer shows for one event. They
   * come from the row's own Rust facts, so a neighbour the reader navigated to
   * offers its own forward/view-source/redact rather than the opened image's.
   * An event outside the rendered rows keeps the action-less footer.
   */
  const mediaViewerActionsFor = useCallback(
    (eventId: string): MediaViewerActions | null => {
      // Every loaded row, not only the virtualized window: a neighbour outside
      // the DOM window still carries its Rust facts.
      const row = visibleRows.find((candidate) => candidate.content_event_id === eventId);
      const item = row?.item;
      if (!item) {
        return null;
      }
      return {
        // #2066: the viewer's Redact beside it already takes the lock.
        canForward: Boolean(canWrite && item.actions?.can_forward),
        forwardDestinations: effectiveForwardDestinations,
        onForward: (destinationRoomId: string) =>
          rowTransportActions.onForwardMessage(roomId, eventId, destinationRoomId),
        canViewSource: Boolean(item.actions?.can_view_source),
        onViewSource: () => rowTransportActions.onLoadMessageSource(roomId, eventId),
        canRedact: canWrite && !item.is_redacted && item.can_redact,
        onRedact: () => rowTransportActions.onRedact(roomId, eventId)
      };
    },
    [canWrite, effectiveForwardDestinations, roomId, rowTransportActions, visibleRows]
  );
  const actorGeneration = timelineKeyState?.actorGeneration;
  const runViewportObservation = useCallback((settledReplyIds?: string[]) => {
    const observeViewport = transport.observeViewport;
    const canObserveTimelineViewport = Boolean(
      observeViewport && viewportTimelineRoomId === roomId
    );
    const canComputeLocalViewport =
      focusedTimelineTargetEventId !== null || (isAnchored && onReturnToLive !== undefined);
    if (!canObserveTimelineViewport && !canComputeLocalViewport) {
      return;
    }
    const container = containerRef.current;
    if (!container) {
      return;
    }
    if (displayWindow) {
      const rows = committedVisibleRowsRef.current?.rows ?? [];
      const eventIds = rows.map((row) => row.activity_event_id).filter((id) => id !== null);
      if (
        viewportTransactionRef.current.active() !== null ||
        deferPurePrepend ||
        (eventIds.at(0) ?? null) !== displayWindow.first_event_id ||
        (eventIds.at(-1) ?? null) !== displayWindow.last_event_id
      ) return;
    }
    // #1890 item 5: the range comes from the model the spacers were written
    // from, so this pass reads no row at all.
    const visible = timelineViewportFactsFromModel(viewportModel());
    if (
      !visible.firstVisibleEventId &&
      !visible.lastVisibleEventId &&
      visible.visibleGapIds.length === 0
    ) {
      return;
    }
    const atBottom = windowReachesLiveEndRef.current && isScrolledToBottom(container);
    const latestVisible =
      latestViewportEventId !== null &&
      visible.lastVisibleEventId === latestViewportEventId;
    const effectiveAtBottom = windowReachesLiveEndRef.current && (atBottom || latestVisible);
    // #1676: the state only drives the auto return to live, which needs the
    // scrolled position. Holding effectiveAtBottom here kept it true for a
    // reader above the bottom, so reaching the bottom later changed nothing.
    setViewportAtBottom((current) => (current === atBottom ? current : atBottom));
    if (!canObserveTimelineViewport || !observeViewport) {
      return;
    }
    // A changed arrival source is a new observation even when the visible IDs
    // and bottom position are identical.
    const bottomArrival =
      container.scrollHeight <= container.clientHeight + SCROLL_EDGE_TOLERANCE_PX
        ? "content_fits"
        : bottomArrivalRef.current;
    const signature = [
      roomId,
      viewportThreadRootEventId ?? "",
      generation,
      actorGeneration ?? "",
      visible.firstVisibleEventId ?? "",
      visible.lastVisibleEventId ?? "",
      visible.visibleGapIds
        .map((id) => `${id.topology_revision}:${id.ordinal}`)
        .join("\u0002"),
      effectiveAtBottom ? "bottom" : "not-bottom",
      bottomArrival,
      displayWindow?.revision ?? "",
      ...(settledReplyIds ?? [])
    ].join("\u0000");
    if (lastViewportObservationRef.current === signature) {
      return true;
    }
    lastViewportObservationRef.current = signature;
    const settledArgs: [revision?: number, ids?: string[], generation?: number, actor?: number] =
      displayWindow && settledReplyIds && actorGeneration !== undefined ? [displayWindow.revision, settledReplyIds, generation, actorGeneration]
        : displayWindow ? [displayWindow.revision] : [];
    void observeViewport(roomId, visible.firstVisibleEventId, visible.lastVisibleEventId,
      visible.visibleGapIds, effectiveAtBottom, bottomArrival, viewportThreadRootEventId, ...settledArgs)
      .catch(() => undefined);
    return true;
  }, [
    actorGeneration,
    displayWindow,
    generation,
    deferPurePrepend,
    focusedTimelineTargetEventId,
    isAnchored,
    latestViewportEventId,
    onReturnToLive,
    roomId,
    transport,
    viewportModel,
    viewportThreadRootEventId,
    viewportTimelineRoomId
  ]);
  runViewportObservationRef.current = runViewportObservation;
  const displayRevision = displayWindow?.revision;
  const hasRoomWindow = displayRevision !== undefined && roomTimelineRoomId === roomId;
  const replyVisibility = useRef<ReturnType<typeof observeSettledReplyEnds> | null>(null);
  useEffect(() => {
    const root = containerRef.current;
    if (!root || !hasRoomWindow) return;
    const monitor = observeSettledReplyEnds(root, ids => runViewportObservationRef.current?.(ids) === true);
    replyVisibility.current = monitor;
    return () => {
      monitor.dispose();
      replyVisibility.current = null;
    };
  }, [hasRoomWindow, timelineKeyHash, actorGeneration, generation]);
  useEffect(() => {
    replyVisibility.current?.refresh();
  }, [displayRevision]);

  /**
   * #1892: coalesce every ask in one frame into one observation. The requesters
   * are scroll events (several per frame), layout effects and observers; each one
   * reading the visible range was several rect loops per frame for a value that
   * can only change once per painted frame. Read state may lag a scroll by a
   * frame or two and no reader can see it.
   */
  const reportViewportObservation = useCallback(() => {
    if (pendingViewportObservationFrameRef.current !== null) {
      return;
    }
    pendingViewportObservationFrameRef.current = scheduleViewportFrame(() => {
      pendingViewportObservationFrameRef.current = null;
      runViewportObservationRef.current?.();
    });
  }, [scheduleViewportFrame]);

  /**
   * Send what the coalescer still holds, now: the scroll-idle flush and the
   * leave paths use it, so the last range a reader stopped on is never dropped.
   */
  const flushViewportObservation = useCallback(() => {
    const pending = pendingViewportObservationFrameRef.current;
    pendingViewportObservationFrameRef.current = null;
    pending?.cancel();
    runViewportObservationRef.current?.();
  }, []);
  flushViewportObservationRef.current = flushViewportObservation;
  requestViewportObservationRef.current = reportViewportObservation;

  useEffect(() => {
    const list = listRef.current;
    if (!list || typeof ResizeObserver === "undefined") {
      return;
    }

    let disposed = false;
    let observationFrame: number | null = null;
    const observer = new ResizeObserver(() => {
      if (disposed) return;
      if (viewportIntentRef.current.kind === "live-edge") {
        if (viewportIntentResizeFrameRef.current !== null) {
          viewportIntentResizeFrameRef.current.cancel();
        }
        viewportIntentResizeFrameRef.current = scheduleViewportFrame(() => {
          viewportIntentResizeFrameRef.current = null;
          const changed = applyViewportIntent();
          if (!changed) {
            return;
          }
          updateViewportMetrics();
          reportViewportObservation();
        });
        return;
      }
      if (timelineKeyHashRef.current !== timelineKeyHash || timelineGenerationRef.current !== generation ||
          jumpViewportControlRef.current || roomScrollAnchorRestorePendingRef.current) return;
      const container = containerRef.current;
      const owner = viewportTransactionRef.current;
      if (container && userScrollInputPendingRef.current) owner.accountForInput(container.scrollTop);
      const anchor = owner.active()?.anchor ?? stableAnchor();
      const delta = container && anchor ? measureAnchorDelta(container, anchor) : 0;
      // Reveal an open edit form only once the reader's position is settled:
      // no stabilization transaction and no pending anchor drift to correct.
      if (
        container &&
        !owner.active() &&
        delta !== null &&
        Math.abs(delta) <= VIEWPORT_ANCHOR_TOLERANCE_PX &&
        revealEditForm(container)
      ) {
        // The grown row still has to reach the virtual height model.
        setViewportTransactionRevision((revision) => revision + 1);
        return;
      }
      if (!container || !anchor) return;
      if (!owner.active() && delta !== null && Math.abs(delta) > VIEWPORT_ANCHOR_TOLERANCE_PX) {
        owner.begin({ key: timelineKeyHash, generation, anchor, scrollTop: container.scrollTop, phase: "waiting-measurement" });
      }
      const active = owner.active();
      if (active && (delta === null || Math.abs(delta) > VIEWPORT_ANCHOR_TOLERANCE_PX)) {
        owner.markRangePrepared(active.id);
        // Native ResizeObserver delivery is post-layout, pre-paint. Commit the
        // same owner's measured layout now rather than showing a one-frame jump.
        observer.disconnect();
        try {
          flushSync(() => {
            flushPendingMeasurements("layout");
            setViewportTransactionRevision((revision) => revision + 1);
          });
        } finally {
          resumeObservation();
        }
      } else {
        setViewportTransactionRevision((revision) => revision + 1);
      }
    });

    /** #1001: an inline edit form grows downward from a fixed top. Keep its
     * actions above the viewport bottom through the owner's placement write. */
    function revealEditForm(container: HTMLElement): boolean {
      const eventId = editRevealRef.current;
      if (!eventId) return false;
      const row = container.querySelector<HTMLElement>(`[data-event-id="${CSS.escape(eventId)}"]`);
      const actions = row?.querySelector<HTMLElement>(".message-edit-actions");
      if (!actions) return false;
      const viewportBottom = container.getBoundingClientRect().top + container.clientHeight - EDIT_REVEAL_MARGIN_PX;
      const overflow = actions.getBoundingClientRect().bottom - viewportBottom;
      if (overflow <= 0.5) return false;
      runWithScrollWriteReason("editReveal", () => {
        container.scrollTop += overflow;
      });
      updateViewportMetrics();
      reportViewportObservation();
      return true;
    }

    function resumeObservation() {
      if (disposed) return;
      if (observationFrame !== null) window.cancelAnimationFrame(observationFrame);
      // Observer lifetime, not input lifetime: a new wheel must not cancel
      // reattachment. Initial observation also waits outside the RO delivery.
      observationFrame = window.requestAnimationFrame(() => {
        observationFrame = null;
        if (!disposed) observer.observe(list!);
      });
    }
    resumeObservation();
    return () => {
      disposed = true;
      if (observationFrame !== null) window.cancelAnimationFrame(observationFrame);
      observer.disconnect();
      if (viewportIntentResizeFrameRef.current !== null) {
        viewportIntentResizeFrameRef.current.cancel();
        viewportIntentResizeFrameRef.current = null;
      }
    };
  }, [
    applyViewportIntent,
    flushPendingMeasurements,
    generation,
    stableAnchor,
    reportViewportObservation,
    scheduleViewportFrame,
    timelineKeyHash,
    updateViewportMetrics
  ]);

  useLayoutEffect(() => {
    const transaction = viewportTransactionRef.current.active();
    if (
      transaction === null ||
      transaction.key !== projectionSnapshot.timelineKeyHash ||
      transaction.generation !== projectionSnapshot.generation ||
      (transaction.phase === "waiting-measurement" && transaction.layoutRevision > rangeModelEpochRef.current) ||
      deferPurePrepend
    ) {
      return;
    }
    viewportTransactionRef.current.markProjectionCommitted(transaction.id, rangeModelEpochRef.current);
    const scheduledId = transaction.id;
    const scheduledFence = { ...transaction };
    if (viewportSettlementFrameRef.current !== null) {
      viewportSettlementFrameRef.current.cancel();
    }
    const attempt = () => {
      if (userScrollInputPendingRef.current) viewportTransactionRef.current.accountForInput(containerRef.current?.scrollTop ?? 0);
      const current = viewportTransactionRef.current.active();
      if (
        !current ||
        current.id !== scheduledId ||
        scheduledFence.layoutRevision !== rangeModelEpochRef.current ||
        !viewportTransactionRef.current.canWrite({
          ...scheduledFence,
          key: timelineKeyHashRef.current,
          generation: timelineGenerationRef.current,
          layoutRevision: rangeModelEpochRef.current
        })
      ) return;
      const container = containerRef.current;
      if (!container) {
        viewportTransactionRef.current.invalidate("missing-anchor");
        return;
      }
      const anchor = current.anchor;
      let shouldWrite = false;
      let target = container.scrollTop;
      let estimatedMount = false;
      let measured = viewportIntentRef.current.kind === "live-edge";
      if (viewportIntentRef.current.kind === "live-edge") {
        target = Math.max(0, container.scrollHeight - container.clientHeight);
        shouldWrite = Math.abs(target - container.scrollTop) > SCROLL_EDGE_TOLERANCE_PX;
      } else if (anchor) {
        const delta = measureAnchorDelta(container, anchor);
        if (delta !== null) {
          measured = true;
          if (pendingMeasurementCountRef.current > 0) return;
          target = container.scrollTop + delta;
          shouldWrite = Math.abs(delta) > VIEWPORT_ANCHOR_TOLERANCE_PX;
        } else if (virtualWindow.virtualized) {
          const anchorIndex = visibleRows.findIndex((row) => row.row_id === anchor.itemId);
          if (anchorIndex >= 0 && !current.estimateWritten) {
            viewportTransactionRef.current.markEstimateWritten(current.id);
            target = Math.max(0, viewportMetricsRef.current.listOffsetTop + (timelineHeightModel.offsets[anchorIndex] ?? 0) - anchor.offsetTop);
            shouldWrite = Math.abs(target - container.scrollTop) > VIEWPORT_ANCHOR_TOLERANCE_PX;
            estimatedMount = true;
          }
        }
      }
      if (estimatedMount) {
        viewportTransactionRef.current.markRangePrepared(current.id);
        if (shouldWrite) {
          runWithScrollWriteReason("projectionCompensation", () => { container.scrollTop = wholePixelScrollTop(target); }, current.id);
        }
        const previousRange = virtualRangeRef.current;
        const nextRange = commitVirtualRangeForMetrics(readViewportMetrics());
        if (virtualRangeEquals(previousRange, nextRange)) setViewportTransactionRevision((revision) => revision + 1);
        return;
      }
      if (!measured) {
        viewportTransactionRef.current.invalidate("missing-anchor");
        captureStableAnchor(container);
        updateViewportMetrics();
        reportViewportObservation();
        scheduleBackfillEvaluation("layout_settled");
        return;
      }
      if (virtualWindow.virtualized) {
        const previousRange = virtualRangeRef.current;
        const preparedRange = commitVirtualRangeForMetrics({ ...readViewportMetrics(), scrollTop: target });
        // Commit the target window and its measurements before the sole final
        // write. Its layout continuation runs before paint, not another owner.
        if (!virtualRangeEquals(previousRange, preparedRange)) {
          viewportTransactionRef.current.markRangePrepared(current.id);
          return;
        }
      }
      const delta = target - container.scrollTop;
      viewportTransactionRef.current.markSettled(current.id);
      if (shouldWrite) {
        runWithScrollWriteReason("projectionCompensation", () => { container.scrollTop = wholePixelScrollTop(target); }, current.id);
      }
      updateScrollDiagnostics((diagnostics) => recordTimelineScrollFrame(diagnostics, {
        scrollActivity: scrollActivityRef.current,
        viewportIntent: viewportIntentRef.current.kind === "live-edge" ? "liveEdge" : "freeScroll",
        userInputPending: userScrollInputPendingRef.current,
        virtualized: virtualWindow.virtualized,
        startIndex: virtualWindow.startIndex,
        endIndex: virtualWindow.endIndex,
        paddingTop: virtualWindow.paddingTop,
        paddingBottom: virtualWindow.paddingBottom,
        changedMeasuredRowCount: 0,
        heightDeltaAboveViewportPx: delta,
        heightDeltaInsideViewportPx: 0,
        heightDeltaBelowViewportPx: 0,
        anchorTopDeltaPx: delta
      }));
      if (viewportIntentRef.current.kind !== "live-edge") {
        const fresh = captureAnchor(container, viewportModel());
        const residual = anchor ? measureAnchorDelta(container, anchor) ?? 0 : 0;
        rememberStableAnchor(fresh ? { ...fresh, offsetTop: fresh.offsetTop - residual } : null, container);
      }
      updateViewportMetrics();
      reportViewportObservation();
      scheduleBackfillEvaluation("layout_settled");
    };
    viewportSettlementAttemptRef.current = attempt;
    viewportSettlementFrameRef.current = null;
    if (!transaction.rangePrepared) {
      if (viewportIntentRef.current.kind === "live-edge") {
        // A history prepend changes the virtual height before the next frame.
        // Settle the live edge in this layout pass so the old position is never painted.
        attempt();
        return;
      }
      let scheduled: TimelineScheduledFrame | null = null;
      const frame: TimelineScheduledFrame = { cancel: () => scheduled?.cancel() };
      viewportSettlementFrameRef.current = frame;
      scheduled = scheduleViewportFrame(() => {
        if (viewportSettlementFrameRef.current !== frame) return;
        viewportSettlementFrameRef.current = null;
        attempt();
      });
    }
  }, [
    captureStableAnchor,
    commitVirtualRangeForMetrics,
    deferPurePrepend,
    generation,
    measuredHeightVersion,
    projectionSnapshot,
    readViewportMetrics,
    rememberStableAnchor,
    reportViewportObservation,
    runWithScrollWriteReason,
    scheduleBackfillEvaluation,
    scheduleViewportFrame,
    timelineKeyHash,
    timelineHeightModel,
    updateScrollDiagnostics,
    updateViewportMetrics,
    viewportTransactionRevision,
    viewportModel,
    virtualWindow,
    visibleRows
  ]);

  // --- Anchor restoration: after React commits the prepend ---
  useLayoutEffect(() => {
    const container = containerRef.current;
    const activeRoomAnchor =
      roomTimelineRoomId === roomId ? sessionRoomScrollAnchorRef.current : null;
    const activeRoomAnchorSignature = activeRoomAnchor
      ? roomScrollAnchorSignature(roomId, activeRoomAnchor)
      : null;
    const roomAnchorAlreadyRestored =
      activeRoomAnchorSignature !== null &&
      restoredRoomScrollAnchorSignatureRef.current === activeRoomAnchorSignature;
    const emitRoomReentryDecision = (
      path: "dom" | "virtual_fallback" | "cleared_to_live_edge" | "live_edge",
      anchorIsLive: boolean
    ) => {
      if (
        initialLiveEdgeScrollKey === null ||
        roomReentryDiagnosticKeyRef.current === initialLiveEdgeScrollKey
      ) {
        return;
      }
      roomReentryDiagnosticKeyRef.current = initialLiveEdgeScrollKey;
      // #2626: a recreated renderer stays hidden until this first decision.
      webviewRecreateBoot.timelineRestored(viewportRestorePathFromReentry(path));
      emitDiagnosticLog(
        "timeline.scroll",
        `stage=room_reentry_restore session_mode=${roomReentrySessionModeRef.current} ` +
          `anchor_age=${roomReentryAnchorAgeRef.current} anchor_is_live=${String(anchorIsLive)} ` +
          `path=${path}`
      );
    };
    const emitFocusedTargetRestoreDecision = (
      path: "dom" | "virtual_fallback" | "pending",
      targetPresent: boolean
    ) => {
      const signature = `${initialLiveEdgeScrollKey ?? "none"}:${path}:${String(targetPresent)}`;
      if (lastFocusedTargetRestoreDiagnosticRef.current === signature) {
        return;
      }
      lastFocusedTargetRestoreDiagnosticRef.current = signature;
      if (path === "dom" || path === "virtual_fallback") {
        // #2626: a recreated renderer on a focused timeline stays hidden until
        // the focused target has been placed.
        webviewRecreateBoot.timelineRestored("anchor");
      }
      emitDiagnosticLog(
        "timeline.scroll",
        `stage=focused_target_restore path=${path} target_present=${String(targetPresent)}`
      );
    };
    let roomAnchorRestored = false;
    if (
      focusedTimelineTargetEventId !== null
    ) {
      // A Focused timeline is an event-addressed navigation result, not a
      // normal room entry. Its target owns the initial viewport even when the
      // focused window also contains newer events. Treating this key like a
      // room timeline would immediately move the viewport to the window's
      // live edge and make older Activity results appear blank.
      releaseViewportIntent();
      // Measuring the rows a placement reached can move the target out of the
      // visible band, so recenter it while the jump still owns the viewport.
      if (
        container &&
        jumpViewportControlRef.current &&
        focusedTargetPlacementAttemptsRef.current < FOCUSED_TARGET_PLACEMENT_ATTEMPTS
      ) {
        const mountedTarget = findTimelineEventNode(
          container,
          "activity",
          focusedTimelineTargetEventId
        );
        if (mountedTarget && !timelineRowInsideViewport(container, mountedTarget)) {
          focusedTargetPlacementAttemptsRef.current += 1;
          runWithScrollWriteReason("jumpToEvent", () => {
            centerTimelineRow(container, mountedTarget);
          });
          updateViewportMetrics();
          return;
        }
      }
      if (
        timelineInitialized &&
        items.length > 0 &&
        container &&
        initialLiveEdgeScrollKey !== null &&
        focusedTargetRestoreAppliedRef.current !== initialLiveEdgeScrollKey
      ) {
        jumpViewportControlRef.current = true;
        advanceViewportEpoch();
        const targetRow = findTimelineEventNode(
          container,
          "activity",
          focusedTimelineTargetEventId
        );
        if (targetRow) {
          runWithScrollWriteReason("jumpToEvent", () => {
            targetRow.scrollIntoView({ block: "center", inline: "nearest" });
          });
          focusedTargetRestoreAppliedRef.current = initialLiveEdgeScrollKey;
          initialLiveEdgeScrollAppliedRef.current = initialLiveEdgeScrollKey;
          focusedTargetPlacementAttemptsRef.current = 0;
          emitFocusedTargetRestoreDecision("dom", true);
          captureStableAnchor(container);
        } else {
          const targetIndex = visibleRows.findIndex(
            (row) => row.activity_event_id === focusedTimelineTargetEventId
          );
          if (targetIndex >= 0 && virtualWindow.virtualized) {
            // Rows outside the mounted window carry estimated heights, so one
            // placement can land short of the target. Commit the window it
            // reached (which re-runs this effect) and place again against the
            // re-measured offsets until the target row exists in the DOM.
            if (
              focusedTargetPlacementAttemptsRef.current <
              FOCUSED_TARGET_PLACEMENT_ATTEMPTS
            ) {
              focusedTargetPlacementAttemptsRef.current += 1;
              const targetTop = timelineHeightModel.offsets[targetIndex] ?? 0;
              const targetHeight = timelineItemHeightAtIndex(
                timelineHeightModel,
                targetIndex
              );
              jumpViewportControlRef.current = true;
              advanceViewportEpoch();
              runWithScrollWriteReason("jumpToEvent", () => {
                container.scrollTop = Math.max(
                  0,
                  viewportMetricsRef.current.listOffsetTop +
                    targetTop +
                    targetHeight / 2 -
                    container.clientHeight / 2
                );
              });
              updateViewportMetrics();
            } else {
              jumpViewportControlRef.current = false;
              emitFocusedTargetRestoreDecision("pending", true);
            }
          } else {
            jumpViewportControlRef.current = false;
            emitFocusedTargetRestoreDecision("pending", targetIndex >= 0);
          }
        }
      } else if (
        timelineInitialized &&
        items.length === 0 &&
        initialLiveEdgeScrollKey !== null &&
        roomReentryDiagnosticKeyRef.current !== initialLiveEdgeScrollKey
      ) {
        roomReentryDiagnosticKeyRef.current = initialLiveEdgeScrollKey;
        webviewRecreateBoot.timelineRestored("live_edge");
      }
    } else if (
      timelineInitialized &&
      items.length > 0 &&
      activeRoomAnchor &&
      activeRoomAnchorSignature !== null &&
      restoredRoomScrollAnchorSignatureRef.current !== activeRoomAnchorSignature
    ) {
      const restoreActiveRoomAnchor = () => {
        if (!container) {
          return false;
        }
        const restored = restoreRoomScrollAnchor(container, activeRoomAnchor);
        if (restored) {
          restoredRoomScrollAnchorSignatureRef.current = activeRoomAnchorSignature;
          roomScrollAnchorRestorePendingRef.current = false;
          initialLiveEdgeScrollAppliedRef.current = initialLiveEdgeScrollKey;
          sessionRoomScrollAnchorRef.current = null;
          pendingBackfillEvaluationRef.current = {
            trigger: "room_anchor_settled",
            genuineUserScroll: false
          };
        }
        return restored;
      };

      const anchorIsLive =
        initialRoomScrollAnchorPresentRef.current !== false &&
        canonicalTimelineContainsActivityEventId(items, activeRoomAnchor.event_id);
      if (anchorIsLive) {
        roomScrollAnchorRestorePendingRef.current = true;
        runWithScrollWriteReason("roomRestore", () => {
          roomAnchorRestored = restoreActiveRoomAnchor();
        });
        if (roomAnchorRestored) {
          emitRoomReentryDecision("dom", true);
        }
        if (
          !roomAnchorRestored &&
          container &&
          virtualWindow.virtualized &&
          roomTimelineRoomId === roomId
        ) {
          const anchorIndex = visibleRows.findIndex(
            (row) => row.activity_event_id === activeRoomAnchor.event_id
          );
          if (anchorIndex >= 0) {
            emitRoomReentryDecision("virtual_fallback", true);
            const anchorTop = timelineHeightModel.offsets[anchorIndex] ?? 0;
            const anchorHeight = timelineItemHeightAtIndex(timelineHeightModel, anchorIndex);
            const targetScrollTop =
              (activeRoomAnchor.edge ?? "top") === "bottom"
                ? viewportMetricsRef.current.listOffsetTop +
                  anchorTop +
                  anchorHeight -
                  container.clientHeight -
                  activeRoomAnchor.offset_px
                : viewportMetricsRef.current.listOffsetTop +
                  anchorTop -
                  activeRoomAnchor.offset_px;
            runWithScrollWriteReason("roomRestore", () => {
              container.scrollTop = Math.max(0, targetScrollTop);
            });
            scheduleScrollFollowUpFrame(() => {
              let roomAnchorRestoredInFrame = false;
              runWithScrollWriteReason("roomRestore", () => {
                roomAnchorRestoredInFrame = restoreActiveRoomAnchor();
                if (roomAnchorRestoredInFrame) {
                  updateViewportMetrics();
                  reportViewportObservation();
                }
              });
              if (!roomAnchorRestoredInFrame) {
                roomScrollAnchorRestorePendingRef.current = false;
              }
              updateViewportMetrics();
              reportViewportObservation();
              setProjectionSettlementRevision((current) => current + 1);
            });
            return;
          }
        }
        if (!roomAnchorRestored && !roomAnchorAlreadyRestored) {
          roomScrollAnchorRestorePendingRef.current = false;
        }
      } else if (container) {
        emitRoomReentryDecision("cleared_to_live_edge", false);
        sessionRoomScrollAnchorRef.current = null;
        setViewportIntentToLiveEdge();
        restoredRoomScrollAnchorSignatureRef.current = activeRoomAnchorSignature;
        initialLiveEdgeScrollAppliedRef.current = initialLiveEdgeScrollKey;
        runWithScrollWriteReason("roomRestore", () => {
          if (windowReachesLiveEndRef.current) scrollContainerToBottom(container);
        });
      }
    } else if (
      timelineInitialized &&
      items.length > 0 &&
      initialLiveEdgeScrollKey !== null &&
      initialLiveEdgeScrollAppliedRef.current !== initialLiveEdgeScrollKey &&
      // A reader who has taken the viewport keeps it: the opening placement can
      // first see a real height after they scrolled or after a prepend started
      // compensating them, and snapping then would throw that position away.
      stableAnchor() === null &&
      !roomAnchorAlreadyRestored &&
      !roomScrollAnchorRestorePendingRef.current
    ) {
      if (container) {
        emitRoomReentryDecision("live_edge", false);
        setViewportIntentToLiveEdge();
        runWithScrollWriteReason("liveEdge", () => {
          if (windowReachesLiveEndRef.current) scrollContainerToBottom(container);
        });
        // Only mark the live-edge scroll as applied once the content actually
        // overflows the viewport. If the first batch is too short to scroll,
        // leaving the ref unset lets later PushBack/PushFront growth re-enter
        // this branch and snap to the latest message on first launch.
        if (
          container.scrollHeight >
          container.clientHeight + SCROLL_EDGE_TOLERANCE_PX
        ) {
          initialLiveEdgeScrollAppliedRef.current = initialLiveEdgeScrollKey;
          // The DOM scrollHeight used above may be an underestimate before
          // variable-height rows are measured. Force a follow-up snap to the
          // new bottom once the measurement effect has actual heights.
          stickToBottomAfterMeasurementRef.current = windowReachesLiveEndRef.current;
        }
      }
    } else if (
      timelineInitialized &&
      items.length === 0 &&
      initialLiveEdgeScrollKey !== null &&
      roomReentryDiagnosticKeyRef.current !== initialLiveEdgeScrollKey
    ) {
      // #2626: an initialized empty room has no rows to scroll; reveal it
      // immediately instead of waiting for the 4 s timeout.
      roomReentryDiagnosticKeyRef.current = initialLiveEdgeScrollKey;
      webviewRecreateBoot.timelineRestored("live_edge");
    }
    if (stickToBottomAfterMeasurementRef.current) {
      if (container) {
        runWithScrollWriteReason("liveEdge", () => {
          if (windowReachesLiveEndRef.current) scrollContainerToBottom(container);
        });
      }
      stickToBottomAfterMeasurementRef.current = false;
    }
    if (
      container &&
      viewportIntentRef.current.kind === "live-edge" &&
      viewportTransactionRef.current.active() === null &&
      !roomScrollAnchorRestorePendingRef.current
    ) {
      applyViewportIntent();
    } else if (
      container &&
      viewportTransactionRef.current.active() === null &&
      !roomScrollAnchorRestorePendingRef.current &&
      !jumpViewportControlRef.current &&
      stableAnchor() === null
    ) {
      captureStableAnchor(container);
    }
    updateViewportMetrics();
    reportViewportObservation();
  }, [
    advanceViewportEpoch,
    applyViewportIntent,
    captureStableAnchor,
    stableAnchor,
    generation,
    emitDiagnosticLog,
    focusedTimelineTargetEventId,
    roomId,
    roomTimelineRoomId,
    initialLiveEdgeScrollKey,
    items,
    navigationSnapshot,
    reportViewportObservation,
    releaseViewportIntent,
    timelineHeightModel,
    timelineInitialized,
    updateViewportMetrics,
    virtualWindow.virtualized,
    visibleRows,
    runWithScrollWriteReason,
    scheduleBackfillEvaluation,
    scheduleScrollFollowUpFrame,
    setViewportIntentToLiveEdge,
    timelineKeyHash
  ]);

  useLayoutEffect(() => {
    if (
      presentationContext !== "thread" ||
      !initialTargetEventId ||
      !timelineInitialized ||
      initialThreadTargetRestoreAppliedRef.current === initialTargetEventId
    ) {
      return;
    }
    const container = containerRef.current;
    const targetRow = container
      ? findTimelineEventNode(container, "activity", initialTargetEventId)
      : null;
    if (targetRow) {
      runWithScrollWriteReason("jumpToEvent", () => {
        targetRow.scrollIntoView({ block: "center", inline: "nearest" });
      });
      initialThreadTargetRestoreAppliedRef.current = initialTargetEventId;
      return;
    }
    // The pane opens at the live edge, so a pinned reply above it is not
    // mounted. Place it through the height model the way the Focused path does,
    // bounded because a placement only lands short while rows are estimates.
    const targetIndex = visibleRows.findIndex(
      (row) => row.activity_event_id === initialTargetEventId
    );
    if (
      !container ||
      targetIndex < 0 ||
      focusedTargetPlacementAttemptsRef.current >= FOCUSED_TARGET_PLACEMENT_ATTEMPTS
    ) {
      return;
    }
    focusedTargetPlacementAttemptsRef.current += 1;
    const targetTop = timelineHeightModel.offsets[targetIndex] ?? 0;
    const targetHeight = timelineItemHeightAtIndex(timelineHeightModel, targetIndex);
    jumpViewportControlRef.current = true;
    advanceViewportEpoch();
    runWithScrollWriteReason("jumpToEvent", () => {
      container.scrollTop = Math.max(
        0,
        viewportMetricsRef.current.listOffsetTop +
          targetTop +
          targetHeight / 2 -
          container.clientHeight / 2
      );
    });
    updateViewportMetrics();
  }, [
    advanceViewportEpoch,
    initialTargetEventId,
    items,
    presentationContext,
    runWithScrollWriteReason,
    timelineHeightModel,
    timelineInitialized,
    updateViewportMetrics,
    virtualWindow.virtualized,
    visibleRows
  ]);

  // #1981: Core settled a reply-quote jump on a row this live view already
  // shows. Scroll it into view once per navigation generation. The row is
  // matched by its content event. Core read its own display window, which can run
  // ahead of the diffs applied here, so a missing row is retried as items
  // arrive, a bounded number of times, and otherwise left alone: the view never
  // repairs navigation state.
  useLayoutEffect(() => {
    if (
      inPlaceTargetEventId === null ||
      inPlaceTargetGeneration === null ||
      !timelineInitialized ||
      inPlaceTargetAppliedRef.current === inPlaceTargetGeneration
    ) {
      return;
    }
    if (inPlaceTargetAttemptsRef.current.generation !== inPlaceTargetGeneration) {
      inPlaceTargetAttemptsRef.current = { generation: inPlaceTargetGeneration, attempts: 0 };
      inPlaceTargetSettledModelRef.current = null;
    }
    const container = containerRef.current;
    if (!container) {
      return;
    }
    if (
      inPlaceTargetAttemptsRef.current.attempts > 0 &&
      !jumpViewportControlRef.current
    ) {
      // The reader scrolled away from the settle, so the jump is over. Nothing
      // here may take the viewport back on a later item or measurement change.
      inPlaceTargetAppliedRef.current = inPlaceTargetGeneration;
      return;
    }
    if (inPlaceTargetAttemptsRef.current.attempts >= FOCUSED_TARGET_PLACEMENT_ATTEMPTS) {
      inPlaceTargetAppliedRef.current = inPlaceTargetGeneration;
      return;
    }
    const targetRow = findTimelineEventNode(container, "content", inPlaceTargetEventId);
    if (targetRow) {
      const placed = inPlaceTargetAttemptsRef.current.attempts > 0;
      if (placed && timelineRowFullyInsideViewport(container, targetRow)) {
        // #1987: the row is reached only once its whole box is inside the band,
        // and only against a layout that has stopped moving: the height commit
        // this jump defers can still move it, so the verdict waits for the model
        // to hold still between two runs.
        if (inPlaceTargetSettledModelRef.current === timelineHeightModel) {
          inPlaceTargetAppliedRef.current = inPlaceTargetGeneration;
        } else {
          inPlaceTargetSettledModelRef.current = timelineHeightModel;
        }
        return;
      }
      const firstPlacement = !placed;
      inPlaceTargetAttemptsRef.current.attempts += 1;
      releaseViewportIntent();
      jumpViewportControlRef.current = true;
      advanceViewportEpoch();
      runWithScrollWriteReason("jumpToEvent", () => {
        if (firstPlacement) {
          targetRow.scrollIntoView({ block: "center", inline: "nearest" });
        } else {
          // The measurement a jump defers moves the row again, so it is recentred
          // against the band, the same correction the focused context makes.
          centerTimelineRow(container, targetRow);
        }
      });
      captureStableAnchor(container);
      updateViewportMetrics();
      return;
    }
    // A virtualized row outside the mounted range: place it from the height model.
    // A row missing from the display window placed nothing, so it spends no
    // attempt: the retries must survive until it joins the mounted window (Core's
    // window can run ahead of the diffs applied here).
    const targetIndex = visibleRows.findIndex(
      (row) => row.content_event_id === inPlaceTargetEventId
    );
    if (targetIndex < 0) {
      return;
    }
    inPlaceTargetAttemptsRef.current.attempts += 1;
    const targetTop = timelineHeightModel.offsets[targetIndex] ?? 0;
    const targetHeight = timelineItemHeightAtIndex(timelineHeightModel, targetIndex);
    releaseViewportIntent();
    jumpViewportControlRef.current = true;
    advanceViewportEpoch();
    runWithScrollWriteReason("jumpToEvent", () => {
      container.scrollTop = Math.max(
        0,
        viewportMetricsRef.current.listOffsetTop +
          targetTop +
          targetHeight / 2 -
          container.clientHeight / 2
      );
    });
    updateViewportMetrics();
  }, [
    advanceViewportEpoch,
    captureStableAnchor,
    inPlaceTargetEventId,
    inPlaceTargetGeneration,
    items,
    releaseViewportIntent,
    runWithScrollWriteReason,
    timelineHeightModel,
    timelineInitialized,
    updateViewportMetrics,
    virtualWindow.virtualized,
    visibleRows
  ]);

  useLayoutEffect(() => {
    if (!virtualWindow.virtualized) {
      mountedItemDomIdsRef.current = new Set();
      return;
    }
    const list = listRef.current;
    if (!list) {
      mountedItemDomIdsRef.current = new Set();
      return;
    }
    if (containerRef.current && userScrollInputPendingRef.current) viewportTransactionRef.current.accountForInput(containerRef.current.scrollTop);
    if (containerRef.current && stableAnchor() === null &&
        viewportTransactionRef.current.active() === null && viewportIntentRef.current.kind === "free-scroll" &&
        !jumpViewportControlRef.current && !roomScrollAnchorRestorePendingRef.current) {
      captureStableAnchor(containerRef.current);
    }
    // #1890: the resident set bounds the cache. Dropping an entry cannot change
    // the model — `heightsFor` only reports the rows it is handed — so it is
    // memory hygiene, not a commit.
    rowHeights.retainResident(visibleRowsRef.current);
    const changedRowIds: string[] = [];
    /** Physical heights of this pass, for the frozen estimate below. */
    const passHeights: number[] = [];
    const nodes = Array.from(list.querySelectorAll<HTMLElement>(".timeline-item-frame"));
    if (nodes.length === 0) {
      mountedItemDomIdsRef.current = new Set();
      return;
    }
    const listWidth = list.clientWidth ?? 0;
    const mountedDomIds = new Set<string>();
    for (const node of nodes) {
      const domId =
        node.dataset["frameItemId"] ??
        node.querySelector<HTMLElement>("[data-item-id]")?.dataset["itemId"];
      if (!domId) {
        continue;
      }
      mountedDomIds.add(domId);
      const row = visibleRowsByIdRef.current.get(domId);
      if (!row) {
        continue;
      }
      // Recorded on every pass, so recency follows the viewport; only a height
      // that actually moved is a model change.
      const physicalHeight = node.getBoundingClientRect().height;
      if (frozenEstimateRef.current?.timelineKeyHash !== timelineKeyHash) {
        passHeights.push(physicalHeight);
      }
      if (rowHeights.record(row, physicalHeight, listWidth)) {
        changedRowIds.push(domId);
      }
    }
    mountedItemDomIdsRef.current = mountedDomIds;
    // #1890 §2.3: the first pass of an open that measured anything fixes the
    // estimate every unmeasured row will carry for the rest of it.
    if (
      frozenEstimateRef.current?.timelineKeyHash !== timelineKeyHash &&
      passHeights.length > 0
    ) {
      const frozen = {
        timelineKeyHash,
        height: freezeEstimatedItemHeight(passHeights)
      };
      frozenEstimateRef.current = frozen;
      setFrozenEstimate(frozen);
    }
    const changedRows = changedRowIds.length;
    const nextHeights = rowHeights.heightsFor(visibleRowsRef.current);
    let heightsToCommit = nextHeights;
    if (
      changedRows === 0 &&
      !rowHeightsUnpublished(nextHeights, committedHeightsRef.current)
    ) {
      return;
    }
    let deferredBelowAnchor: HeightChangesByAnchor | null = null;
    if (scrollActivityRef.current === "active" && !viewportTransactionRef.current.active()?.rangePrepared) {
      // #1890 §2.2: a corrected height above the anchor moves the reader, so it
      // lands in this pass together with the anchor compensation. Rows at or
      // after the anchor only shift the extent below it and may wait for the
      // scroll to settle.
      // The same anchor the compensation below can act on: a jump or a pending
      // room restore owns the viewport and has its own placement, so a correction
      // that moves the reader has to wait for the idle commit there.
      const heldAnchor =
        viewportIntentRef.current.kind === "free-scroll" &&
        !jumpViewportControlRef.current &&
        !roomScrollAnchorRestorePendingRef.current
          ? viewportTransactionRef.current.active()?.anchor ?? stableAnchor()
          : null;
      const anchorIndex = heldAnchor
        ? visibleRowsRef.current.findIndex((row) => row.row_id === heldAnchor.itemId)
        : -1;
      // Only a height that actually moved is a correction; a row measured for
      // the first time at the estimate changes nothing.
      // The fallback this pass compares against, not the state: in the pass that
      // freezes, `virtualItemHeight` still carries the previous value.
      const modelFallback =
        frozenEstimateRef.current?.timelineKeyHash === timelineKeyHash
          ? frozenEstimateRef.current.height
          : TIMELINE_ESTIMATED_ITEM_HEIGHT_PX;
      const movedRowIds = changedRowIds.filter(
        (rowId) =>
          (committedHeightsRef.current.get(rowId) ?? modelFallback) !==
          nextHeights.get(rowId)
      );
      const partition = partitionHeightChangesByAnchor(
        visibleRowsRef.current,
        movedRowIds,
        anchorIndex
      );
      if (partition.above.length > 0) {
        heightsToCommit = new Map(nextHeights);
        for (const rowId of partition.below) {
          const previousHeight = committedHeightsRef.current.get(rowId);
          if (previousHeight === undefined) heightsToCommit.delete(rowId);
          else heightsToCommit.set(rowId, previousHeight);
        }
        deferredBelowAnchor = partition;
      } else {
      // The heights are already recorded; only the commit waits for the scroll to
      // settle. A reset in between zeroes the count, and the next pass notices that
      // the model is behind via `residentHeightsUnpublished`.
      pendingMeasurementCountRef.current += changedRows;
      const userInputPending =
        pendingScrollFrameUserInputRef.current || userScrollInputPendingRef.current;
      updateScrollDiagnostics((current) =>
        recordTimelineScrollFrame(current, {
          scrollActivity: "active",
          viewportIntent:
            viewportIntentRef.current.kind === "live-edge" ? "liveEdge" : "freeScroll",
          userInputPending,
          virtualized: virtualWindow.virtualized,
          startIndex: virtualWindow.startIndex,
          endIndex: virtualWindow.endIndex,
          paddingTop: virtualWindow.paddingTop,
          paddingBottom: virtualWindow.paddingBottom,
          changedMeasuredRowCount: pendingMeasurementCountRef.current,
          heightDeltaAboveViewportPx: 0,
          heightDeltaInsideViewportPx: 0,
          heightDeltaBelowViewportPx: 0,
          anchorTopDeltaPx: 0
        })
      );
      return;
      }
    }
    const container = containerRef.current;
    const measuredAtBottom = Boolean(windowReachesLiveEndRef.current && container && readerAtLiveEnd(container));
    stickToBottomAfterMeasurementRef.current = measuredAtBottom;
    if (measuredAtBottom) {
      setViewportIntentToLiveEdge();
    }
    const heightAnchor =
      container &&
      viewportIntentRef.current.kind === "free-scroll" &&
      !jumpViewportControlRef.current &&
      !roomScrollAnchorRestorePendingRef.current
        ? stableAnchor()
        : null;
    const activeTransaction = viewportTransactionRef.current.active();
    if (
      activeTransaction &&
      activeTransaction.key === timelineKeyHashRef.current &&
      activeTransaction.generation === generation
    ) {
      viewportTransactionRef.current.markMeasurementPending(
        activeTransaction.id,
        rangeModelEpochRef.current + 1
      );
    } else if (heightAnchor) {
      const transaction = viewportTransactionRef.current.join({
        key: timelineKeyHashRef.current,
        generation,
        anchor: heightAnchor,
        scrollTop: container?.scrollTop ?? 0,
        phase: "waiting-measurement",
        layoutRevision: rangeModelEpochRef.current + 1
      });
      viewportTransactionRef.current.markMeasurementPending(transaction.id, rangeModelEpochRef.current + 1);
    }
    committedHeightsRef.current = heightsToCommit;
    if (deferredBelowAnchor) {
      pendingMeasurementCountRef.current += deferredBelowAnchor.below.length;
    }
    updateScrollDiagnostics((current) =>
      recordTimelineScrollHeightCommit(current, "initial")
    );
    setMeasuredHeightVersion((current) => current + 1);
  }, [
    captureStableAnchor,
    generation,
    readerAtLiveEnd,
    setViewportIntentToLiveEdge,
    stableAnchor,
    updateScrollDiagnostics,
    virtualWindow.endIndex,
    virtualWindow.paddingBottom,
    virtualWindow.paddingTop,
    virtualWindow.startIndex,
    virtualWindow.virtualized,
    viewportTransactionRevision,
    visibleItems
  ]);

  // Mounted-window measurement above must acknowledge its model commit before
  // the same transaction performs its final DOM correction, before paint.
  // A settlement armed by this commit settles here too, after this commit's
  // measurement pass (#278): its projection or measured rows are already laid
  // out, so the reader has moved in this layout pass. The scheduled frame is a
  // retry, not the settlement. Input cancels it before it runs, and a commit made
  // inside a rendering update (the scroll frame's range commit) gets a frame that
  // runs only after this one has been painted with the reader displaced.
  useLayoutEffect(() => {
    const active = viewportTransactionRef.current.active();
    if (active?.rangePrepared || (active?.projectionCommitted && viewportSettlementFrameRef.current !== null)) {
      viewportSettlementAttemptRef.current?.();
    }
  });

  const requestTimelineBackfill = useCallback(
    (
      demand: TimelineBackfillDemand,
      trigger: TimelineBackfillEvaluationTrigger,
      metrics: TimelineBackfillMetrics
    ): boolean => {
      if (backfillRequestEpochRef.current !== null) {
        return false;
      }
      const epoch: TimelineBackfillRequestEpoch = {
        id: nextBackfillRequestEpochRef.current,
        timelineKeyHash,
        demand,
        paginatingReceived: false,
        projectionObserved: false,
        terminalReceived: false
      };
      nextBackfillRequestEpochRef.current += 1;
      backfillRequestEpochRef.current = epoch;
      backfillRetryFenceRef.current = null;

      if (demand === "underfilled") {
        emitDiagnosticLog(
          "timeline.backfill",
          `stage=request trigger=underfilled_initial items=${items.length} scroll_height_px=${metrics.scrollHeight} client_height_px=${metrics.clientHeight} overflow_px=${Math.max(0, metrics.scrollHeight - metrics.clientHeight)} projected_height_px=${metrics.projectedContentHeight} auto_load=true state=${paginationStateDiagnosticLabel(backwardState)}`
        );
      } else {
        emitDiagnosticLog(
          "timeline.backfill",
          `stage=request trigger=${trigger === "user_scroll" ? "scroll" : trigger} scroll_top_px=${metrics.scrollTop} threshold_px=${metrics.threshold} max_scroll_top_px=${metrics.maxScrollTop} auto_load=true`
        );
      }

      void transport.paginateBackwards(timelineKeyRef.current).catch(() => {
        if (backfillRequestEpochRef.current?.id !== epoch.id) {
          return;
        }
        backfillRequestEpochRef.current = null;
        armExternalTransitionFence();
        emitDiagnosticLog(
          "timeline.backfill",
          `stage=failed trigger=${trigger} reason=transport`
        );
      });
      return true;
    },
    [
      armExternalTransitionFence,
      backwardState,
      emitDiagnosticLog,
      items.length,
      timelineKeyHash,
      transport
    ]
  );

  const evaluateAndMaybeRequestBackfill = useCallback(
    (
      trigger: TimelineBackfillEvaluationTrigger,
      genuineUserScroll = false
    ) => {
      const container = containerRef.current;
      if (!container) {
        return;
      }
      const clientHeight = Math.round(container.clientHeight);
      const scrollHeight = Math.round(container.scrollHeight);
      const scrollTop = Math.round(container.scrollTop);
      const listOffsetTop = listContentOffsetTop();
      const residentScrollTop = scrollTop - listOffsetTop;
      const projectedContentHeight = Math.round(timelineHeightModel.totalHeight);
      const maxScrollTop = Math.max(0, scrollHeight - clientHeight);
      const threshold = timelineBackfillThreshold(clientHeight);
      const projectionSettled = viewportTransactionRef.current.active() === null;
      const physicalVirtualLayoutSettled = !(
        virtualWindow.virtualized &&
        projectedContentHeight > clientHeight + SCROLL_EDGE_TOLERANCE_PX &&
        scrollHeight <= clientHeight + SCROLL_EDGE_TOLERANCE_PX
      );
      const evaluation = evaluateTimelineBackfill({
        trigger,
        initialized: timelineKeyState !== undefined,
        awaitingResync: timelineKeyState?.awaitingResync ?? false,
        suppressPaginationUi,
        automaticBackfillEligible,
        paginationState: backwardState,
        requestInFlight: backfillRequestEpochRef.current !== null,
        retryBlocked: backfillRetryFenceRef.current !== null,
        projectionSettled,
        virtualLayoutSettled:
          physicalVirtualLayoutSettled &&
          virtualRangeEquals(virtualRangeRef.current, virtualRange),
        anchorSettled:
          viewportTransactionRef.current.active() === null &&
          !roomScrollAnchorRestorePendingRef.current,
        // #1890 §2.4: the rows above the viewport are what the reader's distance
        // is made of, so their measurements have to be in the model first. Outside
        // the prefetch distance no request can follow, so the scan is skipped.
        measurementSettledAbove:
          residentScrollTop > threshold ||
          rowHeightsSettledAbove(
            rowHeights,
            visibleRowsRef.current,
            timelineIndexAtOffset(timelineHeightModel.offsets, residentScrollTop),
            committedHeightsRef.current
          ),
        itemCount: items.length,
        projectedContentHeight,
        clientHeight,
        scrollHeight,
        scrollTop,
        listOffsetTop,
        nearTopThreshold: threshold,
        genuineUserScroll
      });
      const demand = evaluation.kind === "idle" ? null : evaluation.demand;
      const reason = evaluation.kind === "request" ? null : evaluation.reason;
      const metricBucket = (value: number) => Math.max(0, Math.round(value / 100) * 100);
      const diagnosticSignature = [
        trigger,
        evaluation.kind,
        demand ?? "none",
        reason ?? "eligible",
        paginationStateDiagnosticLabel(backwardState),
        metricBucket(projectedContentHeight),
        metricBucket(clientHeight),
        metricBucket(scrollHeight),
        metricBucket(scrollTop),
        backfillRequestEpochRef.current?.id ?? "none"
      ].join("\u0000");
      if (lastBackfillEvaluationDiagnosticSignatureRef.current !== diagnosticSignature) {
        lastBackfillEvaluationDiagnosticSignatureRef.current = diagnosticSignature;
        emitDiagnosticLog(
          "timeline.backfill_evaluation",
          `trigger=${trigger} decision=${evaluation.kind} demand=${demand ?? "none"} reason=${reason ?? "none"} items=${items.length} projected_height_bucket=${metricBucket(projectedContentHeight)} client_height_bucket=${metricBucket(clientHeight)} scroll_height_bucket=${metricBucket(scrollHeight)} scroll_top_bucket=${metricBucket(scrollTop)} state=${paginationStateDiagnosticLabel(backwardState)} request_epoch=${backfillRequestEpochRef.current?.id ?? "none"}`
        );
      }
      if (evaluation.kind !== "request") {
        return;
      }
      requestTimelineBackfill(evaluation.demand, trigger, {
        scrollTop,
        scrollHeight,
        clientHeight,
        projectedContentHeight,
        threshold: Math.round(threshold),
        maxScrollTop: Math.round(maxScrollTop)
      });
    },
    [
      automaticBackfillEligible,
      backwardState,
      emitDiagnosticLog,
      items.length,
      listContentOffsetTop,
      requestTimelineBackfill,
      suppressPaginationUi,
      timelineHeightModel.totalHeight,
      timelineKeyState,
      virtualItemHeight,
      virtualRange,
      virtualWindow.virtualized
    ]
  );
  evaluateAndMaybeRequestBackfillRef.current = evaluateAndMaybeRequestBackfill;

  const evaluateForwardFill = useCallback(
    (genuineUserScroll: boolean) => {
      const paginateForwards = transport.paginateForwards;
      const container = containerRef.current;
      if (focusedTimelineTargetEventId === null || !paginateForwards || !container) {
        return;
      }
      const clientHeight = Math.round(container.clientHeight);
      const scrollHeight = Math.round(container.scrollHeight);
      const scrollTop = Math.round(container.scrollTop);
      const shouldRequest = shouldRequestTimelineForwardFill({
        initialized: timelineKeyState !== undefined,
        awaitingResync: timelineKeyState?.awaitingResync ?? false,
        paginationState: forwardState,
        requestInFlight: forwardFillRequestKeyRef.current !== null,
        projectionSettled: viewportTransactionRef.current.active() === null,
        genuineUserScroll,
        clientHeight,
        scrollHeight,
        scrollTop,
        nearBottomThreshold: timelineBackfillThreshold(clientHeight)
      });
      if (!shouldRequest) {
        return;
      }
      const requestKey = timelineKeyHash;
      forwardFillRequestKeyRef.current = requestKey;
      emitDiagnosticLog(
        "timeline.forward_fill",
        `stage=request scroll_top_px=${scrollTop} scroll_height_px=${scrollHeight} client_height_px=${clientHeight} state=${paginationStateDiagnosticLabel(forwardState)}`
      );
      void paginateForwards(timelineKeyRef.current).catch(() => {
        if (forwardFillRequestKeyRef.current === requestKey) {
          forwardFillRequestKeyRef.current = null;
        }
        emitDiagnosticLog("timeline.forward_fill", "stage=failed reason=transport");
      });
    },
    [
      emitDiagnosticLog,
      focusedTimelineTargetEventId,
      forwardState,
      timelineKeyHash,
      timelineKeyState,
      transport
    ]
  );
  const evaluateForwardFillRef = useRef(evaluateForwardFill);
  evaluateForwardFillRef.current = evaluateForwardFill;
  // A page requested from a replaced actor never reports a terminal.
  useLayoutEffect(() => {
    forwardFillRequestKeyRef.current = null;
  }, [generation, timelineKeyHash]);
  useLayoutEffect(() => {
    evaluateForwardFillRef.current(false);
  }, [forwardState, generation, items.length, projectionSettlementRevision, timelineInitialized]);
  const reportViewportObservationRef = useRef(reportViewportObservation);
  reportViewportObservationRef.current = reportViewportObservation;
  // The end, or its final page (whose diffs may follow the terminal), can
  // arrive while the reader already rests at the focused bottom; re-measure
  // so the live return does not wait for another scroll.
  useLayoutEffect(() => {
    if (forwardState === "EndReached") reportViewportObservationRef.current();
  }, [forwardState, items.length]);

  useLayoutEffect(() => {
    const pending = pendingBackfillEvaluationRef.current;
    pendingBackfillEvaluationRef.current = null;
    evaluateAndMaybeRequestBackfill(
      pending?.trigger ?? "layout_settled",
      pending?.genuineUserScroll ?? false
    );
  }, [
    evaluateAndMaybeRequestBackfill,
    generation,
    projectionSettlementRevision,
    timelineInitialized
  ]);
  const onTimelineScroll = useCallback(() => {
    const container = containerRef.current;
    const hadInputIntent = userScrollInputPendingRef.current;
    const isProgrammaticEcho = Boolean(
      container && viewportTransactionRef.current.isProgrammaticEcho({
        key: timelineKeyHashRef.current,
        generation,
        hasPendingInput: hadInputIntent,
        scrollTop: container.scrollTop,
        scrollHeight: container.scrollHeight
      })
    );
    // Layout can clamp scrollTop and deliver a delayed scroll notification.
    // Without input intent, that must not cancel a pending live-edge resize
    // correction. Free-scroll observations still account for momentum/input.
    const invalidatesViewport = hadInputIntent || viewportIntentRef.current.kind !== "live-edge";
    if (!isProgrammaticEcho && invalidatesViewport) {
      advanceViewportEpoch();
      suppressScrollAnchorCaptureRef.current = false;
      noteUserViewportInput();
      markScrollActivityActive();
      if (viewportTransactionRef.current.active()) setViewportTransactionRevision((revision) => revision + 1);
    }
    const userInputPending = hadInputIntent || !isProgrammaticEcho;
    const actuallyAtBottom = Boolean(windowReachesLiveEndRef.current && container && isScrolledToBottom(container));
    if (userInputPending && actuallyAtBottom) {
      setViewportIntentToLiveEdge();
      if (isProgrammaticEcho) {
        userScrollInputPendingRef.current = false;
      }
    }
    const isUserDrivenScroll = hadInputIntent && !isProgrammaticEcho;
    pendingScrollFrameUserInputRef.current =
      pendingScrollFrameUserInputRef.current || isUserDrivenScroll;
    if (!isProgrammaticEcho && container) {
      const atBottom = actuallyAtBottom;
      if (isUserDrivenScroll) {
        // A genuine user scroll takes viewport control back from any jump.
        jumpViewportControlRef.current = false;
        if (atBottom) {
          setViewportIntentToLiveEdge();
        } else {
          releaseViewportIntent();
          const captured = captureRoomScrollAnchor(container, viewportModel());
          if (captured) {
            timelineViewportSessionMemory.set(timelineKeyHash, {
              mode: "anchor",
              anchor: {
                ...captured,
                updated_at_ms: Date.now()
              }
            });
          }
        }
        userScrollInputPendingRef.current = false;
      }
      // In free-scroll, remember the first-visible anchor synchronously (not in
      // the range-gated frame below) so the ResizeObserver can restore it when
      // an above-viewport row resizes under `overflow-anchor: none`. Skip while
      // a jump owns the viewport so its re-centering is not fought.
      if (
        viewportIntentRef.current.kind !== "live-edge" &&
        !jumpViewportControlRef.current &&
        viewportTransactionRef.current.active() === null
      ) {
        captureStableAnchor(container);
      }
    }
    if (pendingScrollFrameRef.current === null) {
      const frameTimelineKeyHash = timelineKeyHash;
      const frameRangeModelEpoch = rangeModelEpochRef.current;
      pendingScrollFrameRef.current = scheduleViewportFrame(() => {
        pendingScrollFrameRef.current = null;
        const userInputPending = pendingScrollFrameUserInputRef.current;
        pendingScrollFrameUserInputRef.current = false;
        if (
          timelineKeyHashRef.current !== frameTimelineKeyHash ||
          rangeModelEpochRef.current !== frameRangeModelEpoch
        ) {
          return;
        }
        const metrics = readViewportMetrics();
        const previousRange = virtualRangeRef.current;
        // #1890: a range committed from a rAF lands in React's default lane and
        // is rendered after paint, so the frame shows the old window at the new
        // scrollTop — a one-frame gap at the trailing edge the reader can see
        // while scrolling. Commit it in this frame instead, as the
        // ResizeObserver path above already does for the same reason.
        const nextRange = flushSync(() => commitVirtualRangeForMetrics(metrics));
        if (!virtualRangeEquals(previousRange, nextRange)) {
          // The jump remounted the window, so the rows under the viewport are
          // different DOM nodes now and no row was observed while the old
          // window was still mounted. Report once the new rows exist.
          scheduleScrollFollowUpFrame(() => {
            reportViewportObservation();
          });
        }
        updateScrollDiagnostics((current) =>
          recordTimelineScrollFrame(current, {
            scrollActivity: "active",
            viewportIntent:
              viewportIntentRef.current.kind === "live-edge" ? "liveEdge" : "freeScroll",
            userInputPending,
            virtualized: nextRange.virtualized,
            startIndex: nextRange.startIndex,
            endIndex: nextRange.endIndex,
            paddingTop: nextRange.paddingTop,
            paddingBottom: nextRange.paddingBottom,
            changedMeasuredRowCount: 0,
            heightDeltaAboveViewportPx: 0,
            heightDeltaInsideViewportPx: 0,
            heightDeltaBelowViewportPx: 0,
            anchorTopDeltaPx: 0
          })
        );
      });
    }
    if (!isProgrammaticEcho) {
      reportViewportObservation();
      if (isUserDrivenScroll) {
        if (backfillRetryFenceRef.current === "external_transition") {
          backfillRetryFenceRef.current = null;
          cancelBackfillFenceAutoRetry(backfillFenceAutoRetryRef.current, true);
        }
      }
      evaluateAndMaybeRequestBackfillRef.current("user_scroll", isUserDrivenScroll);
      evaluateForwardFillRef.current(isUserDrivenScroll);
      persistViewportAnchor({ deferUntilScrollSettles: true });
    }
  }, [
    advanceViewportEpoch,
    captureStableAnchor,
    generation,
    setViewportIntentToLiveEdge,
    markScrollActivityActive,
    noteUserViewportInput,
    persistViewportAnchor,
    readViewportMetrics,
    reportViewportObservation,
    releaseViewportIntent,
    timelineKeyHash,
    commitVirtualRangeForMetrics,
    scheduleScrollFollowUpFrame,
    scheduleViewportFrame,
    updateScrollDiagnostics,
    viewportModel
  ]);
  // #1916: at the top, input that asks for older history scrolls nothing, so
  // no `scroll` event follows to carry it to the backfill policy. Evaluate it
  // here as the genuine user scroll it is; otherwise a request fenced on "a new
  // user scroll" (a failed or empty page) can never retry while the reader
  // keeps asking for more.
  const requestOlderHistoryFromInputAtTop = useCallback(() => {
    const container = containerRef.current;
    if (!container || container.scrollTop > 0) return;
    if (backfillRetryFenceRef.current === "external_transition") {
      backfillRetryFenceRef.current = null;
      cancelBackfillFenceAutoRetry(backfillFenceAutoRetryRef.current, true);
    }
    evaluateAndMaybeRequestBackfillRef.current("user_scroll", true);
  }, []);
  const onTimelineWheel = useCallback(
    (event: ReactWheelEvent<HTMLDivElement>) => {
      markUserScrollInput({ keepLiveEdgeAtBottom: event.deltaY > 0 });
      if (event.deltaY < 0) requestOlderHistoryFromInputAtTop();
    },
    [markUserScrollInput, requestOlderHistoryFromInputAtTop]
  );
  // Linux WebKitGTK touchpad resampling. Each resampled step is the reader's
  // own wheel input: it is marked exactly as a wheel event is before the page
  // moves, so viewport ownership, live-edge release and top-of-history demand
  // treat it like native scrolling.
  //
  // The step also commits the virtual window before the frame paints, with the
  // same `flushSync(commitVirtualRangeForMetrics(..))` the native scroll frame
  // runs (`onTimelineScroll`'s scheduled frame). The `flushSync` is what makes
  // it a before-the-paint commit: `commitVirtualRangeForMetrics` ends in a
  // `setVirtualRange`, and a plain state update from an animation frame is
  // flushed in a later task, which lets a frame paint the stale window first.
  // That is one frame of spacer after a large catch-up step.
  //
  // Native scrolling gets the window for free: the scroll event runs before the
  // animation-frame callbacks, so its frame commits the new scrollTop and paints
  // in the same frame. A resampled write happens *inside* a frame, so its own
  // scroll event's commit frame would land behind the next resampled step — and
  // that step's `markUserScrollInput` runs `advanceViewportEpoch`, which calls
  // `cancelPendingScrollFrame`, so the pending commit is dropped every frame.
  // Without this commit a continuous swipe never moves the mounted window and
  // the reader scrolls into unmounted spacer (white blocks).
  //
  // The window can still sit on the transaction's anchor for a frame after a
  // resampled step, because `commitVirtualRangeForMetrics` keeps a prepared
  // window around its anchor while a viewport transaction is active, and the
  // settlement frame drops it (`advanceViewportEpoch` cancels it). That is the
  // same behaviour native scrolling has, not a new one: the anchor is what keeps
  // the reader's content from jumping, so this defers a window move by a frame
  // rather than losing it.
  const commitResampledScrollWindow = useCallback(() => {
    flushSync(() => commitVirtualRangeForMetrics(readViewportMetrics()));
  }, [commitVirtualRangeForMetrics, readViewportMetrics]);
  const touchpadInputRef = useRef({
    markUserScrollInput,
    requestOlderHistoryFromInputAtTop,
    commitResampledScrollWindow
  });
  touchpadInputRef.current = {
    markUserScrollInput,
    requestOlderHistoryFromInputAtTop,
    commitResampledScrollWindow
  };
  useEffect(() => {
    const container = containerRef.current;
    if (!touchpadScrollResampling || !container) return;
    const resampler = new TouchpadScrollResampler();
    touchpadResamplerRef.current = resampler;
    let frame: number | null = null;
    let subPixelCarry = 0;
    const applyStep = (step: number): boolean => {
      const input = touchpadInputRef.current;
      input.markUserScrollInput({ keepLiveEdgeAtBottom: step > 0 });
      // WebKit keeps scrollTop in whole pixels: carry the remainder so slow
      // movement is not rounded away, and treat a clamped write as an edge.
      const desired = container.scrollTop + subPixelCarry + step;
      container.scrollTop = desired;
      subPixelCarry = desired - container.scrollTop;
      if (step < 0) input.requestOlderHistoryFromInputAtTop();
      if (Math.abs(subPixelCarry) >= 1) {
        // The write was clamped at an edge: the page did not move, so there is no
        // new window to commit.
        subPixelCarry = 0;
        return false;
      }
      input.commitResampledScrollWindow();
      return true;
    };
    const runFrame = (now: number) => {
      frame = null;
      const { step } = resampler.frame(now);
      if (step !== 0 && !applyStep(step)) resampler.stopFling();
      if (resampler.active) frame = window.requestAnimationFrame(runFrame);
      else subPixelCarry = 0;
    };
    const onWheel = (event: WheelEvent) => {
      if (
        event.ctrlKey ||
        event.deltaMode !== WheelEvent.DOM_DELTA_PIXEL ||
        Math.abs(event.deltaX) > Math.abs(event.deltaY)
      ) {
        return;
      }
      // A gesture the timeline already owns stays with it; a new one that
      // starts over a nested scroller that can still move belongs to it.
      if (!resampler.active && nestedScrollerTakesWheel(event.target, container, event.deltaY)) return;
      // The event's own time (WebKitGTK takes it from the compositor event), so
      // input delivered late by a busy main thread still lands where it
      // belongs on the curve. Fall back to now if the clocks disagree.
      const now = performance.now();
      const inputTime = Math.abs(now - event.timeStamp) < 1000 ? event.timeStamp : now;
      // WebKit keeps the legacy wheelDeltaY (not in the DOM typings); it tells a
      // mouse-wheel notch from touchpad input.
      const { wheelDeltaY } = event as WheelEvent & { wheelDeltaY?: number };
      if (resampler.wheel(event.deltaY, inputTime, wheelDeltaY) !== "resample") return;
      event.preventDefault();
      if (frame === null) frame = window.requestAnimationFrame(runFrame);
    };
    container.addEventListener("wheel", onWheel, { passive: false });
    return () => {
      container.removeEventListener("wheel", onWheel);
      if (frame !== null) window.cancelAnimationFrame(frame);
      resampler.cancel();
      if (touchpadResamplerRef.current === resampler) touchpadResamplerRef.current = null;
    };
  }, [timelineKeyHash, touchpadScrollResampling]);
  const onTimelinePointerDown = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>) => {
      touchpadResamplerRef.current?.cancel();
      if (event.target === event.currentTarget) {
        markUserScrollInput();
      }
    },
    [markUserScrollInput]
  );
  const onTimelineKeyDown = useCallback(
    (event: KeyboardEvent<HTMLDivElement>) => {
      if (timelineKeyShouldReleaseViewportIntent(event)) {
        touchpadResamplerRef.current?.cancel();
        markUserScrollInput();
        if (event.key === "PageUp" || event.key === "Home" || event.key === "ArrowUp") {
          requestOlderHistoryFromInputAtTop();
        }
      }
    },
    [markUserScrollInput, requestOlderHistoryFromInputAtTop]
  );
  const jumpToBottom = useCallback(() => {
    if (!windowReachesLiveEndRef.current) {
      if ("Room" in timelineKey.kind && transport.returnToLive) {
        const pending = { key: timelineKeyHash };
        returnToLivePendingRef.current = pending;
        void transport.returnToLive(timelineKey).catch(() => {
          if (returnToLivePendingRef.current === pending) returnToLivePendingRef.current = null;
        });
      } else if (onReturnToLive) {
        void onReturnToLive();
      }
      return;
    }
    const container = containerRef.current;
    if (!container) {
      return;
    }
    const activeElement = document.activeElement;
    if (activeElement instanceof HTMLElement && container.contains(activeElement)) {
      activeElement.blur();
    }
    advanceViewportEpoch();
    setViewportIntentToLiveEdge();
    runWithScrollWriteReason("jumpToBottom", () => {
      if (windowReachesLiveEndRef.current) scrollContainerToBottom(container);
    });
    updateViewportMetrics();
    reportViewportObservation();
    scheduleScrollFollowUpFrame(() => {
      runWithScrollWriteReason("jumpToBottom", () => {
        if (windowReachesLiveEndRef.current) scrollContainerToBottom(container);
      });
      updateViewportMetrics();
      reportViewportObservation();
      scheduleBackfillEvaluation("live_edge_settled");
    });
  }, [
    onReturnToLive,
    timelineKey,
    timelineKeyHash,
    transport,
    setViewportIntentToLiveEdge,
    reportViewportObservation,
    runWithScrollWriteReason,
    scheduleBackfillEvaluation,
    scheduleScrollFollowUpFrame,
    updateViewportMetrics,
    advanceViewportEpoch
  ]);
  useLayoutEffect(() => {
    if (returnToLivePendingRef.current?.key !== timelineKeyHash || !displayWindow?.reaches_live_end || deferPurePrepend) return;
    const rows = committedVisibleRowsRef.current?.rows ?? [];
    const eventIds = rows.map((row) => row.activity_event_id).filter((id) => id !== null);
    if ((eventIds.at(0) ?? null) !== displayWindow.first_event_id || (eventIds.at(-1) ?? null) !== displayWindow.last_event_id) return;
    returnToLivePendingRef.current = null;
    jumpToBottom();
  }, [deferPurePrepend, displayWindow, jumpToBottom, timelineKeyHash, visibleRows]);
  useEffect(() => {
    onRegisterJumpToLatest?.(jumpToBottom);
    return () => onRegisterJumpToLatest?.(null);
  }, [jumpToBottom, onRegisterJumpToLatest]);
  // #2012: the divider's row, advanced to where the confirmation will put it.
  const readMarkerAnchorRowId = effectiveReadMarkerRowId(
    visibleRows,
    unreadMarkerEventId ? null : readMarkerDisplayEventId,
    currentUserId
  );

  return (
    <PdfViewerHost>
    <ProjectionSnapshotBoundary
      snapshot={projectionSnapshot}
      onBeforeProjectionChange={captureProjectionLayoutTransaction}
    >
      {keyRequestToast ? (
        <div className="message-send-actions" role="status" aria-live="polite">
          <span>{keyRequestToast}</span>
        </div>
      ) : null}
      <div
        className="timeline-view"
        data-testid="timeline-view"
        data-end-reached={endReached || undefined}
        data-timeline-generation={generation}
        data-virtualized={virtualWindow.virtualized || undefined}
        data-total-items={visibleRows.length}
        data-rendered-items={virtualWindow.items.length}
        ref={containerRef}
        style={{ overflowY: "auto", height: "100%" }}
        onKeyDown={onTimelineKeyDown}
        onPointerDown={onTimelinePointerDown}
        onScroll={onTimelineScroll}
        onTouchMove={() => markUserScrollInput()}
        onWheel={onTimelineWheel}
      >
      {canRenderRoomNavigation ? (
        <div
          className="timeline-navigation-bar"
          style={{
            visibility: canJumpToBottom ? "visible" : "hidden"
          }}
          aria-hidden={!canJumpToBottom}
        >
          <div className="timeline-navigation-pills">
            {canJumpToBottom ? (
              <button
                className="timeline-navigation-pill"
                type="button"
                onClick={jumpToBottom}
              >
                <ArrowDown size={14} aria-hidden="true" />
                <span>
                  {t("timeline.jumpToBottom", {
                    count: navigationSnapshot?.newer_event_count ?? 0
                  })}
                </span>
              </button>
            ) : null}
          </div>
        </div>
      ) : null}
      {anchoredNavigation ? (
        <div className="timeline-navigation-bar">
          <div className="timeline-navigation-pills">
            <button
              className="timeline-navigation-pill"
              type="button"
              onClick={() => invokeReturnToLiveSafely(anchoredNavigation)}
            >
              <ArrowDown size={14} aria-hidden="true" />
              <span>{t("shortcut.jumpToLatestMessage")}</span>
            </button>
          </div>
        </div>
      ) : null}
      {showPaginationSpinner ? (
        <div className="timeline-spinner" data-testid="timeline-spinner">
          {t("timeline.loading")}
        </div>
      ) : null}
      {showTimelineStart ? (
        <div className="timeline-start" data-testid="timeline-start">
          {t("timeline.conversationStart")}
        </div>
      ) : null}
      {readStateStatusMessage ? (
        <div
          className="timeline-read-state-status"
          data-testid="timeline-read-state-status"
          data-read-state-sync={
            navigationSnapshot ? readStateSyncToken(navigationSnapshot.read_state_sync) : undefined
          }
          role="status"
          aria-live="polite"
        >
          {readStateStatusMessage}
        </div>
      ) : null}
      <div
        className="timeline-item-list"
        ref={(element) => {
          listRef.current = element;
          listRefCallback?.(element);
        }}
      >
        {virtualWindow.virtualized ? (
          <div
            className="timeline-virtual-spacer"
            aria-hidden="true"
            style={{ blockSize: virtualWindow.paddingTop }}
          />
        ) : null}
        {virtualWindow.items.map((row, windowIndex) => {
          const { item } = row;
          const visibleIndex = virtualWindow.startIndex + windowIndex;
          const contentEventId = row.content_event_id;
          const granted = displayDemandPort
            ? grantedRows.get(displayRowIdentity(item.id)) ?? EMPTY_MEDIA_DOWNLOADS : undefined;
          const activityEventId = row.activity_event_id;
          const isUnreadMarker = Boolean(
            unreadMarkerEventId &&
              (unreadMarkerEventId === contentEventId || unreadMarkerEventId === activityEventId)
          );
          const isReadMarker = Boolean(readMarkerAnchorRowId && readMarkerAnchorRowId === row.row_id);
          const noticeGroupId = item.display_metadata?.group_id ?? null;
          const noticeGroupExpanded = Boolean(
            noticeGroupId && noticeGroups.openGroupIds.has(noticeGroupId)
          );
          const previousRow = visibleRows[visibleIndex - 1];
          const previousIsReadMarker = Boolean(
            readMarkerAnchorRowId && readMarkerAnchorRowId === previousRow?.row_id
          );
          const isContinuation = Boolean(
            (row.kind === "event" || row.kind === "threadRoot") &&
              (previousRow?.kind === "event" || previousRow?.kind === "threadRoot") &&
              // #2074: a notice line is an information line, not a message
              // header — it has no avatar slot and its text shares the sender's
              // line — so it neither starts nor extends a message group. A
              // membership notice carries the actor as sender, so without this
              // a member's first message after their own join notice continued
              // a group headed by whoever spoke before it.
              !(presentationContext === "room" && (item.thread_root || previousRow?.item.thread_root)) &&
              item.message_kind !== "notice" &&
              previousRow?.item.message_kind !== "notice" &&
              item.sender &&
              previousRow?.item.sender &&
              item.sender === previousRow?.item.sender &&
              !isUnreadMarker &&
              !previousIsReadMarker
          );
          return (
            <div
              className="timeline-item-frame"
              key={row.row_id}
              data-frame-item-id={row.row_id}
            >
              {isUnreadMarker ? (
                <div className="read-marker" role="separator" aria-label={t("timeline.unreadMarker")}>
                  <span>{t("timeline.unreadMarker")}</span>
                </div>
              ) : null}
              {row.kind === "timelineGap" ? (
                <div
                  className={`timeline-gap-row${continuity.kind === "failedIncomplete" ? " failed" : ""}`}
                  role="status"
                  data-testid="timeline-gap-row"
                  data-gap-topology-revision={row.gap_id?.topology_revision}
                  data-gap-ordinal={row.gap_id?.ordinal}
                >
                  <span>
                    {continuity.kind === "failedIncomplete"
                      ? t("timeline.gapRepairFailed")
                      : t("timeline.gapRepairing")}
                  </span>
                  {continuity.kind === "failedIncomplete" && transport.repairTimeline ? (
                    <button type="button" onClick={() => void transport.repairTimeline?.(roomId)}>
                      {t("gate.retry")}
                    </button>
                  ) : null}
                </div>
              ) : (
                <TimelineItemRow
                accountTabId={accountTabId}
                canWrite={canWrite}
                item={item}
                onEditFormOpenChange={onEditFormOpenChange}
                rowId={row.row_id}
                contentEventId={contentEventId}
                activityEventId={activityEventId}
                contentTimestampMs={row.content_timestamp_ms}
                threadRootItem={item.thread_root ? visibleRowsById.get(item.thread_root)?.item : undefined}
                roomId={roomId}
                keyRequestPending={pendingKeyRequests.has(`event:${timelineItemDomId(item.id)}`)}
                presentationContext={presentationContext}
                codeBlockWrap={codeBlockWrap}
                searchHighlights={
                  contentEventId &&
                  searchHighlightsByEventId[contentEventId]?.snippet ===
                    (item.formatted?.plain_text ?? item.body)
                    ? searchHighlightsByEventId[contentEventId]?.ranges ?? EMPTY_TEXT_RANGES
                    : EMPTY_TEXT_RANGES
                }
                onReply={onReply}
                onOpenThread={onOpenThread}
                resolveComposerKeyAction={resolveComposerKeyAction}
                recentEmojis={recentEmojis}
                onRecentEmojisChange={onRecentEmojisChange}
                mathModeEnabled={mathModeEnabled}
                onMathModeChange={onMathModeChange}
                mediaUploadProgress={mediaUploadProgressForItem(store, timelineKey, item)}
                {...rowTransportActions}
                isPinned={contentEventId ? pinnedEventIds.includes(contentEventId) : false}
                isSaved={contentEventId ? savedEventIds.includes(contentEventId) : false}
                noticeGroupExpanded={noticeGroupExpanded}
                onToggleNoticeGroup={toggleNoticeGroup}
                isContinuation={isContinuation}
                isTarget={
                  (presentationContext === "thread" &&
                    initialTargetEventId !== null &&
                    (contentEventId === initialTargetEventId ||
                      activityEventId === initialTargetEventId)) ||
                  (focusedTimelineTargetEventId !== null &&
                    contentEventId === focusedTimelineTargetEventId) ||
                  (inPlaceTargetEventId !== null && contentEventId === inPlaceTargetEventId)
                }
                onRequestRoomKey={onRequestRoomKey}
                onRequestHistoryKeys={onRequestHistoryKeys}
                historyKeyRecovery={historyKeyRecovery}
                displayActive={measuredVisibleIds.has(row.row_id)}
                displayMedia={granted}
                onSpoilerRevealed={onRowSpoilerRevealed}
                onOpenAliasDialog={onSetLocalUserAlias ? openAliasDialog : undefined}
                onOpenMediaViewer={openMediaViewer}
                onSaveMediaFile={transport.saveMediaFile}
                onReadMediaText={transport.readMediaText}
                onReadMediaMarkdown={transport.readMediaMarkdown}
                onReadMediaPdf={transport.readMediaPdf}
                onReadMediaBytes={transport.readMediaBytes}
                forwardDestinations={effectiveForwardDestinations}
                onOpenMatrixTarget={onOpenMatrixTarget}
                onOpenReplyQuote={onOpenReplyQuote}
                onOpenSenderProfile={onOpenSenderProfile}
                onStartDirectMessage={onStartDirectMessage}
                senderHasUnconfirmedDevices={Boolean(
                  item.sender && senderDeviceAdvisoryUserIds?.includes(item.sender)
                )}
                onOpenSenderDeviceAdvisory={onOpenSenderDeviceAdvisory}
                density={density}
                onRequestAvatarThumbnail={
                  enableAvatarThumbnailDownloads ? onRequestAvatarThumbnail : undefined
                }
                presence={item.sender ? liveSignals?.presence[item.sender] : undefined}
                profile={item.sender ? profileUsers[item.sender] : undefined}
                ownAvatar={ownAvatar}
                reactionSendersByUserId={reactionSendersByUserId}
                currentUserId={currentUserId}
                ignoredUserIds={ignoredUserIds}
                onOpenContextMenu={onOpenContextMenu}
                mentionProfileUsers={profileUsers}
                mentionCandidates={editMentionCandidates}
                mentionCandidatesLoading={editMentionCandidatesLoading}
                onMentionQueryChange={onMentionQueryChange}
                showThreadSummary={presentationContext !== "thread"}
                mediaDownload={contentEventId ? mediaDownloads[contentEventId] : undefined}
                replyQuoteThumbnail={
                  // #2545: only a visible quoting slot attaches the thumbnail;
                  // an overscan row keeps the same-size placeholder.
                  item.reply_quote && replyQuoteHasThumbnail(item.reply_quote) && measuredVisibleIds.has(row.row_id)
                    ? granted ? granted.quote : replyQuoteThumbnails[item.reply_quote.event_id]
                    : undefined
                }
                onOpenQuotedMedia={openQuotedMedia}
                receipts={
                  contentEventId
                    ? scopedReceiptsByEvent?.[contentEventId]?.readers ?? EMPTY_RECEIPTS
                    : EMPTY_RECEIPTS
                }
                receiptSource={receiptSourceForEvent(contentEventId)}
                receiptTotalCount={
                  contentEventId
                    ? scopedReceiptsByEvent?.[contentEventId]?.total_count ?? 0
                    : 0
                }
                receiptOverflowCount={
                  contentEventId
                    ? scopedReceiptsByEvent?.[contentEventId]?.overflow_count ?? 0
                    : 0
                }
                />
              )}
              {isReadMarker ? (
                <div className="read-marker" role="separator" aria-label={t("timeline.readMarker")}>
                  <span>{t("timeline.readMarker")}</span>
                </div>
              ) : null}
            </div>
          );
        })}
        {virtualWindow.virtualized ? (
          <div
            className="timeline-virtual-spacer"
            aria-hidden="true"
            style={{ blockSize: virtualWindow.paddingBottom }}
          />
        ) : null}
        {showUnsentBar && unsentBarClearance > 0 ? (
          <div
            className="timeline-unsent-bar-clearance"
            data-testid="timeline-unsent-bar-clearance"
            aria-hidden="true"
            style={{ blockSize: unsentBarClearance }}
          />
        ) : null}
      </div>
      <div className="typing-indicator" dir="auto">
        {roomSignals && roomSignals.typing_users.length > 0
          ? formatTypingUsers(roomSignals.typing_users)
          : ""}
      </div>
      {messageSource ? (
        <MessageSourceDialog
          source={messageSource}
          onClose={() => setMessageSource(null)}
        />
      ) : null}
      {launchedGalleryItem ? (
        <TimelineMediaAttachment
          media={launchedGalleryItem.media}
          progress={null}
          downloadState={mediaDownloads[launchedGalleryItem.event_id]}
          canDownload
          onDownload={() => {
            // media-boundary: explicit user download from the launched gallery item.
            void transport
              .downloadMedia(roomId, launchedGalleryItem.event_id, timelineKey)
              .catch(() => undefined);
          }}
          onOpenMediaViewer={openMediaViewer}
          onSaveMediaFile={transport.saveMediaFile}
          onReadMediaText={transport.readMediaText}
          onReadMediaMarkdown={transport.readMediaMarkdown}
          onReadMediaPdf={transport.readMediaPdf}
          onReadMediaBytes={transport.readMediaBytes}
          saveName={{ kind: "file", timestampMs: launchedGalleryItem.timestamp_ms }}
          viewerEntry={null}
          documentSource={launchedGalleryDocumentSource}
          launch={{ onSettled: () => setLaunchedGalleryItem(null) }}
        />
      ) : null}
      {mediaViewer ? (
        <MediaViewer
          index={mediaViewerIndex}
          items={mediaViewerEntries}
          mediaDownloads={mediaDownloads}
          onClose={closeMediaViewer}
          onSelectIndex={(next) => {
            const entry = mediaViewerEntries[next];
            if (entry) {
              setMediaViewer({ eventId: entry.eventId, single: entry });
            }
          }}
          onRequestDownload={(eventId) => {
            // media-boundary: explicit viewer request for the selected item only (no neighbour prefetch).
            void transport.downloadMedia(roomId, eventId, timelineKey).catch(() => undefined);
          }}
          actionsFor={mediaViewerActionsFor}
          onNearOldest={
            mediaViewerEntries === viewerGalleryEntries ? onLoadOlderMedia : undefined
          }
          onSaveMediaFile={transport.saveMediaFile}
        />
      ) : null}
      {aliasTarget ? (
        <NativeModal className="dialog-overlay" onDismiss={closeAliasDialog}
          aria-label={t("room.aliasDialogTitle", { name: aliasTarget.displayLabel })}
          onMouseDown={event => { if (event.target === event.currentTarget) closeAliasDialog(); }}>
          <ImeSafeForm
            className="dialog-box timeline-alias-dialog"
            aria-label={t("room.aliasDialogTitle", { name: aliasTarget.displayLabel })}
            onMouseDown={(event) => event.stopPropagation()}
            onSubmit={submitAliasDialog}
          >
            <h3 className="dialog-title">
              {t("room.aliasDialogTitle", { name: aliasTarget.displayLabel })}
            </h3>
            {aliasTargetIsActive(aliasTarget) ? (
              <p className="room-member-original-context" dir="auto">
                {t("room.memberOriginalName", {
                  name: aliasTarget.originalDisplayLabel
                })}
              </p>
            ) : null}
            <ImeTextField
              className="dialog-input"
              aria-label={t("room.aliasInput")}
              value={aliasDraft}
              syncKey={aliasTarget.userId}
              onChange={(event) => setAliasDraft(event.currentTarget.value)}
              autoFocus
            />
            <div className="dialog-actions">
              <button className="dialog-button is-primary" type="submit">
                {t("action.done")}
              </button>
            </div>
          </ImeSafeForm>
        </NativeModal>
      ) : null}
      </div>
      {showUnsentBar ? (
        <div className="timeline-send-bar" data-testid="timeline-send-bar" ref={unsentBarRef}>
          <span className="timeline-send-bar-label">
            {t("timeline.unsentBar")}
          </span>
          <div className="timeline-send-bar-actions">
            {canRetrySend(canWrite) ? (
              <button
                className="timeline-send-bar-action"
                type="button"
                onClick={onRetryAllNotSent}
              >
                <RefreshCw size={13} aria-hidden="true" />
                <span>{t("timeline.resendAll")}</span>
              </button>
            ) : null}
            <button
              className="timeline-send-bar-action danger"
              type="button"
              onClick={onCancelAllNotSent}
            >
              <Trash2 size={13} aria-hidden="true" />
              <span>{t("timeline.cancelAll")}</span>
            </button>
          </div>
        </div>
      ) : null}
    </ProjectionSnapshotBoundary>
    </PdfViewerHost>
  );
});

/**
 * The row the "Read up to here" divider follows (#2012, #2021).
 *
 * A local echo cannot take Core's anchor until the server names it, so the
 * divider sat above it and moved below it once the send was confirmed, laying
 * the row out twice. Pre-place it on the row the confirmation will name: walk
 * past presentation-only rows (a day heading, a gap placeholder — they never
 * carry the anchor) and onto the current user's in-flight messages. A failed
 * send stops the walk: it never takes the anchor.
 *
 * This stays inside the send on purpose. Core's wider rule — the user's latest
 * own visible message at or after the marker
 * (`crates/koushi-core/src/timeline/navigation.rs`) — only applies when the
 * local read position is not among the loaded items; extrapolating it
 * unconditionally would move the divider onto rows Core has not marked read,
 * possibly outside the mounted window.
 *
 * Known gaps, both pre-existing and unchanged here: a message from someone else
 * directly before the echo keeps the divider until confirmation reaches it, and
 * the commit between the confirmation's item diff and the navigation snapshot
 * that follows it falls back to the previous anchor. Core publishes the two
 * events in one batch, so neither is normally painted.
 */
function effectiveReadMarkerRowId(
  rows: readonly TimelineDisplayRow[],
  readMarkerDisplayEventId: string | null,
  currentUserId: string | undefined
): string | null {
  if (!readMarkerDisplayEventId) return null;
  let index = rows.findIndex(
    (row) =>
      readMarkerDisplayEventId === row.content_event_id ||
      readMarkerDisplayEventId === row.activity_event_id
  );
  if (index < 0) return null;
  while (currentUserId) {
    let next = index + 1;
    while (next < rows.length && isPresentationRow(rows[next])) next += 1;
    if (next >= rows.length || !isInFlightOwnRow(rows[next], currentUserId)) break;
    index = next;
  }
  return rows[index].row_id;
}

/** A layout heading with no message of its own: a day divider or a gap row. */
function isPresentationRow(row: TimelineDisplayRow): boolean {
  return (
    (row.kind === "dateDivider" || row.kind === "timelineGap") &&
    row.content_event_id === null &&
    row.activity_event_id === null
  );
}

/** An own message whose send is still in flight, so no event id names it yet. */
function isInFlightOwnRow(row: TimelineDisplayRow, currentUserId: string): boolean {
  return (
    row.kind === "event" &&
    row.item.sender === currentUserId &&
    "Transaction" in row.item.id &&
    row.item.send_state?.kind === "sending"
  );
}

function readStateSyncToken(sync: TimelineReadStateSync): string {
  if (typeof sync === "string") {
    return sync;
  }
  return "failed";
}

function readStateStatusMessageForSync(sync: TimelineReadStateSync): string | null {
  if (sync === "pending") {
    return t("timeline.readStateSyncing");
  }
  if (sync === "synced" || sync === "notRequested") {
    return null;
  }
  const reason = sync.failed.kind;
  const reasonMessage = {
    authentication: "timeline.readStateReasonAuthentication",
    rate_limited: "timeline.readStateReasonRateLimited",
    timeout: "timeline.readStateReasonTimeout",
    transport: "timeline.readStateReasonTransport",
    server: "timeline.readStateReasonServer",
    capacity: "timeline.readStateReasonCapacity",
    sdk: "timeline.readStateReasonSdk"
  } as const;
  return `${t("timeline.readStateNotSynced")}: ${t(reasonMessage[reason])}`;
}

function formatTypingUsers(users: LiveSignalsState["rooms"][string]["typing_users"]): string {
  const [firstUser] = users;
  if (users.length === 1 && firstUser) {
    return t("timeline.typingOne", {
      user: peopleFacingLabel(firstUser.display_label)
    });
  }
  return t("timeline.typingMany", { count: users.length });
}

function mediaUploadProgressForItem(
  store: TimelineStoreState,
  key: TimelineKey,
  item: TimelineItem
): MediaTransferProgress | null {
  if (!("Transaction" in item.id)) {
    return null;
  }
  return getMediaUploadProgress(store, key, item.id.Transaction.transaction_id);
}
