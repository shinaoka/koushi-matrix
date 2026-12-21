import { useCalendarPresentation } from "./useCalendarPresentation";
import {
  Bookmark,
  BookmarkMinus,
  Copy,
  Edit3,
  FileCode2,
  Forward,
  KeyRound,
  MessageCircle,
  MoreHorizontal,
  Pin,
  PinOff,
  RefreshCw,
  Reply,
  SmilePlus,
  Trash2,
  XCircle
} from "lucide-react";
import {
  Fragment,
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type MouseEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode
} from "react";

import {
  avatarInitial,
  ignoreComposerKeyAction,
  peopleFacingLabel,
  type MentionCandidate,
  type OpenContextMenu
} from "../../app/uiShared";
import type { MediaSaveNameFacts } from "../../backend/linkMediaPort";
import type { TimelineNoticeI18nKey } from "../../domain/coreEvents";
import { contextMenuItems } from "../../domain/contextMenus";
import { MESSAGE_PLACEHOLDER_PATTERN, t, type MessageId } from "../../i18n/messages";
import { menuTabTarget, onMenuKeyDown } from "../ContextMenuSurface";
import {
  FORWARD_LIST_COMFORTABLE_BLOCK_SIZE_PX,
  FORWARD_LIST_INLINE_SIZE_PX,
  FORWARD_LIST_PREFERRED_BLOCK_SIZE_PX,
  FloatingLayer,
  anchoredListStyle,
  useFloatingPlacement
} from "../floatingLayer";
import { LazyEmojiPicker } from "../LazyEmojiPicker";
import {
  CustomEmojiImage,
  collectCustomPackSections,
  displayMediaToEmojiThumbnail,
  findCustomEmojiByMxc,
  resolveReactionKeyForSend
} from "../CustomEmojiImage";
import { useAppStore } from "../../domain/appStore";
import { QuickReactionBar } from "../QuickReactionBar";
import { reactionKeyDisplayText } from "../reactionDisplay";
export { reactionKeyDisplayText };
import { Tooltip } from "../Tooltip";
import { HistoryKeyRecoveryControl } from "../HistoryKeyRecoveryControl";
import { PollBubble } from "./PollBubble";
import { TimelineRemoteGifCard } from "./TimelineRemoteGifCard";
import type { HistoryKeyRecoveryState } from "../../domain/types";

import {
  documentFromText,
  plainBodyFromDocument,
  trimDocument
} from "../../domain/composerDocument";
import type {
  MediaTransferProgress,
  ReceiptSourceRef,
  ReplyQuote,
  TimelineItem
} from "../../domain/coreEvents";
import { timelineItemDomId } from "../../domain/coreEvents";
import {
  openExternalHttpUrl,
  renderableThumbnailSourceUrl
} from "../../backend/linkMediaRuntime";
import {
  ReplyQuoteThumbnail,
  replyQuoteBody
} from "./ReplyQuoteThumbnail";
import { resolvedAvatar } from "../../domain/avatarThumbnails";
import { toExternalHttpUrl } from "../../domain/externalLinks";
import type { TimelineForwardDestination } from "../../domain/projectionTypes";
import type {
  AvatarThumbnailState,
  ComposerDocument,
  DisplayDensity,
  LiveReadReceipt,
  MentionSurface,
  PresenceKind,
  ResolveComposerKeyAction,
  ThreadOpenIntent,
  TimelineMediaDownloadState,
  TextRange,
  UserProfile
} from "../../domain/types";
import { Composer } from "../composer";
import { EntityAvatar } from "../Shell";
import { ImeSafeForm } from "../ImeTextControl";
import type { TimelineTransport } from "./TimelineTransport";
import { MessageMeta } from "./MessageMeta";
import { canCancelSend, canRetrySend, displaySendStateKind } from "./sendStateNeeds";
import { MessageTimestamp } from "./MessageTimestampLabel";
import { formatMessageTimestamp } from "./messageTimestamp";
import { ReceiptReaders } from "./ReceiptReaders";
import { ReactionSenders, type ReactionSenderProfile } from "./ReactionSenders";
import { TimelineMediaAttachment } from "./TimelineMedia";
import {
  bodySpoilerRevealScope,
  displayRowIdentity,
  quoteSpoilerRevealScope,
  type SpoilerRevealRegion
} from "./displayDemandSlots";
import { mediaViewerEntryFromMedia, type MediaViewerEntry } from "../mediaViewer";
import {
  messageBodyAttributes,
  renderEmotePrefix,
  renderFormattedBody,
  renderMessageBody,
  useSpoilerReveal,
  type OpenMatrixTargetHandler
} from "./TimelineMessageBody";
import {
  formatCappedUnread,
  uiDateTimeFormat
} from "../../domain/intlFormatCache";

export type TimelineThreadAttention = {
  rootEventId: string;
  notificationCount: number;
  highlightCount: number;
  liveEventMarkerCount: number;
};

/**
 * Row-level actions surfaced on timeline items. Matrix semantics stay
 * Rust-owned: the row reports event-backed intent plus Rust-projected reaction
 * ownership; reply targeting, reaction send/redact, edits, redaction, and
 * download all travel through typed core transport paths.
 */
export interface TimelineRowActionHandlers {
  onReply: (roomId: string, eventId: string) => void;
  onOpenThread: (
    roomId: string,
    rootEventId: string,
    intent: ThreadOpenIntent
  ) => void;
  onSendReaction: (roomId: string, eventId: string, reactionKey: string) => void;
  onRedactReaction: (
    roomId: string,
    eventId: string,
    reactionKey: string,
    reactionEventId: string
  ) => void;
  onEdit: (roomId: string, eventId: string, document: ComposerDocument) => void;
  onRedact: (roomId: string, eventId: string) => void;
  onPin: (roomId: string, eventId: string) => void;
  onUnpin: (roomId: string, eventId: string) => void;
  onSaveMessage?: (roomId: string, eventId: string) => void;
  onUnsaveMessage?: (roomId: string, eventId: string) => void;
  onCastPollVote?: (roomId: string, pollEventId: string, optionId: string) => void;
  onEndPoll?: (roomId: string, pollEventId: string) => void;
  onDownloadMedia: (roomId: string, eventId: string) => void;
  onLoadMessageSource: (roomId: string, eventId: string) => void;
  onRequestRoomKey: (roomId: string, eventId: string) => void;
  onForwardMessage: (roomId: string, sourceEventId: string, destinationRoomId: string) => void;
  onLoadLinkPreviews: (roomId: string, eventId: string, pendingCount?: number) => void;
  onHideLinkPreview: (roomId: string, eventId: string) => void;
  onCopyText: (value: string) => void;
  onSetLocalUserAlias: (userId: string, alias: string | null) => void;
  onRetrySend: (roomId: string, transactionId: string) => void;
  onCancelSend: (roomId: string, transactionId: string) => void;
  /**
   * Opens a Matrix entity a message links to. Optional so surfaces that render
   * rows without in-app navigation keep matrix.to links as ordinary links
   * rather than swallowing the click.
   */
  onOpenMatrixTarget?: OpenMatrixTargetHandler;
  /** #1592: opens the original message a reply quote previews. */
  onOpenReplyQuote?: (roomId: string, eventId: string) => void;
  onOpenSenderProfile?: (roomId: string, userId: string) => void;
}

/** #1494: opens the advisory dialog for a sender with unconfirmed devices. */
export type OpenSenderDeviceAdvisory = (target: {
  roomId: string;
  userId: string;
  senderDisplayLabel: string;
}) => void;

/// The visible message text the user selected inside this row (#1155).
///
/// Returns the exact selection text, or `null` when there is nothing to act on:
/// a collapsed or whitespace-only selection, a selection that leaves the
/// right-clicked row (another row, another account, a previous room, or a
/// selection crossing rows), or a selection inside an editable surface such as
/// the row's own inline edit composer.
function messageSelectionWithin(element: HTMLElement): string | undefined {
  if (typeof window === "undefined") {
    return undefined;
  }
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) {
    return undefined;
  }
  const text = selectedRangeText(selection);
  if (!text.trim()) {
    return undefined;
  }
  const editableSurfaces = element.querySelectorAll(
    "input, textarea, [contenteditable='true'], [contenteditable='']"
  );
  for (let index = 0; index < selection.rangeCount; index += 1) {
    const range = selection.getRangeAt(index);
    if (!element.contains(range.commonAncestorContainer)) {
      return undefined;
    }
    // Draft text is not message text: reject a range that intersects any
    // editable surface in this row, whether it sits inside it or encloses it
    // (selecting the whole inline edit form has a common ancestor outside the
    // editor and would otherwise pass).
    for (const editable of editableSurfaces) {
      if (range.intersectsNode(editable)) {
        return undefined;
      }
    }
  }
  return text;
}

/// The rendered plain text of a selection, with the message body's line breaks.
///
/// The body renders a newline as a `<br>` and formatted messages render
/// paragraphs and list items as block elements; `Range.toString()` concatenates
/// text nodes only, so it would drop every line break and Copy would not
/// reproduce what the user sees. Both boundaries become "\n" on a detached
/// clone, the live DOM is never touched, and no trailing newline is invented:
/// a boundary is inserted only before a block that has something preceding it.
function selectedRangeText(selection: Selection): string {
  const parts: string[] = [];
  for (let index = 0; index < selection.rangeCount; index += 1) {
    const fragment = selection.getRangeAt(index).cloneContents();
    fragment.querySelectorAll("br").forEach((lineBreak) => {
      lineBreak.replaceWith(document.createTextNode("\n"));
    });
    fragment
      .querySelectorAll("p, li, pre, blockquote, h1, h2, h3, h4, h5, h6, tr")
      .forEach((block) => {
        if (block.previousSibling) {
          block.before(document.createTextNode("\n"));
        }
      });
    parts.push(fragment.textContent ?? "");
  }
  return parts.join("\n");
}

/// How long the who-reacted list outlives the pointer leaving its chip (#2212).
const REACTION_TOOLTIP_CLOSE_DELAY_MS = 120;

/// The Forward list's box is the shared anchored-list box (#2078, #2209).
export const forwardListStyle = anchoredListStyle;

/**
 * Whether any part of a Forward row is inside the box that scrolls it (#2078).
 *
 * A press may only act on a row the reader can see. A row cut in half by the
 * list's edge is one they can see — and pressing it is deliberate — so the press
 * is taken; only a row with no drawn part at all is refused. Chromium scrolls
 * such a row into view on mousedown and WebKit does not, so a "fully drawn" rule
 * would also make the two engines behave differently.
 */
function rowVisibleInScrollingList(
  row: HTMLElement,
  list: HTMLElement | null
): boolean {
  if (!list) {
    return true;
  }
  const rowRect = row.getBoundingClientRect();
  const listRect = list.getBoundingClientRect();
  return rowRect.top < listRect.bottom && rowRect.bottom > listRect.top;
}

/** The keys a menu's roving focus handles, so a nested menu can hold them. */
const ROVING_MENU_KEYS: ReadonlySet<string> = new Set([
  "ArrowDown",
  "ArrowUp",
  "Home",
  "End"
]);

const ignoreSendQueueAction = () => undefined;

export type TimelineAliasTarget = {
  userId: string;
  displayLabel: string;
  originalDisplayLabel: string;
};

function TimelineItemRowView({
  item,
  accountTabId,
  rowId,
  contentEventId,
  activityEventId,
  contentTimestampMs,
  threadRootItem,
  roomId,
  presentationContext = "room",
  codeBlockWrap = true,
  showThreadSummary = true,
  searchHighlights = [],
  onReply,
  onOpenThread = () => undefined,
  resolveComposerKeyAction = ignoreComposerKeyAction,
  recentEmojis = [],
  onRecentEmojisChange,
  mathModeEnabled = true,
  onMathModeChange = () => undefined,
  mediaUploadProgress = null,
  onSendReaction,
  onRedactReaction,
  onEdit,
  onEditFormOpenChange,
  onRedact,
  isPinned = false,
  isSaved = false,
  isContinuation = false,
  isTarget = false,
  noticeGroupExpanded = false,
  onToggleNoticeGroup,
  onPin = () => undefined,
  onUnpin = () => undefined,
  onSaveMessage,
  onUnsaveMessage,
  onCastPollVote,
  onEndPoll,
  onDownloadMedia = () => undefined,
  onLoadMessageSource = () => undefined,
  onRequestRoomKey = () => undefined,
  onRequestHistoryKeys,
  historyKeyRecovery,
  onForwardMessage = () => undefined,
  displayActive = true,
  displayMedia,
  onSpoilerRevealed,
  onLoadLinkPreviews = () => undefined,
  onHideLinkPreview = () => undefined,
  onCopyText = () => undefined,
  onOpenAliasDialog,
  onOpenMediaViewer = () => undefined,
  onSaveMediaFile,
  onReadMediaText,
  onReadMediaMarkdown,
  onReadMediaPdf,
  onReadMediaBytes,
  forwardDestinations = [],
  onRetrySend = ignoreSendQueueAction,
  onCancelSend = ignoreSendQueueAction,
  canWrite = true,
  onOpenMatrixTarget,
  onOpenReplyQuote,
  onOpenQuotedMedia,
  onOpenSenderProfile,
  onStartDirectMessage,
  senderHasUnconfirmedDevices = false,
  onOpenSenderDeviceAdvisory,
  density = "default",
  onRequestAvatarThumbnail,
  presence,
  profile,
  ownAvatar,
  reactionSendersByUserId = {},
  mentionProfileUsers = {},
  mentionCandidates = [],
  mentionCandidatesLoading = false,
  onMentionQueryChange,
  receipts = [],
  receiptSource,
  receiptTotalCount = receipts.length,
  receiptOverflowCount = 0,
  currentUserId,
  ignoredUserIds = [],
  onOpenContextMenu,
  mediaDownload,
  replyQuoteThumbnail,
  keyRequestPending = false
}: {
  item: TimelineItem;
  accountTabId?: string;
  /** Stable presentation identity used by DOM/virtualization rows. */
  rowId?: string;
  /** Root/content identity for every message action. */
  contentEventId?: string | null;
  /** Latest-activity identity for Room viewport observation. */
  activityEventId?: string | null;
  /** The content event timestamp, independent of presentation placement. */
  contentTimestampMs?: number | null;
  /** Visible room root, when loaded, for the reply’s context label and count. */
  threadRootItem?: TimelineItem;
  roomId: string;
  keyRequestPending?: boolean;
  presentationContext?: "room" | "thread" | "focused";
  codeBlockWrap?: boolean;
  showThreadSummary?: boolean;
  searchHighlights?: TextRange[];
  onReply: TimelineRowActionHandlers["onReply"];
  onOpenThread?: TimelineRowActionHandlers["onOpenThread"];
  resolveComposerKeyAction?: ResolveComposerKeyAction;
  recentEmojis?: string[];
  onRecentEmojisChange?: (emojis: string[]) => void | Promise<void>;
  mathModeEnabled?: boolean;
  onMathModeChange?: (enabled: boolean) => void | Promise<void>;
  mediaUploadProgress?: MediaTransferProgress | null;
  onSendReaction: TimelineRowActionHandlers["onSendReaction"];
  onRedactReaction: TimelineRowActionHandlers["onRedactReaction"];
  onEdit: TimelineRowActionHandlers["onEdit"];
  /** #1001: tells the timeline's viewport owner the inline edit form opened
   * or closed, so it can keep the form's actions in view. */
  onEditFormOpenChange?: (eventId: string, open: boolean) => void;
  onRedact: TimelineRowActionHandlers["onRedact"];
  isPinned?: boolean;
  isSaved?: boolean;
  isContinuation?: boolean;
  isTarget?: boolean;
  /** #2041: whether this row's notice group is opened, so it shows its time. */
  noticeGroupExpanded?: boolean;
  /** #2041: opens or closes the notice group this row belongs to. */
  onToggleNoticeGroup?: (groupId: string) => void;
  onPin?: TimelineRowActionHandlers["onPin"];
  onUnpin?: TimelineRowActionHandlers["onUnpin"];
  onSaveMessage?: TimelineRowActionHandlers["onSaveMessage"];
  onUnsaveMessage?: TimelineRowActionHandlers["onUnsaveMessage"];
  onCastPollVote?: TimelineRowActionHandlers["onCastPollVote"];
  onEndPoll?: TimelineRowActionHandlers["onEndPoll"];
  onDownloadMedia?: TimelineRowActionHandlers["onDownloadMedia"];
  onLoadMessageSource?: TimelineRowActionHandlers["onLoadMessageSource"];
  onRequestRoomKey?: TimelineRowActionHandlers["onRequestRoomKey"];
  onRequestHistoryKeys?: (roomId: string, forceAll?: boolean) => void;
  historyKeyRecovery?: HistoryKeyRecoveryState;
  onForwardMessage?: TimelineRowActionHandlers["onForwardMessage"];
  displayActive?: boolean;
  displayMedia?: Record<string, TimelineMediaDownloadState>;
  onSpoilerRevealed?: (
    rowIdentity: string,
    region: SpoilerRevealRegion,
    spoilerKey: string,
    scope: string | undefined
  ) => void;
  onLoadLinkPreviews?: TimelineRowActionHandlers["onLoadLinkPreviews"];
  onHideLinkPreview?: TimelineRowActionHandlers["onHideLinkPreview"];
  onCopyText?: TimelineRowActionHandlers["onCopyText"];
  onOpenAliasDialog?: (target: TimelineAliasTarget) => void;
  onOpenMediaViewer?: (entry: MediaViewerEntry) => void;
  onSaveMediaFile?: TimelineTransport["saveMediaFile"];
  onReadMediaText?: TimelineTransport["readMediaText"];
  onReadMediaMarkdown?: TimelineTransport["readMediaMarkdown"];
  onReadMediaPdf?: TimelineTransport["readMediaPdf"];
  onReadMediaBytes?: TimelineTransport["readMediaBytes"];
  forwardDestinations?: readonly TimelineForwardDestination[];
  onRetrySend?: TimelineRowActionHandlers["onRetrySend"];
  onCancelSend?: TimelineRowActionHandlers["onCancelSend"];
  /**
   * #1748: Rust's send admission. False hides every message write affordance
   * (reply, react, edit, redact, retry/cancel a persisted send) while the shell
   * reads a provisional cache; Rust refuses the same commands either way.
   */
  canWrite?: boolean;
  onOpenMatrixTarget?: TimelineRowActionHandlers["onOpenMatrixTarget"];
  onOpenReplyQuote?: TimelineRowActionHandlers["onOpenReplyQuote"];
  onOpenQuotedMedia?: (quote: ReplyQuote) => void;
  onOpenSenderProfile?: TimelineRowActionHandlers["onOpenSenderProfile"];
  onStartDirectMessage?: (userId: string, displayLabel: string) => void;
  /** #1494: Rust lists this row's sender in `sender_device_advisories`. */
  senderHasUnconfirmedDevices?: boolean;
  onOpenSenderDeviceAdvisory?: OpenSenderDeviceAdvisory;
  density?: DisplayDensity;
  onRequestAvatarThumbnail?: (mxcUri: string) => void | Promise<void | (() => void)>;
  presence?: PresenceKind;
  profile?: UserProfile;
  ownAvatar?: UserProfile["avatar"];
  // #2111: one map for both surfaces — the tooltip reads `label`, the
  // right-click list reads `avatar` — so a reactor's identity has one source.
  reactionSendersByUserId?: Readonly<Record<string, ReactionSenderProfile>>;
  mentionProfileUsers?: Record<string, UserProfile>;
  mentionCandidates?: MentionCandidate[];
  mentionCandidatesLoading?: boolean;
  onMentionQueryChange?: (
    roomId: string,
    surface: MentionSurface,
    query: string | null
  ) => void;
  receipts?: LiveReadReceipt[];
  receiptSource?: ReceiptSourceRef;
  receiptTotalCount?: number;
  receiptOverflowCount?: number;
  currentUserId?: string;
  ignoredUserIds?: string[];
  /** Shared shell contract (#1100): a message target may carry the requesting
   * row's own inline-edit action. */
  onOpenContextMenu?: OpenContextMenu;
  mediaDownload?: TimelineMediaDownloadState;
  replyQuoteThumbnail?: TimelineMediaDownloadState;
}) {

  useCalendarPresentation();
  const itemDomId = timelineItemDomId(item.id);
  const domId = rowId ?? itemDomId;
  const syntheticId = "Synthetic" in item.id ? item.id.Synthetic.synthetic_id : null;
  const dateDividerTimestampMs = syntheticDateDividerTimestampMs(syntheticId, item.timestamp_ms);
  if (dateDividerTimestampMs !== null) {
    return (
      <div className="read-marker timeline-date-divider" role="separator">
        <span>{formatDateDividerLabel(dateDividerTimestampMs)}</span>
      </div>
    );
  }
  if (syntheticId !== null) {
    return null;
  }
  const transactionId = "Transaction" in item.id ? item.id.Transaction.transaction_id : null;
  const itemEventId = "Event" in item.id ? item.id.Event.event_id : null;
  const eventId = contentEventId ?? itemEventId;
  const activityId = activityEventId ?? eventId;
  // #1135: the save-name policy distinguishes images from other attachments, and
  // timestamps a generic image name from the event's own time.
  const mediaSaveName: MediaSaveNameFacts | null = item.media
    ? {
        kind: item.media.kind === "Image" || item.media.kind === "Sticker" ? "image" : "file",
        timestampMs: item.timestamp_ms
      }
    : null;
  const isRedacted = item.is_redacted;
  // Render only cards with content; pending requests still load through the effect below.
  const visibleLinkPreviews = item.link_previews?.map((preview, index) => {
    const image = preview.image;
    const thumbnail = displayMedia?.[`link:${index}`];
    if (displayMedia && !thumbnail) return { ...preview, image: undefined };
    return image && thumbnail?.kind === "ready"
      ? { ...preview, image: { ...image, thumbnail } }
      : preview;
  }).filter((preview) =>
    preview.state === "ready" && (
      preview.title?.trim() || preview.description?.trim() ||
      (preview.image && thumbnailSourceUrl(preview.image.thumbnail))
    )
  ) ?? [];
  const sendState = item.send_state ?? null;
  // #2135: a queued message cannot go out while sending is locked.
  const sendStateKind = displaySendStateKind(sendState?.kind ?? null, canWrite);
  const rawSendStateKind = sendState?.kind ?? null;
  const messageKind = item.message_kind ?? "text";
  // #2041: a notice is an information line, not a message. It has no avatar
  // slot and no separate sender column, and it offers no message actions.
  const isNoticeRow = messageKind === "notice";
  const displayControlled = displayMedia !== undefined;
  const imagePacks = useAppStore((state) => state.snapshot?.state.domain.image_packs);
  const gifMediaCache = useAppStore((state) =>
    displayControlled ? undefined : state.snapshot?.state.domain.gif_picker?.media_cache
  );
  const remoteGifs = item.remote_gifs ?? [];
  const customEmojiPacks = useMemo(
    () => collectCustomPackSections(imagePacks, "emoticon", roomId),
    [imagePacks, roomId]
  );
  const [isEditing, setEditing] = useState(false);
  const hideStandaloneRemoteGifBody =
    !isRedacted &&
    !isEditing &&
    remoteGifs.length === 1 &&
    remoteGifs[0].standalone &&
    (displayControlled
      ? displayActive && displayMedia["gif:0"]?.kind === "ready"
      : displayActive && gifMediaCache?.[remoteGifs[0].url]?.kind === "ready");
  const [editDocument, setEditDocument] = useState(() => documentFromText(item.body ?? ""));
  const [reactionPopoverMode, setReactionPopoverMode] = useState<
    "closed" | "quick-bar" | "full-picker"
  >("closed");
  const [reactionAnchorPoint, setReactionAnchorPoint] = useState<{ x: number; y: number } | null>(
    null
  );
  const isReactionPickerOpen = reactionPopoverMode !== "closed";
  const [isActionMenuOpen, setActionMenuOpen] = useState(false);
  const [isForwardMenuOpen, setForwardMenuOpen] = useState(false);
  const forwardMenuItemRef = useRef<HTMLDivElement>(null);
  const forwardMenuListRef = useRef<HTMLDivElement>(null);
  const bodySpoilerScope = bodySpoilerRevealScope(item);
  const quoteSpoilerScope = quoteSpoilerRevealScope(item);
  const rawBodySpoilerState = useSpoilerReveal(bodySpoilerScope);
  const rawQuoteSpoilerState = useSpoilerReveal(quoteSpoilerScope);
  const bodySpoilerState = useMemo(
    () => ({
      revealed: rawBodySpoilerState.revealed,
      reveal: (key: string) => {
        rawBodySpoilerState.reveal(key);
        onSpoilerRevealed?.(displayRowIdentity(item.id), "body", key, bodySpoilerScope);
      }
    }),
    [bodySpoilerScope, item.id, onSpoilerRevealed, rawBodySpoilerState]
  );
  const quoteSpoilerState = useMemo(
    () => ({
      revealed: rawQuoteSpoilerState.revealed,
      reveal: (key: string) => {
        rawQuoteSpoilerState.reveal(key);
        onSpoilerRevealed?.(displayRowIdentity(item.id), "quote", key, quoteSpoilerScope);
      }
    }),
    [item.id, onSpoilerRevealed, quoteSpoilerScope, rawQuoteSpoilerState]
  );
  const reactionTriggerRef = useRef<HTMLButtonElement>(null);
  // #2111: the fixed list of everyone who reacted with one key. A tooltip
  // vanishes as soon as the pointer moves, so a chip opens this one instead.
  // #2249: it opens on hover (`pinned: false`, no focus taken, closes when the
  // pointer leaves) and a right-click, Control-click or hold pins it (focus
  // moves in, it stays until dismissed).
  const [senderList, setSenderList] = useState<{ key: string; pinned: boolean } | null>(null);
  const senderListKey = senderList?.key ?? null;
  const senderListPinned = senderList?.pinned ?? false;
  // The group the open sender list belongs to; a diff that removes the reaction
  // closes the list with it.
  const senderListGroup =
    senderListKey === null
      ? undefined
      : item.reactions?.find((reaction) => reaction.key === senderListKey);
  const senderListAnchorRef = useRef<Element | null>(null);
  const longPressTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const longPressOpenedRef = useRef(false);
  const longPressOriginRef = useRef<{ x: number; y: number } | null>(null);
  const senderListReturnFocusRef = useRef<HTMLElement | null>(null);
  // #2111: a tooltip of up to 50 names is taller than a row, and the timeline
  // clips its rows (`.message-list { overflow: hidden }`, #2078), so a box above
  // a chip near the pane's top edge is cut off. Flip it below when the space
  // above the chip cannot hold it.
  const reactionHoverCloseTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const actionMenuControlRef = useRef<HTMLDivElement>(null);
  const actionMenuTriggerRef = useRef<HTMLButtonElement>(null);
  const actionMenuListRef = useRef<HTMLDivElement>(null);
  const actionMenuContentRef = useRef<HTMLDivElement>(null);
  const firstActionMenuItemRef = useRef<HTMLButtonElement>(null);
  const requestedLinkPreviewEvent = useRef<string | null>(null);

  useEffect(() => cancelReactionLongPress, []);
  useEffect(() => {
    // The last reactor removed the group, so the list lost its rows: drop the
    // key with them instead of re-opening the list when the group comes back.
    if (senderListKey !== null && senderListGroup === undefined) {
      setSenderList(null);
      longPressOpenedRef.current = false;
    }
  }, [senderListGroup, senderListKey]);
  useEffect(() => {
    if (!displayActive) {
      requestedLinkPreviewEvent.current = null;
      return;
    }
    const pendingCount =
      item.link_previews?.filter((preview) => preview.state === "pending").length ?? 0;
    if (!eventId || pendingCount === 0) {
      requestedLinkPreviewEvent.current = null;
      return;
    }
    if (requestedLinkPreviewEvent.current === eventId) {
      return;
    }
    requestedLinkPreviewEvent.current = eventId;
    onLoadLinkPreviews(roomId, eventId, pendingCount);
  }, [displayActive, eventId, item.link_previews, onLoadLinkPreviews, roomId]);

  useEffect(() => {
    if (!isActionMenuOpen) {
      return;
    }
    firstActionMenuItemRef.current?.focus();
  }, [isActionMenuOpen]);

  // #2078: the destination list is a viewport-placed panel in the body layer.
  // The timeline clips its rows (`.message-list { overflow: hidden }`), so a
  // list anchored inside the row could only ever be as tall as the room left
  // below the message, and the rooms past that edge were unreachable.
  const forwardMenuPlacement = useFloatingPlacement({
    align: "end",
    anchorRef: forwardMenuItemRef,
    blockSize: FORWARD_LIST_PREFERRED_BLOCK_SIZE_PX,
    comfortableBlockSize: FORWARD_LIST_COMFORTABLE_BLOCK_SIZE_PX,
    enabled: isForwardMenuOpen,
    inlineSize: FORWARD_LIST_INLINE_SIZE_PX,
    placement: "below"
  });

  useEffect(() => {
    if (senderListKey === null || senderListPinned) {
      return undefined;
    }
    const closeOnEscape = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !event.defaultPrevented) {
        setSenderList(null);
      }
    };
    document.addEventListener("keydown", closeOnEscape);
    return () => document.removeEventListener("keydown", closeOnEscape);
  }, [senderListKey, senderListPinned]);

  useEffect(
    () => () => {
      if (reactionHoverCloseTimerRef.current !== null) {
        clearTimeout(reactionHoverCloseTimerRef.current);
      }
    },
    []
  );

  // #2212: the "…" menu is a viewport-placed panel in the body layer too. A row
  // is `contain: layout`, so a menu positioned from inside it is painted under
  // every later row. The resolver asks both sides of the anchor: above when the
  // menu fits there, below when it fits there, else the roomier side at a
  // reduced height, and the box scrolls its own rows past that.
  const actionMenuPlacement = useFloatingPlacement({
    align: "end",
    anchorRef: actionMenuControlRef,
    contentRef: actionMenuContentRef,
    enabled: isActionMenuOpen,
    placement: "above"
  });

  // A submenu takes the focus, so ↓/↑ work without a pointer and Escape can
  // return to the item that opened it. A layout effect, so the focus lands
  // inside the same commit that inserted the panel: the click that opened it
  // would otherwise leave the focus on the item it was pressed on.
  useLayoutEffect(() => {
    if (!isForwardMenuOpen) {
      return;
    }
    forwardMenuListRef.current
      ?.querySelector<HTMLElement>('[role="menuitem"]')
      ?.focus();
  }, [isForwardMenuOpen]);

  useEffect(() => {
    if (!isActionMenuOpen) {
      return;
    }
    const handlePointerDown = (event: PointerEvent) => {
      const control = actionMenuControlRef.current;
      // The Forward list renders in the body-level floating layer (#2078), so
      // containment is the row's control box plus that panel.
      if (
        !control ||
        control.contains(event.target as Node) ||
        actionMenuListRef.current?.contains(event.target as Node) ||
        forwardMenuListRef.current?.contains(event.target as Node)
      ) {
        return;
      }
      setActionMenuOpen(false);
      setForwardMenuOpen(false);
      actionMenuTriggerRef.current?.focus();
    };
    document.addEventListener("pointerdown", handlePointerDown);
    return () => {
      document.removeEventListener("pointerdown", handlePointerDown);
    };
  }, [isActionMenuOpen]);

  // Outside-press dismissal is owned by QuickReactionBar (useOutsidePressDismissal)
  // and EmojiPicker, which know their own floating panels.
  const dismissReactionPopover = useCallback(() => {
    setReactionPopoverMode("closed");
    setReactionAnchorPoint(null);
  }, []);

  const closeReactionPicker = useCallback(() => {
    setReactionPopoverMode("closed");
    setReactionAnchorPoint(null);
    reactionTriggerRef.current?.focus();
  }, []);

  const toggleReactionPicker = useCallback(
    (event: MouseEvent<HTMLButtonElement>) => {
      setActionMenuOpen(false);
      setForwardMenuOpen(false);
      setReactionPopoverMode((current) => {
        if (current !== "closed") {
          setReactionAnchorPoint(null);
          return "closed";
        }
        const isPointerClick =
          event.detail > 0 && (event.clientX !== 0 || event.clientY !== 0);
        setReactionAnchorPoint(
          isPointerClick ? { x: event.clientX, y: event.clientY } : null
        );
        return "quick-bar";
      });
    },
    []
  );

  const openFullReactionPicker = useCallback(() => {
    setReactionAnchorPoint(null);
    setReactionPopoverMode("full-picker");
  }, []);

  const closeActionMenu = useCallback(() => {
    setActionMenuOpen(false);
    setForwardMenuOpen(false);
    actionMenuTriggerRef.current?.focus();
  }, []);

  // Closing the submenu alone returns to the item that opened it, so the menu
  // behind it stays usable (#2078).
  const closeForwardList = useCallback(() => {
    setForwardMenuOpen(false);
    forwardMenuItemRef.current?.querySelector("button")?.focus();
  }, []);

  const openEditForm = useCallback(() => {
    if (!eventId || isRedacted) {
      return;
    }
    setReactionPopoverMode("closed");
    setReactionAnchorPoint(null);
    setActionMenuOpen(false);
    setForwardMenuOpen(false);
    setEditDocument(item.actions?.editable_document ?? documentFromText(item.body ?? ""));
    setEditing(true);
    onEditFormOpenChange?.(eventId, true);
  }, [eventId, isRedacted, item.actions?.editable_document, item.body, onEditFormOpenChange]);

  const closeEditForm = useCallback(() => {
    setEditing(false);
    if (eventId) onEditFormOpenChange?.(eventId, false);
    setEditDocument(item.actions?.editable_document ?? documentFromText(item.body ?? ""));
    onMentionQueryChange?.(roomId, "edit", null);
  }, [eventId, item.actions?.editable_document, item.body, onEditFormOpenChange, onMentionQueryChange, roomId]);

  const submitEditDocument = useCallback(
    (document: ComposerDocument) => {
      // #2107: while sending is locked the open form keeps its text and
      // refuses Save (button and Enter); it is usable again when the lock lifts.
      if (!eventId || !canWrite) return;
      const trimmedDocument = trimDocument(document);
      if (!plainBodyFromDocument(trimmedDocument)) return;
      onEdit(roomId, eventId, trimmedDocument);
      closeEditForm();
    },
    [canWrite, closeEditForm, eventId, onEdit, roomId]
  );

  const submitEdit = useCallback(
    (event: FormEvent<HTMLFormElement>) => {
      event.preventDefault();
      submitEditDocument(editDocument);
    },
    [editDocument, submitEditDocument]
  );

  const submitReaction = useCallback(
    (reactionKey: string) => {
      if (!eventId) {
        return;
      }
      const resolvedReactionKey = resolveReactionKeyForSend(
        imagePacks,
        reactionKey,
        roomId
      );
      const existingOwnReaction = item.reactions.find(
        (reaction) => reaction.key === resolvedReactionKey && reaction.reacted_by_me
      );
      if (existingOwnReaction) {
        if (existingOwnReaction.my_reaction_event_id) {
          onRedactReaction(
            roomId,
            eventId,
            existingOwnReaction.key,
            existingOwnReaction.my_reaction_event_id
          );
        }
      } else {
        onSendReaction(roomId, eventId, resolvedReactionKey);
      }
      closeReactionPicker();
    },
    [
      closeReactionPicker,
      eventId,
      imagePacks,
      item.reactions,
      onRedactReaction,
      onSendReaction,
      roomId
    ]
  );
  const submitReply = useCallback(() => {
    if (!eventId) {
      return;
    }
    onReply(roomId, eventId);
  }, [eventId, onReply, roomId]);
  const submitOpenThread = useCallback(() => {
    const rootId = item.thread_root ?? eventId;
    if (!rootId) return;
    const intent: ThreadOpenIntent =
      item.thread_root || (item.thread_summary?.reply_count ?? 0) > 0
        ? "existingThread"
        : "newThreadDraft";
    onOpenThread(roomId, rootId, intent);
  }, [eventId, item.thread_root, item.thread_summary?.reply_count, onOpenThread, roomId]);
  const submitRedaction = useCallback(() => {
    if (!eventId) {
      return;
    }
    onRedact(roomId, eventId);
  }, [eventId, onRedact, roomId]);
  const submitPin = useCallback(() => {
    if (!eventId) {
      return;
    }
    onPin(roomId, eventId);
  }, [eventId, onPin, roomId]);
  const submitUnpin = useCallback(() => {
    if (!eventId) {
      return;
    }
    onUnpin(roomId, eventId);
  }, [eventId, onUnpin, roomId]);
  const submitDownloadMedia = useCallback(() => {
    if (!eventId) {
      return;
    }
    onDownloadMedia(roomId, eventId);
  }, [eventId, onDownloadMedia, roomId]);
  const openActionMenu = useCallback(() => {
    setReactionPopoverMode("closed");
    setReactionAnchorPoint(null);
    setForwardMenuOpen(false);
    setActionMenuOpen((current) => !current);
  }, []);
  const copyMessageBody = useCallback(() => {
    if (!item.actions?.can_copy || item.body === null) {
      return;
    }
    onCopyText(item.body);
    closeActionMenu();
  }, [closeActionMenu, item.actions?.can_copy, item.body, onCopyText]);
  const copyPermalink = useCallback(() => {
    const permalink = item.actions?.permalink;
    if (!item.actions?.can_permalink || !permalink) {
      return;
    }
    onCopyText(permalink);
    closeActionMenu();
  }, [closeActionMenu, item.actions?.can_permalink, item.actions?.permalink, onCopyText]);
  const loadMessageSource = useCallback(() => {
    if (!eventId || !item.actions?.can_view_source) {
      return;
    }
    onLoadMessageSource(roomId, eventId);
    closeActionMenu();
  }, [closeActionMenu, eventId, item.actions?.can_view_source, onLoadMessageSource, roomId]);
  const toggleSavedMessage = useCallback(() => {
    if (!eventId) {
      return;
    }
    if (isSaved) {
      onUnsaveMessage?.(roomId, eventId);
    } else {
      onSaveMessage?.(roomId, eventId);
    }
    closeActionMenu();
  }, [closeActionMenu, eventId, isSaved, onSaveMessage, onUnsaveMessage, roomId]);
  const requestRoomKey = useCallback(() => {
    if (!eventId || !item.unable_to_decrypt?.can_request_keys) {
      return;
    }
    onRequestRoomKey(roomId, eventId);
  }, [eventId, item.unable_to_decrypt?.can_request_keys, onRequestRoomKey, roomId]);
  const submitForward = useCallback(
    (destinationRoomId: string, row: HTMLElement | null) => {
      if (!eventId || !item.actions?.can_forward) {
        return;
      }
      // #2078: never forward to a row that is not drawn whole. Taking the focus
      // already scrolls its row into view; a resize after that can still push it
      // out of the scrolled list, so the submit path re-checks and only scrolls.
      if (row && !rowVisibleInScrollingList(row, forwardMenuListRef.current)) {
        row.scrollIntoView({ block: "nearest" });
        return;
      }
      onForwardMessage(roomId, eventId, destinationRoomId);
      closeActionMenu();
    },
    [closeActionMenu, eventId, item.actions?.can_forward, onForwardMessage, roomId]
  );
  const submitRetrySend = useCallback(() => {
    if (!transactionId) {
      return;
    }
    onRetrySend(roomId, transactionId);
  }, [onRetrySend, roomId, transactionId]);
  const submitCancelSend = useCallback(() => {
    if (!transactionId) {
      return;
    }
    onCancelSend(roomId, transactionId);
  }, [onCancelSend, roomId, transactionId]);
  const canShowActionButtons = Boolean(eventId) && !isRedacted;
  // #1643: a thread-pane row offers Reply (a reply within the open thread), but
  // threads are not nested, so Reply in thread stays a room-timeline action.
  const canShowReply =
    !isNoticeRow && canShowActionButtons && canWrite && item.actions?.can_reply === true;
  const canShowReplyInThread = canShowReply && presentationContext === "room";
  // #1704: Rust decides which events may be pinned; an already pinned event
  // (even a room notice) still offers Unpin.
  const canShowPinToggle =
    canShowActionButtons && canWrite && (isPinned || item.actions?.can_pin === true);
  const canCopyMessage = Boolean(eventId && item.actions?.can_copy && item.body !== null);
  const canCopyPermalink = Boolean(
    eventId && item.actions?.can_permalink && item.actions.permalink
  );
  const canViewSource = Boolean(eventId && item.actions?.can_view_source);
  const canRequestRoomKey = Boolean(eventId && item.unable_to_decrypt?.can_request_keys);
  // #2041: editing, forwarding and rewriting a sender's alias are message
  // actions, so a notice's read-only menu offers only Copy, permalink and source.
  const canEditRow = !isNoticeRow && item.can_edit;
  // #2066: forwarding is a send-family command, so the lock hides it like Reply.
  const canForward = Boolean(!isNoticeRow && canWrite && eventId && item.actions?.can_forward);
  const canSetSenderAlias = Boolean(!isNoticeRow && eventId && item.sender && onOpenAliasDialog);
  // #60: personal saved messages are account-data bookmarks, not room writes.
  // An already-saved message can always be unsaved even if later redacted.
  const canToggleSaved = Boolean(
    !isNoticeRow &&
      eventId &&
      (!isRedacted || isSaved) &&
      (isSaved ? onUnsaveMessage : onSaveMessage)
  );
  const canShowMessageActionMenu =
    canSetSenderAlias ||
    canToggleSaved ||
    canCopyMessage ||
    canCopyPermalink ||
    canViewSource ||
    canForward;
  const canShowThreadSummary = Boolean(showThreadSummary && eventId && item.thread_summary);
  const isRoomThreadReply = presentationContext === "room" && Boolean(item.thread_root);
  const rootLabel = threadRootItem?.sender_label ? peopleFacingLabel(threadRootItem.sender_label) : null;
  const threadOrigin = rootLabel
    ? t("timeline.replyToThreadAuthor", { sender: `\u2068${rootLabel}\u2069` })
    : t("timeline.threadReply");
  const rootReplyCount = threadRootItem?.thread_summary?.reply_count;
  const replyCountLabel = rootReplyCount
    ? t(rootReplyCount === 1 ? "timeline.threadReplyCountOne" : "timeline.threadReplyCountMany", {
        count: rootReplyCount
      })
    : null;
  const hasReadableContent = !isRedacted && !item.unable_to_decrypt &&
    Boolean(item.media || item.poll || item.body?.trim() || item.formatted?.plain_text.trim());
  const postingTimestampMs = contentTimestampMs ?? item.timestamp_ms ?? null;
  const canShowReactions = !isRedacted && !isEditing && item.reactions.length > 0;
  const withThumbnail = (avatar: UserProfile["avatar"], slot: string) => {
    const thumbnail = displayMedia?.[slot];
    if (displayMedia && !thumbnail) return null;
    return avatar && thumbnail?.kind === "ready" ? { ...avatar, thumbnail } : avatar;
  };
  const senderAvatar = resolvedAvatar(item.sender_avatar, profile?.avatar, ownAvatar);
  const senderDisplayLabel = peopleFacingLabel(item.sender_label);
  // Compact density drops the header's profile link on a continuation row. A
  // notice is never a continuation (#2074), so it always keeps its name.
  const senderProfileUserId =
    !(isContinuation && density === "compact") ? item.sender : null;
  const canStartDirectMessage = Boolean(
    !(isContinuation && density === "compact") &&
      item.sender &&
      currentUserId &&
      item.sender !== currentUserId &&
      onStartDirectMessage
  );
  const senderOriginalLabel =
    profile?.original_display_label.trim() || profile?.display_name?.trim() || "";
  const senderAliasTarget =
    item.sender && canSetSenderAlias
      ? {
          userId: item.sender,
          displayLabel: senderDisplayLabel,
          originalDisplayLabel: senderOriginalLabel
        }
      : null;
  const threadSummary = item.thread_summary
    ? formatThreadSummary(
        item.thread_summary.reply_count,
        item.thread_summary.latest_sender
          ? peopleFacingLabel(item.thread_summary.latest_sender_label)
          : null,
        item.thread_summary.latest_body_preview,
        item.thread_summary.latest_timestamp_ms
      )
    : null;
  const threadSummaryText = threadSummary ? formatThreadSummaryText(threadSummary) : "";
  // The SDK thread-cache count is the per-root term in the room badge. A
  // server notification counter cannot replace it while the pane is open.
  const threadUnreadCount = item.thread_summary?.unread_count ?? 0;
  const threadNotificationsText =
    threadUnreadCount > 0
      ? t("timeline.threadNotificationCount", { count: threadUnreadCount })
      : "";
  const displayBody = localizedTimelineItemBody(item);
  // #2041: the four profile notices build their sentence around `{sender}`, and
  // the line already shows that name as the profile button, so the sentence is
  // rendered without it. The check is driven by the notice's own key, not by
  // sniffing the text: every other notice carries no sender at all, so the line
  // separates the name from its sentence with a space instead. Those profile
  // keys carry no link, spoiler or highlight ranges, so shifting the text cannot
  // move a range; a formatted notice keeps its own body untouched.
  const noticeNamesSender =
    isNoticeRow &&
    item.notice_i18n != null &&
    NOTICE_KEYS_NAMING_THE_SENDER.has(item.notice_i18n.key);
  const noticeBody =
    noticeNamesSender && displayBody.startsWith(senderDisplayLabel)
      ? displayBody.slice(senderDisplayLabel.length)
      : displayBody;
  // #2041: Core decides which consecutive notices form a group and how many
  // rows that group stands for; a row keeps its own identity and time.
  const noticeGroupCount = item.display_metadata?.group_count ?? 1;
  const noticeGroupId = item.display_metadata?.group_id ?? null;
  const isNoticeGroupHead =
    isNoticeRow &&
    noticeGroupId !== null &&
    noticeGroupCount > 1 &&
    (item.display_metadata?.group_position ?? 0) === 0;
  const replyLabel = t("timeline.replyToMessage");
  const replyInThreadLabel = t("timeline.replyInThread");
  const messageBodyContent = renderMessageBody(item, noticeBody, {
    codeBlockWrap,
    onCopyText,
    spoilerState: bodySpoilerState,
    highlightRanges: searchHighlights,
    profileUsers: mentionProfileUsers,
    onOpenMatrixTarget,
    emojiDisplay: displayControlled
      ? { prefix: "body:", granted: displayMedia, active: displayActive }
      : undefined
  });
  const emotePrefix = messageKind === "emote" ? renderEmotePrefix(senderDisplayLabel) : null;
  const replyQuote = !isRedacted ? item.reply_quote : null;
  const replyQuoteOpenable = Boolean(
    replyQuote?.can_open && replyQuote.permalink && onOpenReplyQuote
  );
  const openReplyQuote = () => {
    if (replyQuote?.can_open && replyQuote.permalink && onOpenReplyQuote) {
      onOpenReplyQuote(roomId, replyQuote.event_id);
    }
  };
  // The quote's text line: the formatted body wins when the quote has one.
  const replyQuoteText = replyQuote && !replyQuote.formatted ? replyQuoteBody(replyQuote) : null;
  const replyQuoteContent = replyQuote ? (
    <div
      className={`reply-quote${replyQuoteOpenable ? " is-openable" : ""}`}
      data-reply-state={replyQuote.state}
      onClick={
        replyQuoteOpenable
          ? (event) => {
              const target = event.target;
              // Interactive content inside the preview keeps its own action;
              // only the preview's background activates the quote.
              if (
                target instanceof Element &&
                target.closest(
                  "a, button, input, select, textarea, [role='button'], [role='link']"
                )
              ) {
                return;
              }
              openReplyQuote();
            }
          : undefined
      }
    >
      <div className="reply-quote-copy">
        {replyQuoteShowsSender(replyQuote) ? (
          replyQuoteOpenable ? (
            <a
              className="reply-quote-sender reply-quote-link"
              href={replyQuote.permalink ?? undefined}
              aria-label={t("timeline.openOriginalMessage")}
              onClick={(event) => {
                event.preventDefault();
                event.stopPropagation();
                openReplyQuote();
              }}
              onKeyDown={(event) => {
                if (event.key === "Enter" || event.key === " ") {
                  event.preventDefault();
                  event.stopPropagation();
                  openReplyQuote();
                }
              }}
            >
              {peopleFacingLabel(replyQuote.sender_label)}
            </a>
          ) : (
            <div className="reply-quote-sender" dir="auto">
              {peopleFacingLabel(replyQuote.sender_label)}
            </div>
          )
        ) : replyQuoteOpenable ? (
          <a
            className="reply-quote-sender reply-quote-link"
            href={replyQuote.permalink ?? undefined}
            aria-label={t("timeline.openOriginalMessage")}
            onClick={(event) => {
              event.preventDefault();
              event.stopPropagation();
              openReplyQuote();
            }}
            onKeyDown={(event) => {
              if (event.key === "Enter" || event.key === " ") {
                event.preventDefault();
                event.stopPropagation();
                openReplyQuote();
              }
            }}
          >
            {t("timeline.openOriginalMessage")}
          </a>
        ) : null}
        {replyQuote.formatted || replyQuoteText !== null ? (
          <div className="reply-quote-body" dir="auto">
            {replyQuote.formatted
              ? renderFormattedBody(
                  replyQuote.formatted,
                  [],
                  codeBlockWrap,
                  onCopyText,
                  [],
                  quoteSpoilerState,
                  onOpenMatrixTarget,
                  // #1328: a quote previews the quoted message, so it pills that
                  // message's mentions instead of rendering bare matrix.to links.
                  {
                    userIds: new Set(replyQuote.mentioned_user_ids ?? []),
                    // A formatted body pills only `matrix.to` anchors, so a quote
                    // has no room-mention form to mark.
                    room: false
                  },
                  // #2574: keep the quote's spoiler keys apart from the row body's
                  // even when both spoilers sit at the same node position.
                  "quote",
                  false,
                  displayControlled
                    ? { prefix: "quote:emoji:", granted: displayMedia, active: displayActive }
                    : undefined
                )
              : replyQuoteText}
          </div>
        ) : null}
        {/* #1874: the image is the quote's content, under the sender and caption. */}
        <ReplyQuoteThumbnail
          quote={replyQuote}
          state={replyQuoteThumbnail}
          onOpen={onOpenQuotedMedia}
        />
      </div>
    </div>
  ) : null;
  const bodyContent = isRedacted ? (
    <div className="message-body message-redacted" dir="auto">
      {t("timeline.redactedMessage")}
    </div>
  ) : item.poll ? (
    <PollBubble
      poll={item.poll}
      canWrite={canWrite}
      onCastVote={(optionId) => {
        if (eventId) {
          onCastPollVote?.(roomId, eventId, optionId);
        }
      }}
      onEndPoll={() => {
        if (eventId) {
          onEndPoll?.(roomId, eventId);
        }
      }}
    />
  ) : isEditing ? (
    <ImeSafeForm className="message-edit-form" onSubmit={submitEdit}>
      <Composer
        editorOnly
        surface="edit"
        ariaLabel={t("timeline.editBody")}
        canEdit={canWrite}
        composerMode={{ kind: "plain" }}
        document={editDocument}
        draftKey={`edit:${eventId ?? "no-event"}`}
        isSending={false}
        mathModeEnabled={mathModeEnabled}
        onMathModeChange={onMathModeChange}
        mentionCandidates={mentionCandidates}
        mentionCandidatesLoading={mentionCandidatesLoading}
        resolveComposerKeyAction={resolveComposerKeyAction}
        roomName=""
        onCancel={closeEditForm}
        onCancelReply={closeEditForm}
        onDocumentChange={setEditDocument}
        onMentionQueryChange={(query) => onMentionQueryChange?.(roomId, "edit", query)}
        onSend={submitEditDocument}
      />
      <div className="message-edit-actions">
        <button
          className="message-edit-button"
          type="submit"
          aria-label={t("timeline.saveEdit")}
          disabled={!canWrite}
        >
          {t("settings.propertySave")}
        </button>
        <button
          className="message-edit-button"
          type="button"
          onClick={closeEditForm}
          aria-label={t("timeline.cancelEdit")}
        >
          {t("action.cancel")}
        </button>
      </div>
    </ImeSafeForm>
  ) : (
    <div {...messageBodyAttributes(item, codeBlockWrap)}>
      {emotePrefix}
      {messageBodyContent}
      {item.notice_i18n?.replacement_room_id ? (
        <>
          {" "}
          <a
            href={`https://matrix.to/#/${encodeURIComponent(item.notice_i18n.replacement_room_id)}`}
            onClick={(event) => {
              event.preventDefault();
              const roomId = item.notice_i18n?.replacement_room_id;
              if (!roomId) return;
              if (onOpenMatrixTarget) {
                onOpenMatrixTarget({ kind: "room", roomIdOrAlias: roomId, viaServers: [] });
              } else {
                void openExternalHttpUrl(`https://matrix.to/#/${encodeURIComponent(roomId)}`);
              }
            }}
          >
            {t("timeline.openReplacementRoom")}
          </a>
        </>
      ) : null}
    </div>
  );
  const documentSource = useMemo(
    () =>
      eventId
        ? {
            roomId,
            eventId,
            threadRootEventId: item.thread_root ?? null,
            permalink: item.actions?.permalink ?? null,
            hasThread: Boolean(
              item.thread_root || (item.thread_summary?.reply_count ?? 0) > 0
            )
          }
        : undefined,
    [
      eventId,
      item.actions?.permalink,
      item.thread_root,
      item.thread_summary?.reply_count,
      roomId
    ]
  );
  const mediaContent =
    !isRedacted && item.media ? (
      <TimelineMediaAttachment
        media={item.media}
        progress={mediaUploadProgress}
        displayActive={displayActive}
        previewState={displayMedia && (item.media.kind === "Image" || item.media.kind === "Sticker"
          ? displayMedia.inline ?? { kind: "notRequested" } : displayMedia.file)}
        downloadState={mediaDownload}
        canDownload={Boolean(eventId)}
        onDownload={submitDownloadMedia}
        onOpenMediaViewer={onOpenMediaViewer}
        onSaveMediaFile={onSaveMediaFile}
        onReadMediaText={onReadMediaText}
        onReadMediaMarkdown={onReadMediaMarkdown}
        onReadMediaPdf={onReadMediaPdf}
        onReadMediaBytes={onReadMediaBytes}
        saveName={mediaSaveName}
        viewerEntry={
          eventId
            ? mediaViewerEntryFromMedia(eventId, item.media, item.timestamp_ms)
            : null
        }
        documentSource={documentSource}
      />
    ) : null;
  /**
   * #2111: a hold on a chip opens the people who reacted with it. A mouse has a
   * right button and reaches the same list through `contextmenu`, so the timer
   * only runs for touch and pen.
   */
  function cancelReactionLongPress() {
    if (longPressTimerRef.current !== null) {
      clearTimeout(longPressTimerRef.current);
      longPressTimerRef.current = null;
    }
  }
  function startReactionLongPress(
    event: ReactPointerEvent<HTMLElement>,
    reactionKey: string
  ) {
    if (event.button !== 0 || event.pointerType === "mouse") return;
    cancelReactionLongPress();
    longPressOpenedRef.current = false;
    const anchor = event.currentTarget;
    longPressOriginRef.current = { x: event.clientX, y: event.clientY };
    longPressTimerRef.current = setTimeout(() => {
      longPressTimerRef.current = null;
      longPressOpenedRef.current = true;
      openReactionSenders(reactionKey, anchor);
    }, REACTION_LONG_PRESS_MS);
  }
  /** The pointer crosses a gap between the chip and the list, so closing waits a beat. */
  function cancelReactionHoverClose() {
    if (reactionHoverCloseTimerRef.current !== null) {
      clearTimeout(reactionHoverCloseTimerRef.current);
      reactionHoverCloseTimerRef.current = null;
    }
  }
  function showReactionSendersOnHover(reactionKey: string, anchor: Element) {
    cancelReactionHoverClose();
    if (senderList?.pinned) return;
    senderListAnchorRef.current = anchor;
    setSenderList({ key: reactionKey, pinned: false });
  }
  function scheduleReactionHoverClose() {
    cancelReactionHoverClose();
    reactionHoverCloseTimerRef.current = setTimeout(() => {
      reactionHoverCloseTimerRef.current = null;
      setSenderList((current) => (current?.pinned ? current : null));
    }, REACTION_TOOLTIP_CLOSE_DELAY_MS);
  }
  /**
   * A touch pointer is captured implicitly, so sliding off the chip never fires
   * `pointerleave`; a drag that leaves the slop is a scroll, not a hold.
   */
  function trackReactionLongPress(event: ReactPointerEvent<HTMLElement>) {
    const origin = longPressOriginRef.current;
    if (origin === null || longPressTimerRef.current === null) return;
    if (
      Math.abs(event.clientX - origin.x) > REACTION_LONG_PRESS_SLOP_PX ||
      Math.abs(event.clientY - origin.y) > REACTION_LONG_PRESS_SLOP_PX
    ) {
      cancelReactionLongPress();
    }
  }
  function consumeReactionLongPress(): boolean {
    if (!longPressOpenedRef.current) return false;
    longPressOpenedRef.current = false;
    return true;
  }
  /**
   * Pin the list to a chip. A right-click on the chip that already shows its
   * pinned list closes it; `toggle: false` (the click of a Control-click) only
   * ever opens.
   */
  function openReactionSenders(reactionKey: string, anchor: Element, toggle = true) {
    cancelReactionHoverClose();
    // Where the focus came from: a right-click from the composer must return the
    // caret there, not to the chip the pointer happened to land on.
    if (!senderList?.pinned) {
      const active = document.activeElement;
      senderListReturnFocusRef.current = active instanceof HTMLElement ? active : null;
    }
    senderListAnchorRef.current = anchor;
    if (toggle && senderList?.pinned && senderList.key === reactionKey) {
      // A second right-click on the same chip closes what it opened.
      longPressOpenedRef.current = false;
      setSenderList(null);
      return;
    }
    setSenderList({ key: reactionKey, pinned: true });
  }
  function closeReactionSenders(restoreFocus = true) {
    setSenderList(null);
    longPressOpenedRef.current = false;
    if (!restoreFocus) return;
    const previous = senderListReturnFocusRef.current;
    senderListReturnFocusRef.current = null;
    const chip = senderListAnchorRef.current?.querySelector("button");
    // The list took the focus; return it to the chip, or to whatever held it
    // before the list opened when that control is still on screen.
    const target =
      previous !== null && previous !== document.body && previous.isConnected
        ? previous
        : chip instanceof HTMLElement && !chip.disabled
          ? chip
          : null;
    target?.focus();
  }
  function handleContextMenu(event: MouseEvent<HTMLElement>) {
    if (!onOpenContextMenu) {
      return;
    }
    // #1155: capture the selection synchronously, before the menu takes focus,
    // and only when it is text this row actually renders.
    const selectedText = messageSelectionWithin(event.currentTarget);
    const items = contextMenuItems({
      kind: "message",
      // #2066: the menu's Redact entry is a send-family command too; the row's
      // own redact button already takes the lock (`canWrite && item.can_redact`).
      canManage: canWrite && currentUserId === item.sender,
      canEdit: canWrite && canEditRow,
      canReply: canShowReply,
      hasThread: (item.thread_summary != null || isRoomThreadReply) && presentationContext !== "thread",
      senderUserId: item.sender ?? "",
      currentUserId: currentUserId ?? "",
      roomId,
      eventId: eventId ?? "",
      isIgnored: item.sender ? ignoredUserIds.includes(item.sender) : false,
      selectedText
    });
    if (items.length === 0) {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    onOpenContextMenu(event, {
      kind: "message",
      message: {
        sender: item.sender ?? "",
        room_id: roomId,
        event_id: eventId ?? "",
        body: item.body ?? "",
        reply_count: item.thread_summary?.reply_count ?? 0
      },
      onOpenEdit: openEditForm,
      onReply: submitReply,
      onOpenThread: submitOpenThread,
      selectedText
    }, items);
  }

  const avatar = (
    <EntityAvatar
      avatar={displayActive ? withThumbnail(senderAvatar, "avatar") : null}
      className="avatar-content"
      colorSeed={item.sender}
      fallback={avatarInitial(senderDisplayLabel || item.sender)}
      onRequestAvatarThumbnail={displayMedia ? undefined : onRequestAvatarThumbnail}
    />
  );
  const avatarElement = canStartDirectMessage ? (
    <Tooltip
      label={t("room.messageMember", { name: senderDisplayLabel })}
      placement="below"
    >
      {(tooltipProps) => (
        <button
          className="avatar avatar-button"
          type="button"
          aria-label={t("room.messageMember", { name: senderDisplayLabel })}
          onClick={(event) => {
            event.stopPropagation();
            onStartDirectMessage?.(item.sender!, senderDisplayLabel);
          }}
          {...tooltipProps}
        >
          {avatar}
        </button>
      )}
    </Tooltip>
  ) : (
    <div className="avatar" aria-hidden="true">
      {avatar}
    </div>
  );

  // #2041: a notice line has no hover action bar. It keeps only the two
  // affordances that make sense for a room or membership change — react and
  // pin — so they are defined once here and rendered either in the bar or on
  // the notice line itself.
  const reactionActionControl =
    !isEditing && canShowActionButtons && canWrite && item.can_react ? (
      <div className="reaction-control">
        <Tooltip label={t("timeline.addReaction")} placement="below" align="end">
          {(tooltipProps) => (
            <button
              ref={reactionTriggerRef}
              className="message-action"
              type="button"
              aria-label={t("timeline.addReaction")}
              aria-expanded={isReactionPickerOpen}
              aria-haspopup="dialog"
              onClick={toggleReactionPicker}
              {...tooltipProps}
            >
              <SmilePlus size={14} />
            </button>
          )}
        </Tooltip>
        {reactionPopoverMode === "quick-bar" ? (
          <QuickReactionBar
            anchorRef={reactionTriggerRef}
            anchorPoint={reactionAnchorPoint}
            ownReactionKeys={
              new Set(
                item.reactions
                  .filter((reaction) => reaction.reacted_by_me)
                  .map((reaction) => reaction.key)
              )
            }
            onSelect={submitReaction}
            onOpenFullPicker={openFullReactionPicker}
            onClose={closeReactionPicker}
            onDismiss={dismissReactionPopover}
          />
        ) : null}
        {reactionPopoverMode === "full-picker" ? (
          <LazyEmojiPicker
            anchorRef={reactionTriggerRef}
            align="end"
            placement="below"
            className="timeline-reaction-emoji-picker"
            recentEmojis={recentEmojis}
            customEmojiPacks={customEmojiPacks}
            onRecentEmojisChange={onRecentEmojisChange}
            onSelect={submitReaction}
            onClose={closeReactionPicker}
          />
        ) : null}
      </div>
    ) : null;
  const pinActionControl = !isEditing && canShowPinToggle ? (
    <Tooltip
      label={isPinned ? t("timeline.unpinMessage") : t("timeline.pinMessage")}
      placement="below"
      align="end"
    >
      {(tooltipProps) => (
        <button
          className="message-action"
          type="button"
          aria-label={isPinned ? t("timeline.unpinMessage") : t("timeline.pinMessage")}
          aria-pressed={isPinned}
          onClick={isPinned ? submitUnpin : submitPin}
          {...tooltipProps}
        >
          {isPinned ? <PinOff size={14} /> : <Pin size={14} />}
        </button>
      )}
    </Tooltip>
  ) : null;

  // #2041: a notice line keeps the read-only menu (copy, permalink, view
  // source) but has no bar to put it in, so it renders on the line instead.
  const messageActionMenuControl = !isEditing && canShowMessageActionMenu ? (
    <div className="message-action-menu-control" ref={actionMenuControlRef}>
      <Tooltip label={t("timeline.messageActions")} placement="below" align="end">
        {(tooltipProps) => (
          <button
            ref={actionMenuTriggerRef}
            className="message-action"
            type="button"
            aria-label={t("timeline.messageActions")}
            aria-expanded={isActionMenuOpen}
            aria-haspopup="menu"
            onClick={openActionMenu}
            {...tooltipProps}
          >
            <MoreHorizontal size={14} />
          </button>
        )}
      </Tooltip>
      {isActionMenuOpen ? (
        <FloatingLayer>
        <div
          ref={actionMenuListRef}
          className="message-action-menu"
          role="menu"
          aria-label={t("timeline.messageActions")}
          style={forwardListStyle(actionMenuPlacement)}
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              event.preventDefault();
              closeActionMenu();
              return;
            }
            if (event.key === "Tab") {
              // The menu is in the body-level layer, so the browser's Tab walk
              // never visits its rows in document order: walk it here, and
              // leave the menu at either end.
              event.preventDefault();
              const next = menuTabTarget(event.currentTarget, event.shiftKey);
              if (next) {
                next.focus();
              } else {
                closeActionMenu();
              }
              return;
            }
            onMenuKeyDown(event, event.currentTarget);
          }}
        >
          <div ref={actionMenuContentRef} className="message-action-menu-list">
          {senderAliasTarget ? (
            <button
              ref={firstActionMenuItemRef}
              className="message-action-menu-item"
              type="button"
              role="menuitem"
              onClick={() => {
                onOpenAliasDialog?.(senderAliasTarget);
                closeActionMenu();
              }}
            >
              <Edit3 size={14} aria-hidden="true" />
              <span>
                {t(
                  aliasTargetIsActive(senderAliasTarget)
                    ? "room.editAliasForMember"
                    : "room.setAliasForMember",
                  { name: senderAliasTarget.displayLabel }
                )}
              </span>
            </button>
          ) : null}
          {canToggleSaved ? (
            <button
              ref={!senderAliasTarget ? firstActionMenuItemRef : undefined}
              className="message-action-menu-item"
              type="button"
              role="menuitem"
              onClick={toggleSavedMessage}
            >
              {isSaved ? (
                <BookmarkMinus size={14} aria-hidden="true" />
              ) : (
                <Bookmark size={14} aria-hidden="true" />
              )}
              <span>
                {t(isSaved ? "savedMessages.unsaveAction" : "savedMessages.saveAction")}
              </span>
            </button>
          ) : null}
          {canCopyMessage ? (
            <button
              ref={!senderAliasTarget && !canToggleSaved ? firstActionMenuItemRef : undefined}
              className="message-action-menu-item"
              type="button"
              role="menuitem"
              onClick={copyMessageBody}
            >
              <Copy size={14} aria-hidden="true" />
              <span>{t("timeline.copyMessage")}</span>
            </button>
          ) : null}
          {canCopyPermalink ? (
            <button
              ref={
                !senderAliasTarget && !canToggleSaved && !canCopyMessage
                  ? firstActionMenuItemRef
                  : undefined
              }
              className="message-action-menu-item"
              type="button"
              role="menuitem"
              onClick={copyPermalink}
            >
              <span aria-hidden="true" />
              <span>{t("timeline.copyPermalink")}</span>
            </button>
          ) : null}
          {canViewSource ? (
            <button
              ref={
                !senderAliasTarget &&
                !canToggleSaved &&
                !canCopyMessage &&
                !canCopyPermalink
                  ? firstActionMenuItemRef
                  : undefined
              }
              className="message-action-menu-item"
              type="button"
              role="menuitem"
              onClick={loadMessageSource}
            >
              <FileCode2 size={14} aria-hidden="true" />
              <span>{t("timeline.viewSource")}</span>
            </button>
          ) : null}
          {canForward ? (
            <div className="message-forward-menu-control" ref={forwardMenuItemRef}>
              <button
                ref={
                  !senderAliasTarget &&
                  !canToggleSaved &&
                  !canCopyMessage &&
                  !canCopyPermalink &&
                  !canViewSource
                    ? firstActionMenuItemRef
                    : undefined
                }
                className="message-action-menu-item"
                type="button"
                role="menuitem"
                aria-haspopup="menu"
                aria-expanded={isForwardMenuOpen}
                onClick={() => setForwardMenuOpen((current) => !current)}
              >
                <Forward size={14} aria-hidden="true" />
                <span>{t("timeline.forwardMessage")}</span>
              </button>
              {isForwardMenuOpen ? (
                <FloatingLayer>
                  {/* #2078: the list is bounded by the space its anchor leaves
                      and scrolls its own rows, so every room is reachable and a
                      focused row can always be brought into view. */}
                  <div
                    ref={forwardMenuListRef}
                    className="message-forward-menu"
                    role="menu"
                    aria-label={t("timeline.forwardMessage")}
                    style={forwardListStyle(forwardMenuPlacement)}
                    onKeyDown={(event) => {
                      if (event.key === "Escape") {
                        event.preventDefault();
                        event.stopPropagation();
                        closeForwardList();
                        return;
                      }
                      if (event.key === "Tab") {
                        // #2078: the list is in the body-level layer, so the
                        // browser's own Tab walk never reaches these rows in
                        // document order. Tab is walked here instead, and at
                        // either end it leaves the list — forwards it would
                        // otherwise wrap out of the document with the panel
                        // still open and Escape no longer able to reach it.
                        const next = menuTabTarget(event.currentTarget, event.shiftKey);
                        if (!next) {
                          event.preventDefault();
                          event.stopPropagation();
                          closeForwardList();
                          return;
                        }
                        event.preventDefault();
                        event.stopPropagation();
                        next.focus();
                        return;
                      }
                      // Roving stays inside the list: the outer menu must not
                      // move the focus back out on the same key press.
                      if (ROVING_MENU_KEYS.has(event.key)) {
                        event.stopPropagation();
                      }
                      onMenuKeyDown(event, event.currentTarget);
                    }}
                  >
                    {forwardDestinations.map((destination) => (
                      <button
                        className="message-action-menu-item"
                        type="button"
                        role="menuitem"
                        key={destination.room_id}
                        onClick={(event) =>
                          submitForward(destination.room_id, event.currentTarget)
                        }
                        // Whichever way focus arrives — Tab, the arrows, or the
                        // browser's own focus walk — its row comes into view.
                        onFocus={(event) =>
                          event.currentTarget.scrollIntoView({ block: "nearest" })
                        }
                      >
                        <MessageCircle size={14} aria-hidden="true" />
                        <span dir="auto">{destination.display_name}</span>
                      </button>
                    ))}
                  </div>
                </FloatingLayer>
              ) : null}
            </div>
          ) : null}
          </div>
        </div>
        </FloatingLayer>
      ) : null}
    </div>
  ) : null;

  return (
    <article
      className={`message${isTarget ? " pinned-target" : ""}${
        isContinuation ? " is-continuation" : ""
      }${isNoticeRow ? " message-notice-row" : ""}`}
      data-item-id={domId}
      data-row-id={domId}
      data-content-event-id={eventId ?? undefined}
      data-activity-event-id={activityId ?? undefined}
      data-send-state={sendStateKind ?? undefined}
      data-event-id={activityId ?? undefined}
      data-redacted={isRedacted || undefined}
      data-reply={item.in_reply_to_event_id ? "true" : undefined}
      data-message-kind={messageKind}
      data-thread-reply={isRoomThreadReply || undefined}
      onContextMenu={handleContextMenu}
      onMouseDown={(event) => {
        // #1155: a right-button mousedown collapses the DOM selection before
        // `contextmenu` reaches us, so the selected-text actions would lose the
        // text the user aimed at. Suppress the default only for that case, and
        // only when the selection is this row's own message text.
        if (event.button === 2 && messageSelectionWithin(event.currentTarget)) {
          event.preventDefault();
        }
      }}
    >
      {isNoticeRow ? null : avatarElement}
      <div className="message-main">
        {isRoomThreadReply ? (
          <div className="thread-reply-origin">
            <Reply size={13} aria-hidden="true" />
            <span>
              {threadOrigin}
              {threadRootItem?.timestamp_ms != null ? (
                <> · {formatMessageTimestamp(threadRootItem.timestamp_ms, undefined, "activity")}</>
              ) : null}
            </span>
          </div>
        ) : null}
        <div className="message-heading">
          <MessageMeta
            senderDisplayLabel={senderDisplayLabel}
            // #2041: a collapsed notice line carries no timestamp — Element's
            // information tiles show one line of text, and the time would sit
            // between the sender and the sentence that continues it. Once the
            // reader opens the group, each event's own time is what tells the
            // rows apart.
            timestampMs={
              isNoticeRow
                ? noticeGroupExpanded
                  ? postingTimestampMs
                  : null
                : postingTimestampMs
            }
            isEdited={item.is_edited}
            isRedacted={isRedacted}
            sendStateKind={sendStateKind}
            presence={presence}
            onOpenSenderProfile={
              senderProfileUserId && onOpenSenderProfile
                ? () => onOpenSenderProfile(roomId, senderProfileUserId)
                : undefined
            }
            onOpenSenderDeviceAdvisory={
              senderProfileUserId && senderHasUnconfirmedDevices && onOpenSenderDeviceAdvisory
                ? () =>
                    onOpenSenderDeviceAdvisory({
                      roomId,
                      userId: senderProfileUserId,
                      senderDisplayLabel
                    })
                : undefined
            }
          />
        </div>
        {isNoticeRow && !noticeNamesSender ? " " : null}
        {replyQuoteContent}
        {isRoomThreadReply && !isEditing ? (
          <div
            onClick={(event) => {
              const target = event.target;
              if (!(target instanceof Element) || event.defaultPrevented) return;
              const control = target.closest(
                "a, button, input, select, textarea, [role='button'], [role='link'], [tabindex]"
              );
              if (event.currentTarget.contains(control) || window.getSelection()?.isCollapsed === false) return;
              submitOpenThread();
            }}
          >
            {mediaContent}
            {hideStandaloneRemoteGifBody ? null : bodyContent}
            {eventId && hasReadableContent ? (
              <span className="thread-reply-end" aria-hidden="true" data-thread-reply-end={eventId} />
            ) : null}
          </div>
        ) : (
          <>
            {mediaContent}
            {hideStandaloneRemoteGifBody ? null : bodyContent}
          </>
        )}
        {!isRedacted && remoteGifs.length > 0 ? (
          <div className="timeline-remote-gif-list">
            {remoteGifs.map((gif, index) => (
              <TimelineRemoteGifCard
                key={gif.url}
                gif={gif}
                displayControlled={displayControlled}
                displayActive={displayActive}
                displayState={displayControlled ? displayMedia[`gif:${index}`] : undefined}
              />
            ))}
          </div>
        ) : null}
        {isRoomThreadReply && !isEditing ? (
          <button
            type="button"
            className="thread-reply-open"
            aria-label={t("timeline.openThreadSummary", {
              summary: replyCountLabel ? `${threadOrigin} · ${replyCountLabel}` : threadOrigin
            })}
            onClick={submitOpenThread}
          >
            {replyCountLabel ? <>{replyCountLabel} · </> : null}
            {t("threads.open")}
          </button>
        ) : null}
        {isNoticeGroupHead && noticeGroupId && onToggleNoticeGroup ? (
          <button
            className="message-notice-group-toggle"
            type="button"
            aria-label={t("timeline.noticeGroupToggle", { count: noticeGroupCount })}
            aria-expanded={noticeGroupExpanded}
            onClick={() => onToggleNoticeGroup(noticeGroupId)}
          >
            {" · "}
            {noticeGroupCount}
          </button>
        ) : null}
        {isNoticeRow && (reactionActionControl || pinActionControl || messageActionMenuControl) ? (
          <span className="message-notice-controls">
            {reactionActionControl}
            {pinActionControl}
            {messageActionMenuControl}
          </span>
        ) : null}
        {!isRedacted && eventId && visibleLinkPreviews.length > 0 ? (
          <div className="link-preview-cards">
            {visibleLinkPreviews.map((preview) => {
              const previewUrl = toExternalHttpUrl(preview.url);
              return (
                <div
                  key={preview.url}
                  className="link-preview-card"
                  data-link-preview-state={preview.state}
                >
                  <a
                    className="link-preview-main"
                    href={previewUrl || undefined}
                    target="_blank"
                    rel="noopener noreferrer"
                    onClick={(event) => {
                      event.preventDefault();
                      if (previewUrl) {
                        void openExternalHttpUrl(previewUrl);
                      }
                    }}
                  >
                    {displayActive && preview.image?.thumbnail && thumbnailSourceUrl(preview.image.thumbnail) ? (
                      <img
                        src={thumbnailSourceUrl(preview.image.thumbnail) ?? undefined}
                        alt={""}
                        className="link-preview-image"
                      />
                    ) : (
                      <span className="link-preview-image-placeholder" aria-hidden="true" />
                    )}
                    <div className="link-preview-text">
                      {preview.title ? (
                        <div className="link-preview-title">{preview.title}</div>
                      ) : null}
                      {preview.description ? (
                        <div className="link-preview-description">{preview.description}</div>
                      ) : null}
                      <div className="link-preview-url">{preview.url}</div>
                    </div>
                  </a>
                  <button
                    type="button"
                    className="link-preview-hide"
                    onClick={() => onHideLinkPreview(roomId, eventId)}
                    aria-label={t("timeline.linkPreviewHide")}
                  >
                    ×
                  </button>
                </div>
              );
            })}
          </div>
        ) : null}
        {transactionId && rawSendStateKind === "notSent" ? (
          <div className="message-send-actions">
            {canRetrySend(canWrite) ? (
              <button className="message-send-action" type="button" onClick={submitRetrySend}>
                <RefreshCw size={13} aria-hidden="true" />
                <span>{t("timeline.resendSend")}</span>
              </button>
            ) : null}
            <button
              className="message-send-action danger"
              type="button"
              onClick={submitCancelSend}
            >
              <Trash2 size={13} aria-hidden="true" />
              <span>{t("timeline.deleteSend")}</span>
            </button>
          </div>
        ) : null}
        {transactionId && rawSendStateKind === "sending" && canCancelSend() ? (
          <div className="message-send-actions">
            <button className="message-send-action" type="button" onClick={submitCancelSend}>
              <XCircle size={13} aria-hidden="true" />
              <span>{t("timeline.cancelSend")}</span>
            </button>
          </div>
        ) : null}
        {item.unable_to_decrypt && onRequestHistoryKeys ? (
          <HistoryKeyRecoveryControl state={historyKeyRecovery} onRequest={() => onRequestHistoryKeys(roomId, false)} />
        ) : null}
        {canRequestRoomKey ? (
          <div className="message-send-actions">
            <button className="message-send-action" type="button" onClick={requestRoomKey}>
              <KeyRound size={13} aria-hidden="true" />
              <span>{t("timeline.requestRoomKey")}</span>
            </button>
          </div>
        ) : null}
        {item.unable_to_decrypt?.recovery_stage ? (
          <p className="profile-settings-hint">
            {recoveryStageText(t, item.unable_to_decrypt.recovery_stage)}
          </p>
        ) : null}
        {item.unable_to_decrypt?.recovery_guidance ? (
          <p className="profile-settings-hint error">
            {recoveryGuidanceText(t, item.unable_to_decrypt.recovery_guidance)}
          </p>
        ) : null}
        {keyRequestPending || item.request_state ? (
          <p
            className={
              (item.request_state?.stage === "withheld" ||
                item.request_state?.stage === "still_waiting") &&
              item.request_state
                ? "profile-settings-hint error"
                : item.request_state?.stage === "decryption_recovered"
                  ? "profile-settings-hint success"
                  : "profile-settings-hint"
            }
          >
            {keyRequestStateText(
              t,
              item.request_state?.stage ?? "sent",
              item.request_state?.withheldCode ?? null
            )}
          </p>
        ) : null}
        {canShowThreadSummary ? (
          <div className="thread-summary">
            <button
              className="thread-summary-chip"
              type="button"
              aria-label={t("timeline.openThreadSummary", {
                summary: threadNotificationsText
                  ? `${threadSummaryText} · ${threadNotificationsText}`
                  : threadSummaryText
              })}
              onClick={submitOpenThread}
            >
              <MessageCircle size={13} />
              <span>
                {threadSummary && threadSummary.template ? (
                  <ThreadSummaryTemplateText
                    template={threadSummary.template}
                    values={threadSummary.values}
                  />
                ) : (
                  threadSummary?.count
                )}
              </span>
              {threadUnreadCount > 0 ? (
                <span className="thread-summary-unread-badge" aria-hidden="true" title={threadNotificationsText}>
                  {formatCappedUnread(threadUnreadCount)}
                </span>
              ) : null}
            </button>
            {item.thread_summary?.latest_timestamp_ms != null ? (
              <div className="thread-latest-reply">
                <span>{t("timeline.latestReplyAt")}</span>
                <MessageTimestamp timestampMs={item.thread_summary.latest_timestamp_ms} style="activity" />
              </div>
            ) : null}
          </div>
        ) : null}
        {isPinned || canShowReactions || receiptTotalCount > 0 ? (
          <div className="message-status-row">
            {isPinned ? (
              <span className="message-pin-badge">
                <Pin aria-hidden="true" size={12} />
                <span>{t("timeline.pinnedMessage")}</span>
              </span>
            ) : null}
            {canShowReactions ? (
              <div className="message-reactions">
                {item.reactions.map((reaction, index) => {
                  const isCustomEmojiReaction = reaction.key.startsWith("mxc://");
                  const customEmojiMeta = isCustomEmojiReaction
                    ? findCustomEmojiByMxc(imagePacks, reaction.key, roomId)
                    : null;
                  const reactionAccessibleKey = customEmojiMeta
                    ? `:${customEmojiMeta.shortcode}:`
                    : reaction.key;
                  const ariaLabel = t("timeline.reactionSummary", {
                    key: reactionAccessibleKey,
                    count: reaction.count
                  });
                  const reactionKeyVisual = isCustomEmojiReaction ? (
                    <CustomEmojiImage
                      mxcUri={reaction.key}
                      alt={reactionAccessibleKey}
                      title={customEmojiMeta ? `:${customEmojiMeta.shortcode}:` : reaction.key}
                      className="reaction-custom-emoji"
                      passive={displayControlled}
                      thumbnailOverride={
                        displayControlled
                          ? displayActive
                            ? displayMediaToEmojiThumbnail(
                                displayMedia[`reaction:${reaction.key}`]
                              )
                            : undefined
                          : undefined
                      }
                      dataCustomEmojiMxc
                    />
                  ) : (
                    reactionKeyDisplayText(reaction.key)
                  );
                  const pillKey = `${reaction.key}:${reaction.my_reaction_event_id ?? index}`;
                  // #2111: the shell owns the right-click and long-press. A
                  // read-only chip stays `disabled` (#2066) and a disabled
                  // control swallows pointer events, so the shell is told to
                  // keep receiving them through CSS (`pointer-events: none`).
                  const shell = (pill: ReactNode) => (
                    <span
                      className="reaction-pill-shell"
                      key={pillKey}
                      onContextMenu={(event) => {
                        event.preventDefault();
                        event.stopPropagation();
                        cancelReactionLongPress();
                        openReactionSenders(reaction.key, event.currentTarget);
                      }}
                      onFocus={(event) =>
                        showReactionSendersOnHover(reaction.key, event.currentTarget)
                      }
                      onBlur={(event) => {
                        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
                          scheduleReactionHoverClose();
                        }
                      }}
                      onPointerDown={(event) => startReactionLongPress(event, reaction.key)}
                      onPointerEnter={(event) => {
                        if (event.pointerType === "touch") return;
                        showReactionSendersOnHover(reaction.key, event.currentTarget);
                      }}
                      onPointerMove={trackReactionLongPress}
                      onPointerUp={cancelReactionLongPress}
                      onPointerCancel={cancelReactionLongPress}
                      onPointerLeave={() => {
                        cancelReactionLongPress();
                        scheduleReactionHoverClose();
                      }}
                    >
                      {pill}
                    </span>
                  );
                  if (!eventId) {
                    return shell(
                      <span
                        aria-label={ariaLabel}
                        className="reaction-pill"
                        data-reacted-by-me={reaction.reacted_by_me || undefined}
                      >
                        <span className="reaction-pill-key" dir="auto">
                          {reactionKeyVisual}
                        </span>
                        <span className="reaction-pill-count">{reaction.count}</span>
                      </span>
                    );
                  }
                  return shell(
                    <button
                      aria-label={ariaLabel}
                      className="reaction-pill"
                      data-reacted-by-me={reaction.reacted_by_me || undefined}
                      type="button"
                      aria-pressed={reaction.reacted_by_me}
                      // A right-click (or the ContextMenu key) opens the list, so
                      // the chip announces one; a plain click still toggles.
                      aria-haspopup="dialog"
                      disabled={!canWrite}
                      onClick={(event) => {
                        // #2249: a Control-click is the macOS right-click. It
                        // opens the list and never toggles the reaction.
                        if (event.ctrlKey) {
                          const shell = event.currentTarget.closest(".reaction-pill-shell");
                          if (shell) openReactionSenders(reaction.key, shell, false);
                          return;
                        }
                        // A long press already opened the sender list; the click
                        // that ends it is not a toggle.
                        if (consumeReactionLongPress()) return;
                        if (reaction.reacted_by_me) {
                          if (reaction.my_reaction_event_id) {
                            onRedactReaction(
                              roomId,
                              eventId,
                              reaction.key,
                              reaction.my_reaction_event_id
                            );
                          }
                        } else {
                          onSendReaction(roomId, eventId, reaction.key);
                        }
                      }}
                    >
                      <span className="reaction-pill-key" dir="auto">
                        {reactionKeyVisual}
                      </span>
                      <span className="reaction-pill-count">{reaction.count}</span>
                    </button>
                  );
                })}
              </div>
            ) : null}
            {senderListGroup ? (
              // `display: contents`: only React's enter/leave tracking, which
              // follows the portal, is wanted, so the pointer can cross the gap
              // to the hover list and keep it open.
              <span
                style={{ display: "contents" }}
                onPointerEnter={cancelReactionHoverClose}
                onPointerLeave={() => {
                  if (!senderListPinned) scheduleReactionHoverClose();
                }}
              >
              <ReactionSenders
                anchorRef={senderListAnchorRef}
                focusOnOpen={senderListPinned}
                currentUserId={currentUserId}
                open
                profiles={reactionSendersByUserId}
                reactionLabel={reactionKeyDisplayText(senderListGroup.key)}
                senders={senderListGroup.sender_preview}
                totalCount={senderListGroup.count}
                onClose={closeReactionSenders}
                onOpenProfile={
                  onOpenSenderProfile
                    ? (userId) => onOpenSenderProfile(roomId, userId)
                    : undefined
                }
                onRequestAvatarThumbnail={onRequestAvatarThumbnail}
              />
              </span>
            ) : null}
            {receiptTotalCount > 0 ? (
              <ReceiptReaders
                displayActive={displayActive}
                accountTabId={accountTabId}
                overflowCount={receiptOverflowCount}
                receipts={displayMedia ? receipts.map((receipt, index) => ({ ...receipt, avatar: withThumbnail(receipt.avatar, `receipt:${index}`) })) : receipts}
                source={receiptSource}
                totalCount={receiptTotalCount}
                onRequestAvatarThumbnail={displayMedia ? undefined : onRequestAvatarThumbnail}
              />
            ) : null}
          </div>
        ) : null}
      </div>
      {isNoticeRow ? null : (
        <div className="message-actions message-actions-floating">
        {reactionActionControl}
        {!isEditing && canShowReply ? (
          <Tooltip label={replyLabel} placement="below" align="end">
            {(tooltipProps) => (
              <button
                {...tooltipProps}
                className="message-action"
                type="button"
                aria-label={replyLabel}
                onClick={submitReply}
              >
                <Reply
                  size={14}
                  aria-hidden="true"
                  data-message-action-icon="reply"
                />
              </button>
            )}
          </Tooltip>
        ) : null}
        {!isEditing && canShowReplyInThread ? (
          <Tooltip label={replyInThreadLabel} placement="below" align="end">
            {(tooltipProps) => (
              <button
                {...tooltipProps}
                className="message-action"
                type="button"
                aria-label={replyInThreadLabel}
                onClick={submitOpenThread}
              >
                <MessageCircle
                  size={14}
                  aria-hidden="true"
                  data-message-action-icon="reply-in-thread"
                />
              </button>
            )}
          </Tooltip>
        ) : null}
        {!isEditing && canShowActionButtons && canWrite && canEditRow ? (
          <Tooltip label={t("timeline.editMessage")} placement="below" align="end">
            {(tooltipProps) => (
              <button
                className="message-action"
                type="button"
                aria-label={t("timeline.editMessage")}
                onClick={openEditForm}
                {...tooltipProps}
              >
                <Edit3 size={14} />
              </button>
            )}
          </Tooltip>
        ) : null}
        {pinActionControl}
        {messageActionMenuControl}
        {!isEditing && canShowActionButtons && canWrite && item.can_redact ? (
          <Tooltip label={t("timeline.redactMessage")} placement="below" align="end">
            {(tooltipProps) => (
              <button
                className="message-action"
                type="button"
                aria-label={t("timeline.redactMessage")}
                onClick={submitRedaction}
                {...tooltipProps}
              >
                <Trash2 size={14} />
              </button>
            )}
          </Tooltip>
        ) : null}
      </div>
      )}
    </article>
  );
}

export function aliasTargetIsActive(target: TimelineAliasTarget): boolean {
  const displayLabel = target.displayLabel.trim();
  const originalDisplayLabel = target.originalDisplayLabel.trim();
  return Boolean(displayLabel && originalDisplayLabel && displayLabel !== originalDisplayLabel);
}

/** #2111: a hold on a chip opens its sender list after this delay. */
const REACTION_LONG_PRESS_MS = 500;
/** A hold that drifts further than this is a scroll or a swipe, not a hold. */
const REACTION_LONG_PRESS_SLOP_PX = 8;

/**
 * The notice keys whose localized sentence begins with `{sender}` (#2041).
 * Their row shows the name as the profile button instead of repeating it, and
 * they need no separator because the sentence continues after the name itself
 * (" changed their display name", "が表示名を変更しました", " 님이 …").
 */
const NOTICE_KEYS_NAMING_THE_SENDER: ReadonlySet<TimelineNoticeI18nKey> = new Set([
  "timeline.notice.profileDisplayNameChanged",
  "timeline.notice.profileAvatarChanged",
  "timeline.notice.profileDisplayNameAndAvatarChanged",
  "timeline.notice.profileUpdated"
]);

function syntheticDateDividerTimestampMs(
  syntheticId: string | null,
  timestampMs: number | null
): number | null {
  if (!syntheticId?.startsWith("date-divider-")) {
    return null;
  }
  if (timestampMs !== null) {
    return timestampMs;
  }
  const parsed = Number(syntheticId.slice("date-divider-".length));
  return Number.isFinite(parsed) ? parsed : null;
}

function formatDateDividerLabel(timestampMs: number): string {
  return uiDateTimeFormat({
    weekday: "short",
    year: "numeric",
    month: "short",
    day: "numeric"
  }).format(new Date(timestampMs));
}

function thumbnailSourceUrl(thumbnail: AvatarThumbnailState | null | undefined): string | null {
  return thumbnail?.kind === "ready"
    ? renderableThumbnailSourceUrl(thumbnail.source_ref)
    : null;
}

// An unresolved original has no sender yet; avoid presenting it as an unknown user.
function replyQuoteShowsSender(quote: NonNullable<TimelineItem["reply_quote"]>): boolean {
  return Boolean(quote.sender_label) || (quote.state !== "loading" && quote.state !== "failed");
}

function localizedTimelineItemBody(item: TimelineItem): string {
  const notice = item.notice_i18n;
  switch (notice?.key) {
    case "timeline.notice.profileDisplayNameChanged":
    case "timeline.notice.profileAvatarChanged":
    case "timeline.notice.profileDisplayNameAndAvatarChanged":
    case "timeline.notice.profileUpdated":
      return t(notice.key, { sender: peopleFacingLabel(item.sender_label) });
    case "timeline.notice.roomTopicSet":
      return t("timeline.notice.roomTopicSet", { value: notice?.value ?? "" });
    case "timeline.notice.roomTopicChanged":
      return t("timeline.notice.roomTopicChanged", { value: notice?.value ?? "" });
    case "timeline.notice.roomTopicRemoved":
      return t("timeline.notice.roomTopicRemoved", { value: notice?.value ?? "" });
    case "timeline.notice.roomAvatarChanged":
      return t("timeline.notice.roomAvatarChanged", { value: notice?.value ?? "" });
    case "timeline.notice.roomAvatarRemoved":
      return t("timeline.notice.roomAvatarRemoved", { value: notice?.value ?? "" });
    case "timeline.notice.roomThirdPartyInvite":
      return t("timeline.notice.roomThirdPartyInvite", { value: notice?.value ?? "" });
    case "timeline.notice.roomUpgraded":
      return t("timeline.notice.roomUpgraded", { value: notice?.value ?? "" });
    case "timeline.notice.malformedEvent":
      return t("timeline.notice.malformedEvent", { value: notice?.value ?? "" });
    case "timeline.notice.unsupportedMessage":
      return t("timeline.notice.unsupportedMessage", { value: notice?.value ?? "" });
    case "timeline.notice.unableToDecrypt":
      return t("timeline.notice.unableToDecrypt", { value: notice?.value ?? "" });
    case "timeline.notice.poll":
      return t("timeline.notice.poll", { value: notice?.value ?? "" });
    case "timeline.notice.liveLocation":
      return t("timeline.notice.liveLocation", { value: notice?.value ?? "" });
    case "timeline.notice.call":
      return t("timeline.notice.call", { value: notice?.value ?? "" });
    case "timeline.notice.roomCreate":
      return t("timeline.notice.roomCreate");
    case "timeline.notice.roomPowerLevels":
      return t("timeline.notice.roomPowerLevels");
    case "timeline.notice.roomGuestAccess":
      return t("timeline.notice.roomGuestAccess");
    case "timeline.notice.roomEncryption":
      return t("timeline.notice.roomEncryption");
    case "timeline.notice.spaceParent":
      return t("timeline.notice.spaceParent");
    case "timeline.notice.roomJoinRules":
      return t("timeline.notice.roomJoinRules");
    case "timeline.notice.roomHistoryVisibility":
      return t("timeline.notice.roomHistoryVisibility");
    case "timeline.notice.roomPinnedEvents":
      return t("timeline.notice.roomPinnedEvents");
    case "timeline.notice.roomPinnedEventPinned":
      return t("timeline.notice.roomPinnedEventPinned");
    case "timeline.notice.roomPinnedEventUnpinned":
      return t("timeline.notice.roomPinnedEventUnpinned");
    case "timeline.notice.roomNameSet":
      return t("timeline.notice.roomNameSet", {
        newName: notice.new_name ?? ""
      });
    case "timeline.notice.roomNameChanged":
      return t("timeline.notice.roomNameChanged", {
        oldName: notice.old_name ?? "",
        newName: notice.new_name ?? ""
      });
    case "timeline.notice.roomNameRemoved":
      return t("timeline.notice.roomNameRemoved");
    case "timeline.notice.roomNameChangedGeneric":
      return t("timeline.notice.roomNameChangedGeneric");
    default:
      return item.body ?? "";
  }
}

/**
 * A thread summary chip's composed parts (#1378).
 *
 * The chip interpolates the latest sender's display name and the latest reply
 * preview into a catalog template. Rendered as one string, an RTL sender name
 * ending in a neutral (its trailing `!`) resolves against the LTR template
 * instead of against the name, and an RTL preview drags the trailing timestamp
 * into its own run. Those values are therefore kept out of the string: the chip
 * renders each of them in its own `dir="auto"` element (i18n "Remote/user text …
 * is rendered with dir=auto at the UI boundary"), and the accessible name wraps
 * them in FSI…PDI because an attribute cannot carry elements.
 */
interface ThreadSummaryParts {
  /** Catalog template holding the separators; null when only the count shows. */
  template: MessageId | null;
  /** Template values, by placeholder name. */
  values: Record<string, string>;
  count: string;
  timestamp: string | null;
}

/** Template values that carry remote/user text and need their own direction. */
const THREAD_SUMMARY_USER_TEXT_PLACEHOLDERS = new Set(["sender", "preview"]);

/**
 * Splits a catalog template such as `"{count} · {sender}: {preview}"` into its
 * literal text and its `{placeholder}` tokens, in order. The template keeps
 * owning the wording and its separators; the caller decides how each value is
 * rendered.
 */
function catalogTemplateParts(template: string): Array<{ placeholder: string | null; text: string }> {
  const parts: Array<{ placeholder: string | null; text: string }> = [];
  let cursor = 0;
  for (const match of template.matchAll(MESSAGE_PLACEHOLDER_PATTERN)) {
    const index = match.index ?? 0;
    if (index > cursor) {
      parts.push({ placeholder: null, text: template.slice(cursor, index) });
    }
    parts.push({ placeholder: match[1] ?? null, text: "" });
    cursor = index + match[0].length;
  }
  if (cursor < template.length) {
    parts.push({ placeholder: null, text: template.slice(cursor) });
  }
  return parts;
}

/** A catalog template with its user text isolated in `dir="auto"` elements. */
function ThreadSummaryTemplateText({
  template,
  values
}: {
  template: MessageId;
  values: Record<string, string>;
}) {
  return (
    <>
      {catalogTemplateParts(t(template)).map((part, index) => {
        if (part.placeholder === null) {
          return <Fragment key={index}>{part.text}</Fragment>;
        }
        const value = values[part.placeholder] ?? `{${part.placeholder}}`;
        return THREAD_SUMMARY_USER_TEXT_PLACEHOLDERS.has(part.placeholder) ? (
          <span dir="auto" key={index}>
            {value}
          </span>
        ) : (
          <Fragment key={index}>{value}</Fragment>
        );
      })}
    </>
  );
}

/** The chip's plain text, for the accessible name (`aria-label` takes a string). */
function formatThreadSummaryText(parts: ThreadSummaryParts): string {
  const summary = parts.template
    ? catalogTemplateParts(t(parts.template))
        .map((part) =>
          part.placeholder === null
            ? part.text
            : THREAD_SUMMARY_USER_TEXT_PLACEHOLDERS.has(part.placeholder)
              ? `\u2068${parts.values[part.placeholder] ?? `{${part.placeholder}}`}\u2069`
              : parts.values[part.placeholder] ?? `{${part.placeholder}}`
        )
        .join("")
    : parts.count;
  return parts.timestamp ? `${summary} · ${parts.timestamp}` : summary;
}

function formatThreadSummary(
  replyCount: number,
  latestSender: string | null,
  latestPreview: string | null,
  latestTimestampMs: number | null
): ThreadSummaryParts {
  const count = t(
    replyCount === 1 ? "timeline.threadReplyCountOne" : "timeline.threadReplyCountMany",
    { count: replyCount }
  );
  const timestamp = formatMessageTimestamp(latestTimestampMs);
  if (latestSender && latestPreview) {
    return {
      template: "timeline.threadSummaryWithPreview",
      values: { count, sender: latestSender, preview: latestPreview },
      count,
      timestamp
    };
  }
  if (latestPreview) {
    return {
      template: "timeline.threadSummaryWithBody",
      values: { count, preview: latestPreview },
      count,
      timestamp
    };
  }
  if (latestSender) {
    return {
      template: "timeline.threadSummaryWithSender",
      values: { count, sender: latestSender },
      count,
      timestamp
    };
  }
  return { template: null, values: { count }, count, timestamp };
}

function recoveryStageText(
  t: (key: import("../../i18n/messages").MessageId) => string,
  stage: string
): string {
  switch (stage) {
    case "checking_local":
      return t("timeline.recoveryCheckingLocal");
    case "checking_backup":
      return t("timeline.recoveryCheckingBackup");
    case "requesting_own_devices":
      return t("timeline.recoveryRequestingDevices");
    case "repairing_olm":
      return t("timeline.recoveryRepairingOlm");
    case "waiting_for_key":
      return t("timeline.recoveryWaitingForKey");
    case "key_received":
    case "retrying_decryption":
      return t("timeline.recoveryRetrying");
    case "recovered":
      return t("timeline.recoveryRecovered");
    case "temporarily_failed":
      return t("timeline.recoveryTemporarilyFailed");
    case "automatic_paths_exhausted":
      return t("timeline.recoveryExhausted");
    case "unrecoverable_no_known_holder":
      return t("timeline.recoveryUnrecoverable");
    default:
      return "";
  }
}

function recoveryGuidanceText(
  t: (key: import("../../i18n/messages").MessageId) => string,
  guidance: string
): string {
  switch (guidance) {
    case "another_own_device":
      return t("timeline.recoveryGuidanceAnotherDevice");
    case "backup_unavailable":
      return t("timeline.recoveryGuidanceBackup");
    case "sender_reshare_may_recover":
      return t("timeline.recoveryGuidanceSenderMessage");
    case "ask_sender_to_repost":
      return t("timeline.recoveryGuidanceRepost");
    default:
      return "";
  }
}

function keyRequestStateText(
  t: (key: import("../../i18n/messages").MessageId) => string,
  stage: string,
  withheldCode: string | null
): string {
  switch (stage) {
    case "sent":
    case "automatic":
      return t("timeline.keyRequestAwaiting");
    case "still_waiting":
      return t("timeline.keyRequestStillWaiting");
    case "withheld":
      return withheldCodeText(t, withheldCode);
    case "decryption_recovered":
      return t("timeline.keyRequestRecovered");
    case "send_failed":
      return t("timeline.keyRequestWithheld");
    default:
      return "";
  }
}

function withheldCodeText(
  t: (key: import("../../i18n/messages").MessageId) => string,
  code: string | null
): string {
  switch (code) {
    case "unavailable":
      return t("timeline.keyRequestUnavailable");
    case "unauthorised":
      return t("timeline.keyRequestUnauthorised");
    case "unverified":
      return t("timeline.keyRequestUnverified");
    case "blacklisted":
      return t("timeline.keyRequestBlacklisted");
    default:
      return t("timeline.keyRequestWithheld");
  }
}

/**
 * #1892: rows re-render only when their own inputs change. A shell-level
 * update (live signals, scroll observation, another row's diff) re-renders
 * TimelineView, and without this every mounted row re-rendered with it. The
 * call site keeps every prop referentially stable for unchanged rows.
 */
export const TimelineItemRow = memo(TimelineItemRowView);
