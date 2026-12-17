import {
  type ChangeEvent,
  type DragEvent,
  type FormEvent,
  type KeyboardEvent,
  type MouseEvent,
  type RefObject,
  memo,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useId,
  useMemo,
  useRef,
  useState
} from "react";
import {
  AtSign,
  BarChart3,
  Bold,
  Bot,
  Clock3,
  Code2,
  Eye,
  Italic,
  Link2,
  List,
  Paperclip,
  Plus,
  Send,
  Sigma,
  Smile,
  Sticker,
  TextQuote,
  X
} from "lucide-react";
import { useActiveLocaleKey } from "../i18n/activeLocaleContext";
import { t, type MessageId } from "../i18n/messages";
import type {
  AssistantDraftMarker,
  ComposerDocument,
  ComposerSurface,
  GifSearchResult,
  ResolveComposerKeyAction,
  ResolvedCustomEmoji,
  TimelineMediaDownloadState
} from "../domain/types";
import { useAppStore } from "../domain/appStore";
import {
  renderableThumbnailSourceUrl,
  renderableThumbnailStillSourceUrl
} from "../backend/linkMediaRuntime";
import type { ComposerReplyQuote } from "../domain/composerReplyQuote";
import {
  ReplyQuoteThumbnail,
  replyQuoteBody
} from "./timeline/ReplyQuoteThumbnail";
import type { DiagnosticLogEntry } from "../domain/diagnostics";
import {
  IS_MAC_PLATFORM,
  applyMacEmacsAction,
  composerKeyEventFromDom,
  isComposerCommandModifier,
  macEmacsActionFromEvent,
  shouldLetNativeImeHandleComposerKeyEvent,
  shouldResolveComposerKeyEvent
} from "../domain/composerKeyEvents";
import { LazyEmojiPicker } from "./LazyEmojiPicker";
import { PollCreatorDialog, type StartPollPayload } from "./PollCreatorDialog";
import {
  CustomEmojiImage,
  collectCustomPackSections,
  useImagePacksRuntime,
  type StickerSelection
} from "./CustomEmojiImage";
import { StickerPicker } from "./StickerPicker";
import { AnimatedGifImage } from "./AnimatedGifImage";
import { GifPicker } from "./GifPicker";
import { useGifPickerRuntime } from "./GifPickerRuntimeContext";
import {
  ImeInlineMentionEditor,
  type ImeInlineMentionEditorHandle,
  ImeSafeForm,
} from "./ImeTextControl";
import {
  ICON_SIZE,
  ignoreComposerKeyAction,
  activeMentionQuery,
  mentionTargetKey,
  peopleFacingLabel,
  avatarInitial,
  defaultScheduleDateTimeValue,
  scheduledSendTimestampFromInput,
  shiftScheduledSendValue,
  type MentionCandidate,
  type ComposerModeProp
} from "../app/uiShared";
import { readClipboardImageFile } from "../backend/clipboardImageRuntime";
import {
  claimNativeDroppedFiles,
  subscribeNativeFileDrops,
  type NativeFileDropEvent
} from "../backend/nativeFileDropRuntime";
import { EntityAvatar } from "./Shell";
import { onMenuKeyDown } from "./ContextMenuSurface";
import { useOutsidePressDismissal } from "./popupDismissal";
import { Tooltip } from "./Tooltip";
import { useStableEvent } from "./useStableEvent";
import {
  ComposerPreviewPane,
  ComposerPreviewRendererContext,
  isComposerPreviewToggleKey
} from "./ComposerPreviewPane";
import {
  type OpenMatrixTargetHandler,
  renderMessageBody,
  useSpoilerReveal,
  writeClipboardText
} from "./timeline/TimelineMessageBody";
import {
  attachmentPasteNeedsNativeImageRead,
  attachmentTransferHasFiles,
  filesFromAttachmentTransfer,
  ingestAttachmentFiles
} from "../domain/attachmentIngestion";
import {
  copyDocumentRange,
  documentLength,
  documentsEqual,
  insertMention,
  pasteDocumentText,
  plainBodyFromDocument,
  replaceDocumentRange,
  type DocumentSelection
} from "../domain/composerDocument";

export interface ComposerSendingAccount {
  name: string;
  userId: string;
  colorClassName: string;
}

/** #1949: the inline formats that have both a toolbar button and a shortcut. */
const INLINE_FORMAT = {
  bold: { prefix: "**", placeholder: "bold" },
  italic: { prefix: "_", placeholder: "italic" }
} as const;

type InlineFormat = keyof typeof INLINE_FORMAT;

function inlineFormatFromKey(key: string): InlineFormat | null {
  switch (key.toLowerCase()) {
    case "b":
      return "bold";
    case "i":
      return "italic";
    default:
      return null;
  }
}

/** #2543: choose a backtick fence longer than any backtick run in `body`. */
function codeFenceFor(body: string): string {
  let maxBackticks = 0;
  for (const match of body.matchAll(/`+/g)) {
    if (match[0].length > maxBackticks) {
      maxBackticks = match[0].length;
    }
  }
  return "`".repeat(Math.max(3, maxBackticks + 1));
}

function ComposerReplyBody({
  quote,
  text,
  codeBlockWrap,
  onOpenMatrixTarget
}: {
  quote: ComposerReplyQuote;
  text: string;
  codeBlockWrap: boolean;
  onOpenMatrixTarget?: OpenMatrixTargetHandler;
}) {
  const spoilerState = useSpoilerReveal();
  return (
    <div className="composer-reply-quote-body" dir="auto">
      {renderMessageBody(quote, text, {
        codeBlockWrap,
        onCopyText: (value) => void writeClipboardText(value).catch(() => undefined),
        spoilerState,
        onOpenMatrixTarget
      })}
    </div>
  );
}

export const Composer = memo(function Composer({
  surface = "main",
  editorOnly = false,
  canEdit = true,
  composerMode,
  sendingAccount = null,
  hasStagedUploads = false,
  stagedUploadsReady = false,
  isSending,
  mathModeEnabled = true,
  codeBlockWrap = true,
  recentEmojis = [],
  mentionCandidates = [],
  mentionCandidatesLoading = false,
  resolveComposerKeyAction = ignoreComposerKeyAction,
  draftKey = "default",
  ariaLabel = t("composer.messageComposer"),
  document,
  placeholder,
  roomId,
  roomName,
  onCancel,
  onCancelReply,
  replyQuote = null,
  replyQuoteThumbnail,
  onAttachFiles,
  onDocumentChange,
  onMathModeChange = () => undefined,
  onRecentEmojisChange = () => undefined,
  onMentionQueryChange = () => undefined,
  onOpenMatrixTarget,
  onScheduleSend,
  onStartPoll,
  onSend,
  onSendStagedUploads,
  onTabToSend,
  preferSendOnForwardTab = false,
  editorHandleRef,
  onDiagnosticLogEntry,
  notice = null,
  scheduledSendCount = 0,
  scheduledSendPersistenceFailed = false,
  assistantDraft = null,
  onDismissAssistantDraft
}: {
  surface?: ComposerSurface;
  editorOnly?: boolean;
  canEdit?: boolean;
  composerMode: ComposerModeProp;
  sendingAccount?: ComposerSendingAccount | null;
  hasStagedUploads?: boolean;
  stagedUploadsReady?: boolean;
  isSending: boolean;
  mathModeEnabled?: boolean;
  /** #2475: mirrors the timeline's `display.code_block_wrap` setting in Preview. */
  codeBlockWrap?: boolean;
  recentEmojis?: string[];
  mentionCandidates?: MentionCandidate[];
  mentionCandidatesLoading?: boolean;
  resolveComposerKeyAction?: ResolveComposerKeyAction;
  draftKey?: string;
  ariaLabel?: string;
  document: ComposerDocument;
  placeholder?: string;
  /** Room whose image packs and own display name apply to Composer Preview (#2474). */
  roomId?: string | null;
  roomName: string;
  onCancel?: () => void;
  onCancelReply: () => void;
  replyQuote?: ComposerReplyQuote | null;
  replyQuoteThumbnail?: TimelineMediaDownloadState;
  onAttachFiles?: (files: File[]) => void | Promise<void>;
  onDocumentChange: (document: ComposerDocument) => void;
  onMathModeChange?: (enabled: boolean) => void | Promise<void>;
  onRecentEmojisChange?: (emojis: string[]) => void | Promise<void>;
  onMentionQueryChange?: (query: string | null) => void;
  /** #2476: routes `matrix.to` permalinks in Composer Preview through the timeline's in-app handler. */
  onOpenMatrixTarget?: OpenMatrixTargetHandler;
  onScheduleSend?: (sendAtMs: number, document: ComposerDocument) => void | Promise<void>;
  onStartPoll?: (payload: StartPollPayload) => Promise<void>;
  onSend: (document: ComposerDocument) => void | Promise<void>;
  /** Focuses an owning Send button for an unmodified forward Tab. */
  onTabToSend?: () => void;
  /** Makes Send the first main-surface focus target after the editor. */
  preferSendOnForwardTab?: boolean;
  /**
   * Optional external handle on the editor, for a hosting surface that owns
   * when the editor takes focus (the upload staging dialog focuses its first
   * caption when the dialog opens).
   */
  editorHandleRef?: RefObject<ImeInlineMentionEditorHandle | null>;
  /** #send-key-unification: routed when the send shortcut is pressed while
   *  staged uploads are ready, instead of sending the composer body. */
  onSendStagedUploads?: () => void;
  onDiagnosticLogEntry?: (entry: DiagnosticLogEntry) => void;
  /** #1644: the Rust-owned marker of a draft an MCP assistant staged. */
  assistantDraft?: AssistantDraftMarker | null;
  /** #1644: removes the marker; the draft text stays. */
  onDismissAssistantDraft?: () => void;
  /** Localized transient notice rendered above the composer (issue #450). */
  notice?: string | null;
  /**
   * This room's pending scheduled-send count, projected from Rust
   * (`state.ui.timeline.scheduled_sends`). The send-later clock badges it so the
   * reservation queue is visible from the composer that creates it.
   */
  scheduledSendCount?: number;
  /**
   * Core reported that local scheduled-send changes could not be saved
   * (#1159). Rendered as its own notice, so transient slash-command feedback
   * can never hide a failure that is still true.
   */
  scheduledSendPersistenceFailed?: boolean;
}) {
  // #1557: re-render this memoised composer when the catalog locale changes.
  useActiveLocaleKey();
  const fileInputRef = useRef<HTMLInputElement>(null);
  const plusMenuRef = useRef<HTMLSpanElement>(null);
  const plusMenuTriggerRef = useRef<HTMLButtonElement>(null);
  const plusMenuListRef = useRef<HTMLDivElement>(null);
  const emojiButtonRef = useRef<HTMLButtonElement>(null);
  const sendButtonRef = useRef<HTMLButtonElement>(null);
  const macKillRingRef = useRef<string>("");
  const onMentionQueryChangeRef = useRef(onMentionQueryChange);
  onMentionQueryChangeRef.current = onMentionQueryChange;
  const [plusMenuOpen, setPlusMenuOpen] = useState(false);
  const [pollCreatorOpen, setPollCreatorOpen] = useState(false);
  const closePollCreator = useCallback(() => {
    setPollCreatorOpen(false);
  }, []);
  const [scheduleOpen, setScheduleOpen] = useState(false);
  const [emojiPickerOpen, setEmojiPickerOpen] = useState(false);
  const [stickerPickerOpen, setStickerPickerOpen] = useState(false);
  const [gifPickerOpen, setGifPickerOpen] = useState(false);
  const [pendingGif, setPendingGif] = useState<GifSearchResult | null>(null);
  const stickerButtonRef = useRef<HTMLButtonElement>(null);
  const gifButtonRef = useRef<HTMLButtonElement>(null);
  const imagePacks = useAppStore((state) => state.snapshot?.state.domain.image_packs);
  const gifPickerEnabled = useAppStore(
    (state) => state.snapshot?.state.domain.settings.values.gif_picker.enabled ?? false
  );
  const gifMediaCache = useAppStore(
    (state) => state.snapshot?.state.domain.gif_picker?.media_cache
  );
  const gifPickerRuntime = useGifPickerRuntime();
  const activeRoomId = useAppStore(
    (state) => state.snapshot?.state.ui.navigation.active_room_id ?? null
  );
  const activeThreadRootId = useAppStore((state) =>
    state.snapshot?.state.ui.thread.kind === "open"
      ? state.snapshot.state.ui.thread.root_event_id
      : null
  );
  const imagePacksRuntime = useImagePacksRuntime();
  const customEmojiPacks = useMemo(
    () => collectCustomPackSections(imagePacks, "emoticon", activeRoomId),
    [activeRoomId, imagePacks]
  );
  const stickerPacks = useMemo(
    () => collectCustomPackSections(imagePacks, "sticker", activeRoomId),
    [activeRoomId, imagePacks]
  );
  const toggleStickerPicker = useCallback(() => {
    setEmojiPickerOpen(false);
    setGifPickerOpen(false);
    setStickerPickerOpen((open) => !open);
  }, []);
  const closeStickerPicker = useCallback(() => {
    setStickerPickerOpen(false);
  }, []);
  const toggleGifPicker = useCallback(() => {
    setEmojiPickerOpen(false);
    setStickerPickerOpen(false);
    setGifPickerOpen((open) => !open);
  }, []);
  const closeGifPicker = useCallback(() => {
    setGifPickerOpen(false);
  }, []);
  const [resolvedCustomEmojis, setResolvedCustomEmojis] = useState<ResolvedCustomEmoji[]>([]);
  const uniqueResolvedCustomEmojis = useMemo(() => {
    if (resolvedCustomEmojis.length <= 1) {
      return resolvedCustomEmojis;
    }
    const seen = new Set<string>();
    const deduped: ResolvedCustomEmoji[] = [];
    for (const entry of resolvedCustomEmojis) {
      const key = `${entry.shortcode}:${entry.url}`;
      if (!seen.has(key)) {
        seen.add(key);
        deduped.push(entry);
      }
    }
    return deduped;
  }, [resolvedCustomEmojis]);
  const shortcodeResolveSeqRef = useRef(0);
  useOutsidePressDismissal({
    open: plusMenuOpen,
    kind: "composer-plus-menu",
    contentRef: plusMenuRef,
    onDismiss: () => setPlusMenuOpen(false)
  });
  useEffect(() => {
    if (!plusMenuOpen) return;
    plusMenuListRef.current
      ?.querySelector<HTMLElement>('[role^="menuitem"]')
      ?.focus();
    function onKeyDown(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape" && !event.isComposing) {
        event.preventDefault();
        event.stopPropagation();
        setPlusMenuOpen(false);
        plusMenuTriggerRef.current?.focus();
      }
    }
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [plusMenuOpen]);
  // #498: capture the editor selection when the emoji picker opens so the
  // picker's own focus (search input, grid) never loses the caret/selection
  // the emoji must be inserted at.
  const emojiInsertionSelectionRef = useRef<DocumentSelection | null>(null);
  const toggleEmojiPicker = useCallback(() => {
    // Capture before the picker takes focus (search input, grid) so the caret
    // is never lost; the picker opening state change itself stays pure.
    if (!emojiPickerOpen) {
      emojiInsertionSelectionRef.current = selectionRange();
    }
    setStickerPickerOpen(false);
    setGifPickerOpen(false);
    setEmojiPickerOpen((open) => !open);
  }, [emojiPickerOpen]);
  const closeEmojiPicker = useCallback(() => {
    setEmojiPickerOpen(false);
  }, []);
  // #1941: the read-only lock takes the write path away, so an already-open
  // picker, menu, or poll creator dialog must not stay open when read-only.
  useEffect(() => {
    if (!canEdit) {
      closeEmojiPicker();
      closeStickerPicker();
      closeGifPicker();
      setPlusMenuOpen(false);
      setPollCreatorOpen(false);
    }
  }, [canEdit, closeEmojiPicker, closeGifPicker, closeStickerPicker]);
  useEffect(() => {
    if (!gifPickerEnabled) {
      closeGifPicker();
      setPendingGif(null);
    }
  }, [gifPickerEnabled, closeGifPicker]);
  useEffect(() => {
    setPendingGif(null);
  }, [draftKey]);
  const [scheduleValue, setScheduleValue] = useState(() => defaultScheduleDateTimeValue());
  const [localDocument, setLocalDocument] = useState(document);
  const previousDocumentRef = useRef(document);
  const [localDraftKey, setLocalDraftKey] = useState(draftKey);
  const [documentSelection, setDocumentSelection] = useState<DocumentSelection>(() => {
    const end = documentLength(document);
    return { start: end, end };
  });
  const [activeMentionIndex, setActiveMentionIndex] = useState(0);
  const [dismissedMentionKey, setDismissedMentionKey] = useState<string | null>(null);
  const [fileDragActive, setFileDragActive] = useState(false);
  // #2341: the host supplies Core's renderer; without one there is no Preview.
  const renderPreview = useContext(ComposerPreviewRendererContext) ?? undefined;
  // #2341: presentation only. The editor stays mounted (hidden) while the
  // preview shows, so the DOM-owned draft, its selection and IME state survive.
  const [previewOpen, setPreviewOpen] = useState(false);
  const previewAvailable = renderPreview !== undefined && !editorOnly;
  const previewing = previewOpen && previewAvailable;
  const canInsert = canEdit && !previewing;
  // #2341: the preview hides the editor, so the picker has nowhere to insert.
  useEffect(() => {
    if (previewing) {
      closeEmojiPicker();
      closeGifPicker();
    }
  }, [previewing, closeEmojiPicker, closeGifPicker]);
  // A surface that hosts the editor (the upload staging dialog) owns the
  // decision of when its editor takes focus, so it can hand in its own handle
  // instead of the composer keeping the only reference.
  const localEditorRef = useRef<ImeInlineMentionEditorHandle>(null);
  const editorRef = editorHandleRef ?? localEditorRef;
  const documentEpochRef = useRef(0);
  const keyResolutionPendingRef = useRef(false);
  const mountedRef = useRef(true);
  const sectionRef = useRef<HTMLElement>(null);
  const draftKeyRef = useRef(draftKey);
  const draftEpochRef = useRef(0);
  const pendingAnimationFramesRef = useRef<Set<number>>(new Set());
  const scheduleAnimationFrame = useCallback((callback: FrameRequestCallback) => {
    const frame = requestAnimationFrame((time) => {
      pendingAnimationFramesRef.current.delete(frame);
      callback(time);
    });
    pendingAnimationFramesRef.current.add(frame);
    return frame;
  }, []);
  const cancelScheduledAnimationFrame = useCallback((frame: number) => {
    if (pendingAnimationFramesRef.current.delete(frame)) {
      cancelAnimationFrame(frame);
    }
  }, []);
  const scheduleEditorFocus = useCallback(
    (selection?: DocumentSelection) => {
      const scheduledDraftEpoch = draftEpochRef.current;
      scheduleAnimationFrame(() => {
        if (draftEpochRef.current !== scheduledDraftEpoch) return;
        const handle = editorRef.current;
        if (!handle) return;
        handle.focus();
        if (selection) handle.setSelection(selection);
      });
    },
    [editorRef, scheduleAnimationFrame]
  );
  // A draft change owns the next frame, not whichever room the focus frame
  // was scheduled from. Drop every pending editor-focus frame before paint.
  useLayoutEffect(() => {
    for (const frame of pendingAnimationFramesRef.current) {
      cancelAnimationFrame(frame);
    }
    pendingAnimationFramesRef.current.clear();
  }, [draftKey]);
  // Read by the reply-focus frame, which runs after the commit it was scheduled in.
  const localDocumentRef = useRef(localDocument);
  localDocumentRef.current = localDocument;
  const autocompleteListboxId = useId();
  if (localDraftKey !== draftKey) {
    const end = documentLength(document);
    draftKeyRef.current = draftKey;
    draftEpochRef.current += 1;
    setLocalDraftKey(draftKey);
    setLocalDocument(document);
    setDocumentSelection({ start: end, end });
    documentEpochRef.current += 1;
    // A different draft must never reuse a selection captured for the old one.
    emojiInsertionSelectionRef.current = null;
    // #2341: another room's draft opens for writing, not in a preview.
    setPreviewOpen(false);
  }
  const localValue = plainBodyFromDocument(localDocument);
  useEffect(() => {
    const resolver = imagePacksRuntime.resolveComposerShortcodes;
    if (!resolver || !localValue.includes(":")) {
      setResolvedCustomEmojis((current) => (current.length === 0 ? current : []));
      return;
    }
    const seq = ++shortcodeResolveSeqRef.current;
    let cancelled = false;
    void resolver(localValue, activeRoomId)
      .then((resolved) => {
        if (!cancelled && shortcodeResolveSeqRef.current === seq) {
          setResolvedCustomEmojis(resolved);
        }
      })
      .catch(() => {
        if (!cancelled && shortcodeResolveSeqRef.current === seq) {
          setResolvedCustomEmojis([]);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [activeRoomId, imagePacks, imagePacksRuntime.resolveComposerShortcodes, localValue]);
  const mentionQueryText = localDocument.inlines
    .map((inline) => (inline.kind === "text" ? inline.text : "\uFFFC"))
    .join("");
  const activeMention =
    documentSelection.start === documentSelection.end
      ? activeMentionQuery(mentionQueryText.slice(0, documentSelection.end))
      : null;
  const activeMentionKey =
    activeMention === null ? null : `${activeMention.start}:${activeMention.query.toLowerCase()}`;
  const activeMentionSuggestions =
    activeMention === null || activeMentionKey === dismissedMentionKey
      ? []
      : mentionCandidates;
  const autocompleteOpen =
    // #1941: a draft saved with an unfinished `@query` must not offer mention
    // rows the locked composer cannot insert. #2341: nor while previewing.
    canInsert &&
    activeMention !== null &&
    activeMentionKey !== dismissedMentionKey &&
    (activeMentionSuggestions.length > 0 || mentionCandidatesLoading);
  const activeMentionOption = autocompleteOpen
    ? activeMentionSuggestions[Math.min(activeMentionIndex, activeMentionSuggestions.length - 1)]
    : undefined;
  const activeMentionOptionId =
    autocompleteOpen && activeMentionOption
      ? `${autocompleteListboxId}-option-${Math.min(activeMentionIndex, activeMentionSuggestions.length - 1)}`
      : undefined;
  const sendEnabled =
    canEdit && !isSending && (localValue.trim().length > 0 || pendingGif !== null);
  // #1904: editor-only surfaces cannot carry attachments, so none of them may
  // draw the drop target or swallow a drop/paste it cannot act on. A composer
  // without an attach handler is attachment-free in the same way.
  const canAttach = canEdit && !editorOnly && onAttachFiles !== undefined;
  const preferSendFirst = preferSendOnForwardTab && surface === "main" && !editorOnly;
  const effectiveOnTabToSend =
    onTabToSend ??
    (preferSendFirst && sendEnabled ? () => sendButtonRef.current?.focus() : undefined);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(
    () => () => {
      for (const frame of pendingAnimationFramesRef.current) {
        cancelAnimationFrame(frame);
      }
      pendingAnimationFramesRef.current.clear();
    },
    []
  );

  useEffect(() => {
    const previousDocument = previousDocumentRef.current;
    previousDocumentRef.current = document;
    if (documentsEqual(previousDocument, document)) return;
    setLocalDocument(document);
    const end = documentLength(document);
    setDocumentSelection({ start: end, end });
    documentEpochRef.current += 1;
  }, [document]);

  // #2007: a Reply names a target the user just picked, so that surface's editor
  // takes focus with the caret after the draft. See
  // `docs/worklogs/2026-11-20-issue2007-reply-focus.md` for the four cases that
  // must not move focus.
  const replyTargetId = composerMode.kind === "reply" ? composerMode.in_reply_to_event_id : null;
  const assistantDraftRevision = assistantDraft?.revision ?? null;
  const replyFocusRef = useRef({ draftKey, replyTargetId, assistantDraftRevision });
  useEffect(() => {
    const previous = replyFocusRef.current;
    replyFocusRef.current = { draftKey, replyTargetId, assistantDraftRevision };
    if (previous.draftKey !== draftKey) return;
    // An unchanged target is a repeated snapshot, not another Reply.
    if (replyTargetId === null || replyTargetId === previous.replyTargetId) return;
    // A staged draft writes its marker and its reply target in one commit.
    if (assistantDraftRevision !== previous.assistantDraftRevision) return;
    if (editorRef.current?.isComposing()) return;
    // `document` here is the draft prop, so the DOM document is explicit.
    if (sectionRef.current?.contains(window.document.activeElement)) return;
    const scheduledDraftEpoch = draftEpochRef.current;
    const frame = scheduleAnimationFrame(() => {
      if (draftEpochRef.current !== scheduledDraftEpoch) return;
      const handle = editorRef.current;
      if (!handle) return;
      const end = documentLength(localDocumentRef.current);
      handle.focus();
      handle.setSelection({ start: end, end });
      // The editor writes the DOM selection only; the composer's own copy drives
      // the mention popup, so it has to move with it.
      setDocumentSelection({ start: end, end });
    });
    return () => cancelScheduledAnimationFrame(frame);
  }, [
    replyTargetId,
    draftKey,
    assistantDraftRevision,
    editorRef,
    scheduleAnimationFrame,
    cancelScheduledAnimationFrame
  ]);

  useEffect(() => {
    setActiveMentionIndex(0);
  }, [activeMentionKey]);

  useEffect(() => {
    onMentionQueryChangeRef.current(activeMention?.query ?? null);
  }, [activeMentionKey]);

  useEffect(() => {
    setActiveMentionIndex((current) =>
      activeMentionSuggestions.length === 0
        ? 0
        : Math.min(current, activeMentionSuggestions.length - 1)
    );
  }, [activeMentionSuggestions.length]);

  function updateLocalDocument(nextDocument: ComposerDocument, selection?: DocumentSelection) {
    documentEpochRef.current += 1;
    setLocalDocument(nextDocument);
    if (selection) setDocumentSelection(selection);
    onDocumentChange(nextDocument);
  }

  function commitEditorMutation(mutation: { document: ComposerDocument; selection: DocumentSelection }) {
    // #1941: every editor write converges here, so the read-only lock closes the
    // toolbar templates, the mention trigger and the emoji insert at once rather
    // than leaving each new control to remember the check.
    if (!canEdit) {
      return;
    }
    if (editorRef.current) {
      editorRef.current.commit(mutation);
      return;
    }
    updateLocalDocument(mutation.document, mutation.selection);
  }

  function replaceTextRange(
    start: number,
    end: number,
    replacement: string,
    cursorOffset = replacement.length
  ) {
    // The commit below is refused while locked; do not then hand focus to an
    // editor that will not take the text either.
    if (!canEdit) {
      return;
    }
    const nextDocument = replaceDocumentRange(
      localDocument,
      start,
      end,
      replacement ? [{ kind: "text", text: replacement }] : []
    );
    const cursor = start + cursorOffset;
    commitEditorMutation({ document: nextDocument, selection: { start: cursor, end: cursor } });
    scheduleEditorFocus();
  }

  function closeAutocompleteForCurrentQuery() {
    if (activeMentionKey) {
      setDismissedMentionKey(activeMentionKey);
    }
  }

  function acceptActiveMention() {
    const candidate =
      activeMentionSuggestions[Math.min(activeMentionIndex, activeMentionSuggestions.length - 1)];
    if (candidate) {
      acceptMention(candidate);
    }
  }

  function selectionRange(): DocumentSelection {
    return editorRef.current?.selection() ?? documentSelection;
  }

  function keepComposerFocus(event: MouseEvent<HTMLButtonElement>) {
    event.preventDefault();
  }

  /** #2341: back to the same draft, with the caret where it was. */
  function closePreview() {
    setPreviewOpen(false);
    scheduleEditorFocus(documentSelection);
  }

  function appendSubmitDiagnostic(stage: string, details: string) {
    onDiagnosticLogEntry?.({
      timestampMs: Date.now(),
      source: "composer.submit",
      message: `stage=${stage} surface=${surface} ${details}`
    });
  }

  function submitDocument(
    trigger: "button" | "keyboard",
    intentDocument: ComposerDocument,
    intentValue: string
  ) {
    const bodyState = composerBodyLengthBucket(intentValue);
    const composing = editorRef.current?.isComposing() ?? false;
    appendSubmitDiagnostic(
      "attempt",
      `trigger=${trigger} can_edit=${canEdit} is_sending=${isSending} ime_composing=${composing} body_length=${bodyState} has_staged_uploads=${hasStagedUploads} staged_uploads_ready=${stagedUploadsReady}`
    );
    if (!canEdit) {
      appendSubmitDiagnostic("blocked", `trigger=${trigger} reason=not_editable`);
      return;
    }
    if (isSending) {
      appendSubmitDiagnostic("blocked", `trigger=${trigger} reason=already_sending`);
      return;
    }
    if (!intentValue.trim() && pendingGif === null) {
      appendSubmitDiagnostic("blocked", `trigger=${trigger} reason=empty_body`);
      return;
    }
    let documentToSend = intentDocument;
    if (pendingGif !== null) {
      if (intentValue.trim().length === 0) {
        documentToSend = {
          version: 2,
          inlines: [{ kind: "text", text: pendingGif.media_url }]
        };
      } else {
        const endOffset = documentLength(intentDocument);
        documentToSend = pasteDocumentText(
          intentDocument,
          endOffset,
          endOffset,
          `\n${pendingGif.media_url}`
        ).document;
      }
      setPendingGif(null);
    }
    appendSubmitDiagnostic("handoff", `trigger=${trigger} target=text`);
    // #2341: as on GitHub, sending returns the composer to writing.
    setPreviewOpen(false);
    void Promise.resolve(onSend(documentToSend)).then(
      () => appendSubmitDiagnostic("callback_settled", `trigger=${trigger} outcome=resolved`),
      () => appendSubmitDiagnostic("callback_settled", `trigger=${trigger} outcome=rejected`)
    );
  }

  /** #1949: the toolbar buttons and their keyboard shortcuts share this. */
  function applyInlineFormat(kind: InlineFormat) {
    const { prefix, placeholder } = INLINE_FORMAT[kind];
    applyInlineMarkdown(prefix, prefix, placeholder);
  }

  function applyInlineMarkdown(prefix: string, suffix = prefix, placeholder = "") {
    const { start, end } = selectionRange();
    const selected = copyDocumentRange(localDocument, start, end) || placeholder;
    replaceTextRange(
      start,
      end,
      `${prefix}${selected}${suffix}`,
      prefix.length + selected.length + suffix.length
    );
  }

  /**
   * #2543: single-line selections (and bare carets) use inline backticks;
   * multiline selections get a fenced code block on its own lines, separated
   * from any surrounding prose on the opening or closing line.
   */
  function applyCodeMarkdown() {
    const { start: rawStart, end: rawEnd } = selectionRange();
    const start = Math.min(rawStart, rawEnd);
    const end = Math.max(rawStart, rawEnd);
    const selected = copyDocumentRange(localDocument, start, end);
    if (!selected.includes("\n")) {
      applyInlineMarkdown("`", "`", "code");
      return;
    }
    const leadingSelectedNewline = selected.startsWith("\n") && selected.length > 1;
    let body = leadingSelectedNewline ? selected.slice(1) : selected;
    const trailingSelectedNewline = body.endsWith("\n") && body.length > 1;
    if (trailingSelectedNewline) {
      body = body.slice(0, -1);
    }
    const fence = codeFenceFor(body);
    const beforeChar = start > 0 ? copyDocumentRange(localDocument, start - 1, start) : "";
    const afterChar =
      end < documentLength(localDocument) ? copyDocumentRange(localDocument, end, end + 1) : "";
    const leadingNewline =
      leadingSelectedNewline || (beforeChar.length > 0 && !beforeChar.endsWith("\n")) ? "\n" : "";
    const closingNewline =
      trailingSelectedNewline || (afterChar.length > 0 && !afterChar.startsWith("\n")) ? "\n" : "";
    const replacement = `${leadingNewline}${fence}\n${body}\n${fence}${closingNewline}`;
    replaceTextRange(start, end, replacement, replacement.length);
  }

  function applyLinkMarkdown() {
    const { start, end } = selectionRange();
    const selected = copyDocumentRange(localDocument, start, end) || "link";
    const replacement = `[${selected}](https://)`;
    replaceTextRange(start, end, replacement, replacement.length - 1);
  }

  /**
   * #2005: the block marks. Each selected line gets `prefix` once, and a bare
   * caret gets it alone. `isMarked` mirrors what the Rust formatter accepts for
   * that mark, so a line it already reads as marked never gains a second marker.
   * Additive like the toolbar rather than a toggle: pressing again at a caret
   * inside a marked line adds one.
   */
  function applyBlockPrefix(prefix: string, isMarked: (line: string) => boolean) {
    const { start, end } = selectionRange();
    const selected = copyDocumentRange(localDocument, start, end);
    if (!selected) {
      replaceTextRange(start, end, prefix, prefix.length);
      return;
    }
    const replacement = selected
      .split("\n")
      .map((line) => (isMarked(line) ? line : `${prefix}${line}`))
      .join("\n");
    replaceTextRange(start, end, replacement);
  }

  /**
   * The Rust recognisers strip ASCII spaces only (`trim_start_matches(' ')`), so
   * these do too: a line indented with a tab or an ideographic space is not
   * marked to the formatter, and must still gain the marker here.
   */
  function afterLeadingSpaces(line: string): string {
    return line.replace(/^ +/, "");
  }

  /** `- ` and `* ` are both list markers to `unordered_list_item_body`. */
  function isListLine(line: string): boolean {
    const trimmed = afterLeadingSpaces(line);
    return trimmed.startsWith("- ") || trimmed.startsWith("* ");
  }

  /** A bare `>` marks a quote to `blockquote_line_body`, with or without the space. */
  function isQuoteLine(line: string): boolean {
    return afterLeadingSpaces(line).startsWith(">");
  }

  function insertMentionTrigger() {
    const { start, end } = selectionRange();
    replaceTextRange(start, end, "@");
  }

  function insertEmoji(emoji: string) {
    const captured = emojiInsertionSelectionRef.current;
    const { start, end } = captured ?? selectionRange();
    emojiInsertionSelectionRef.current = null;
    replaceTextRange(start, end, emoji);
  }

  function acceptMention(candidate: MentionCandidate) {
    if (!activeMention) {
      return;
    }
    // #1122: Rust renders an inline as `@` + its display label, so the label has
    // to be the bare token. The room-notification candidate's own label already
    // carries the `@` its autocomplete row shows (`@room`), while its target's
    // label is the `room` half of the token.
    const isRoomMention = candidate.target.kind === "roomMention";
    const isUserTarget = candidate.target.kind === "user";
    const displayLabel = isRoomMention
      ? candidate.target.display_label
      : peopleFacingLabel(candidate.label);
    const target = isUserTarget
      ? { ...candidate.target, display_label: displayLabel }
      : candidate.target;
    const withMention = insertMention(
      localDocument,
      activeMention.start,
      activeMention.end,
      target,
      displayLabel
    );
    const nextDocument = pasteDocumentText(
      withMention,
      activeMention.start + 1,
      activeMention.start + 1,
      " "
    ).document;
    const cursor = activeMention.start + 2;
    commitEditorMutation({ document: nextDocument, selection: { start: cursor, end: cursor } });
    scheduleEditorFocus();
  }

  async function onAttachFileChange(event: ChangeEvent<HTMLInputElement>) {
    const files = Array.from(event.currentTarget.files ?? []);
    event.currentTarget.value = "";
    // #1748: the picker trigger is disabled in a read-only composer, but the
    // handler closes the write path itself rather than relying on that.
    if (!canAttach) {
      return;
    }
    try {
      await ingestAttachmentFiles(files, onAttachFiles);
    } catch {
      // Upload failure is reported through the Rust-owned operation/event path.
    }
  }

  async function attachDroppedOrPastedFiles(files: File[]) {
    if (!canAttach) {
      return;
    }
    try {
      await ingestAttachmentFiles(files, onAttachFiles);
    } catch {
      // Upload failure is reported through the Rust-owned operation/event path.
    }
  }

  async function attachNativeClipboardImage() {
    const pasteDraftKey = draftKeyRef.current;
    const image = await readClipboardImageFile();
    // The native read is asynchronous; never stage into a conversation the
    // paste was not aimed at.
    if (image && mountedRef.current && draftKeyRef.current === pasteDraftKey) {
      await attachDroppedOrPastedFiles([image]);
    }
  }

  function onAttachmentDragEnter(event: DragEvent<HTMLElement>) {
    if (!canAttach || !attachmentTransferHasFiles(event.dataTransfer)) {
      return;
    }
    event.preventDefault();
    setFileDragActive(true);
  }

  function onAttachmentDragOver(event: DragEvent<HTMLElement>) {
    if (!canAttach || !attachmentTransferHasFiles(event.dataTransfer)) {
      return;
    }
    event.preventDefault();
    event.dataTransfer.dropEffect = "copy";
    setFileDragActive(true);
  }

  function onAttachmentDragLeave(event: DragEvent<HTMLElement>) {
    const nextTarget = event.relatedTarget;
    if (nextTarget instanceof Node && event.currentTarget.contains(nextTarget)) {
      return;
    }
    setFileDragActive(false);
  }

  function onAttachmentDrop(event: DragEvent<HTMLElement>) {
    event.preventDefault();
    setFileDragActive(false);
    if (!canAttach) {
      return;
    }
    void attachDroppedOrPastedFiles(filesFromAttachmentTransfer(event.dataTransfer));
  }

  // Native drops carry no DOM target, so each composer hit-tests its own surface.
  const onNativeFileDrop = useStableEvent((event: NativeFileDropEvent) => {
    const rect = event.kind === "leave" ? null : sectionRef.current?.getBoundingClientRect();
    const inside =
      event.kind !== "leave" &&
      canAttach &&
      !!rect &&
      event.x >= rect.left &&
      event.x <= rect.right &&
      event.y >= rect.top &&
      event.y <= rect.bottom;
    setFileDragActive(inside && event.kind === "over");
    if (!inside || event.kind !== "drop") {
      return;
    }
    const dropDraftKey = draftKeyRef.current;
    void claimNativeDroppedFiles().then((files) => {
      // Reading the files is asynchronous; never stage into a conversation
      // the drop was not aimed at.
      if (mountedRef.current && draftKeyRef.current === dropDraftKey) {
        void attachDroppedOrPastedFiles(files);
      }
    });
  });

  useEffect(() => subscribeNativeFileDrops(onNativeFileDrop), [onNativeFileDrop]);

  function openScheduleForm() {
    setScheduleValue(defaultScheduleDateTimeValue());
    setScheduleOpen(true);
  }

  async function submitSchedule(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const sendAtMs = scheduledSendTimestampFromInput(scheduleValue);
    // #1748: a scheduled send is a send. Rust refuses it while send admission is
    // closed, and the form does not offer it either.
    if (
      !canEdit ||
      sendAtMs === null ||
      !localValue.trim() ||
      hasStagedUploads ||
      isSending
    ) {
      return;
    }
    // #2341: a scheduled send leaves the preview the way a send does.
    setPreviewOpen(false);
    await onScheduleSend?.(sendAtMs, localDocument);
    setScheduleOpen(false);
  }

  function onComposerKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    // #2341: from the draft to its preview; the preview handles the way back.
    if (previewAvailable && isComposerPreviewToggleKey(event)) {
      event.preventDefault();
      setPreviewOpen(true);
      return;
    }
    if (IS_MAC_PLATFORM && !event.nativeEvent.isComposing) {
      const emacsAction = macEmacsActionFromEvent(event);
      if (emacsAction !== null) {
        event.preventDefault();
        const range = selectionRange();
        if (emacsAction === "killToEol") {
          const lineEnd = mentionQueryText.indexOf("\n", range.start);
          const end = lineEnd === -1 ? documentLength(localDocument) : lineEnd;
          macKillRingRef.current = copyDocumentRange(localDocument, range.start, end);
          const next = replaceDocumentRange(localDocument, range.start, end, []);
          commitEditorMutation({
            document: next,
            selection: { start: range.start, end: range.start }
          });
          return;
        }
        if (emacsAction === "yank") {
          const mutation = pasteDocumentText(
            localDocument,
            range.start,
            range.end,
            macKillRingRef.current
          );
          commitEditorMutation(mutation);
          return;
        }
        const effect = applyMacEmacsAction(
          emacsAction,
          mentionQueryText,
          range.start,
          range.end,
          macKillRingRef.current
        );
        if (effect && editorRef.current) {
          editorRef.current.setSelection({
            start: effect.newSelectionPos,
            end: effect.newSelectionPos
          });
          setDocumentSelection({ start: effect.newSelectionPos, end: effect.newSelectionPos });
        }
        return;
      }
    }
    // #1949: the toolbar's Bold and Italic, on the composer's command modifier;
    // a composition owns the keyboard and the lock owns the write path, so
    // neither reaches the document.
    if (canEdit && !event.nativeEvent.isComposing && isComposerCommandModifier(event)) {
      // #2005: Element binds Quote to Cmd/Ctrl+Shift+>.
      if (event.shiftKey && event.key === ">") {
        event.preventDefault();
        applyBlockPrefix("> ", isQuoteLine);
        return;
      }
      const format = event.shiftKey ? null : inlineFormatFromKey(event.key);
      if (format) {
        event.preventDefault();
        applyInlineFormat(format);
        return;
      }
    }
    if (autocompleteOpen) {
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        const direction = event.key === "ArrowDown" ? 1 : -1;
        setActiveMentionIndex((current) =>
          (current + direction + activeMentionSuggestions.length) % activeMentionSuggestions.length
        );
        return;
      }
      if (event.key === "Tab") {
        event.preventDefault();
        acceptActiveMention();
        return;
      }
    }
    if (
      event.key === "Tab" &&
      !event.shiftKey &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      !event.nativeEvent.isComposing &&
      effectiveOnTabToSend
    ) {
      event.preventDefault();
      effectiveOnTabToSend();
      return;
    }
    if (!shouldResolveComposerKeyEvent(event)) {
      return;
    }

    if (keyResolutionPendingRef.current) {
      appendSubmitDiagnostic("blocked", "trigger=keyboard reason=key_resolution_pending");
      return;
    }
    const intentDocument = localDocument;
    const intentValue = localValue;
    const intentSelection = selectionRange();
    const intentEpoch = documentEpochRef.current;
    const keyEvent = composerKeyEventFromDom(event, intentSelection);
    const resolverOptions = {
      autocomplete_open: autocompleteOpen,
      // #send-key-unification: the send shortcut fires for staged attachments
      // when they are ready, exactly like it fires for a normal message. A
      // non-empty composer body keeps normal-send precedence so a typed
      // message is never silently dropped by the attachment send; the
      // composer body itself stays text-only.
      send_enabled:
        canEdit &&
        !isSending &&
        (intentValue.trim().length > 0 ||
          (stagedUploadsReady && Boolean(onSendStagedUploads)))
    };
    if (shouldLetNativeImeHandleComposerKeyEvent(keyEvent)) {
      appendSubmitDiagnostic(
        "deferred",
        `trigger=keyboard reason=native_ime ime_composing=${event.nativeEvent.isComposing}`
      );
      void resolveComposerKeyAction(surface, keyEvent, resolverOptions).catch(() => undefined);
      return;
    }
    event.preventDefault();
    keyResolutionPendingRef.current = true;

    void resolveComposerKeyAction(surface, keyEvent, resolverOptions)
      .then((action) => {
        if (!mountedRef.current) return;
        if (action === "send") {
          // Staged attachments send only when the composer body was empty at
          // keypress and nothing was typed while the resolver was in flight:
          // a stale routing would send the attachments and then clear the
          // freshly typed draft. A typed message keeps normal-send precedence.
          if (stagedUploadsReady && onSendStagedUploads && !intentValue.trim()) {
            if (documentEpochRef.current !== intentEpoch) {
              appendSubmitDiagnostic(
                "blocked",
                "trigger=keyboard reason=stale_document target=staged_uploads"
              );
              return;
            }
            appendSubmitDiagnostic("handoff", "trigger=keyboard target=staged_uploads");
            onSendStagedUploads();
          } else {
            submitDocument("keyboard", intentDocument, intentValue);
          }
          return;
        }
        if (documentEpochRef.current !== intentEpoch) return;
        if (action === "insertNewline") {
          const mutation = pasteDocumentText(
            intentDocument,
            intentSelection.start,
            intentSelection.end,
            "\n"
          );
          commitEditorMutation(mutation);
          return;
        }
        if (action === "acceptAutocomplete") {
          acceptActiveMention();
          return;
        }
        if (action === "closeAutocomplete") {
          closeAutocompleteForCurrentQuery();
          return;
        }
        if (action === "cancel") {
          if (composerMode.kind === "reply") onCancelReply();
          else onCancel?.();
        }
      })
      .catch(() => {
        appendSubmitDiagnostic("blocked", "trigger=keyboard reason=resolver_failed");
      })
      .finally(() => {
        keyResolutionPendingRef.current = false;
      });
  }

  const emojiControl = (
    <span className="composer-emoji-anchor">
      <Tooltip label={t("composer.emoji")} placement="above">
        {(tooltipProps) => (
          <button
            ref={emojiButtonRef}
            className="icon-button"
            type="button"
            aria-label={t("composer.emoji")}
            aria-expanded={emojiPickerOpen}
            aria-haspopup="dialog"
            disabled={!canInsert}
            onClick={toggleEmojiPicker}
            {...tooltipProps}
          >
            <Smile size={ICON_SIZE.control} />
          </button>
        )}
      </Tooltip>
      {emojiPickerOpen ? (
        <LazyEmojiPicker
          anchorRef={emojiButtonRef}
          recentEmojis={recentEmojis}
          customEmojiPacks={customEmojiPacks}
          onRecentEmojisChange={(emojis) => void onRecentEmojisChange(emojis)}
          onSelect={insertEmoji}
          onClose={closeEmojiPicker}
        />
      ) : null}
    </span>
  );

  const handleSelectSticker = useCallback(
    (sticker: StickerSelection) => {
      if (!activeRoomId || !imagePacksRuntime.sendSticker) {
        return;
      }
      const threadRoot = surface === "thread" ? activeThreadRootId : null;
      void imagePacksRuntime.sendSticker(activeRoomId, sticker, threadRoot);
    },
    [activeRoomId, activeThreadRootId, imagePacksRuntime, surface]
  );

  const stickerControl =
    !editorOnly && imagePacksRuntime.sendSticker && activeRoomId ? (
      <span className="composer-sticker-control">
        <Tooltip label={t("composer.sticker")} placement="above">
          {(tooltipProps) => (
            <button
              ref={stickerButtonRef}
              className="icon-button"
              type="button"
              aria-label={t("composer.sticker")}
              aria-expanded={stickerPickerOpen}
              aria-haspopup="dialog"
              disabled={!canEdit || isSending}
              onClick={toggleStickerPicker}
              {...tooltipProps}
            >
              <Sticker size={ICON_SIZE.control} />
            </button>
          )}
        </Tooltip>
        {stickerPickerOpen ? (
          <StickerPicker
            anchorRef={stickerButtonRef}
            packs={stickerPacks}
            onSelectSticker={handleSelectSticker}
            onClose={closeStickerPicker}
          />
        ) : null}
      </span>
    ) : null;

  const handleSelectGif = useCallback(
    (gif: GifSearchResult) => {
      setPendingGif(gif);
      void gifPickerRuntime.fetchRemoteGifMedia(gif.media_url);
      scheduleEditorFocus();
    },
    [gifPickerRuntime, scheduleEditorFocus]
  );

  const gifControl =
    !editorOnly && gifPickerEnabled ? (
      <span className="composer-gif-control">
        <Tooltip label={t("composer.gifButton")} placement="above">
          {(tooltipProps) => (
            <button
              ref={gifButtonRef}
              className="icon-button composer-gif-button"
              type="button"
              aria-label={t("composer.gifButton")}
              aria-expanded={gifPickerOpen}
              aria-haspopup="dialog"
              data-testid="composer-gif-button"
              disabled={!canInsert || isSending}
              onClick={toggleGifPicker}
              {...tooltipProps}
            >
              <span className="composer-gif-badge" aria-hidden="true">
                {t("timeline.gifRemoteLabel")}
              </span>
            </button>
          )}
        </Tooltip>
        {gifPickerOpen ? (
          <GifPicker
            anchorRef={gifButtonRef}
            onQueryGifPicker={gifPickerRuntime.queryGifPicker}
            onFetchRemoteGifMedia={gifPickerRuntime.fetchRemoteGifMedia}
            onSelectGif={handleSelectGif}
            onOpenSettings={gifPickerRuntime.openGifSettings}
            onClose={closeGifPicker}
          />
        ) : null}
      </span>
    ) : null;

  const pendingGifMediaEntry = pendingGif
    ? gifMediaCache?.[pendingGif.media_url] ?? gifMediaCache?.[pendingGif.preview_url]
    : undefined;
  const pendingGifSrc =
    pendingGifMediaEntry?.kind === "ready"
      ? renderableThumbnailSourceUrl(pendingGifMediaEntry.source_ref)
      : null;
  const pendingGifStillSrc =
    pendingGifMediaEntry?.kind === "ready"
      ? renderableThumbnailStillSourceUrl(pendingGifMediaEntry.source_ref)
      : null;

  // The count is part of the clock's accessible name as well as its badge: the
  // badge itself is presentation-only, so assistive technology still learns how
  // many messages this room already has waiting.
  const scheduleLaterLabel =
    scheduledSendCount > 0
      ? t("scheduled.sendLaterWithCount", { count: scheduledSendCount })
      : t("scheduled.sendLater");

  const footerControls = (
    <div className="composer-footer-controls">
      <input
        ref={fileInputRef}
        className="composer-file-input"
        type="file"
        multiple
        tabIndex={preferSendFirst ? -1 : undefined}
        aria-label={t("composer.attachFileInput")}
        onChange={(event) => {
          void onAttachFileChange(event);
        }}
      />
      <Tooltip label={t("composer.attachFile")} placement="above">
        {(tooltipProps) => (
          <button
            className="icon-button"
            type="button"
            aria-label={t("composer.attachFile")}
            disabled={!canEdit}
            onClick={() => fileInputRef.current?.click()}
            {...tooltipProps}
          >
            <Paperclip size={ICON_SIZE.control} />
          </button>
        )}
      </Tooltip>
      <Tooltip label={t("composer.mention")} placement="above">
        {(tooltipProps) => (
          <button
            className="icon-button"
            type="button"
            aria-label={t("composer.mention")}
            disabled={!canInsert}
            onMouseDown={keepComposerFocus}
            onClick={insertMentionTrigger}
            {...tooltipProps}
          >
            <AtSign size={ICON_SIZE.control} />
          </button>
        )}
      </Tooltip>
      {emojiControl}
      {onScheduleSend ? (
        <Tooltip label={scheduleLaterLabel} placement="above">
          {(tooltipProps) => (
            <button
              className="icon-button composer-schedule-button"
              type="button"
              data-count={scheduledSendCount > 0 ? scheduledSendCount : undefined}
              aria-label={scheduleLaterLabel}
              disabled={!canEdit || isSending || !localValue.trim() || hasStagedUploads}
              onClick={openScheduleForm}
              {...tooltipProps}
            >
              <Clock3 size={ICON_SIZE.control} />
              {scheduledSendCount > 0 ? (
                <span className="composer-schedule-badge" aria-hidden="true">
                  {scheduledSendCount}
                </span>
              ) : null}
            </button>
          )}
        </Tooltip>
      ) : null}
      {stickerControl}
      {gifControl}
      {onStartPoll ? (
        <span ref={plusMenuRef} className="composer-plus-anchor">
          <Tooltip label={t("composer.moreActions")} placement="above">
            {(tooltipProps) => (
              <button
                ref={plusMenuTriggerRef}
                className="icon-button composer-plus-button"
                type="button"
                aria-label={t("composer.moreActions")}
                aria-haspopup="menu"
                aria-expanded={plusMenuOpen}
                disabled={!canEdit}
                data-testid="composer-plus-button"
                onClick={() => setPlusMenuOpen((open) => !open)}
                {...tooltipProps}
              >
                <Plus size={ICON_SIZE.control} />
              </button>
            )}
          </Tooltip>
          {plusMenuOpen ? (
            <div
              ref={plusMenuListRef}
              className="composer-plus-menu"
              role="menu"
              aria-label={t("composer.moreActions")}
              onKeyDown={(event) => {
                if (event.key === "Escape" && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  event.stopPropagation();
                  setPlusMenuOpen(false);
                  plusMenuTriggerRef.current?.focus();
                  return;
                }
                onMenuKeyDown(event, event.currentTarget);
              }}
            >
              <button
                type="button"
                role="menuitem"
                className="composer-plus-menu-item"
                data-testid="composer-create-poll-item"
                onClick={() => {
                  setPlusMenuOpen(false);
                  setPollCreatorOpen(true);
                }}
              >
                <BarChart3 size={ICON_SIZE.compact} aria-hidden="true" />
                <span>{t("poll.createAction")}</span>
              </button>
            </div>
          ) : null}
        </span>
      ) : null}
    </div>
  );
  const sendControl = (
    <Tooltip
      label={isSending ? t("action.sending") : t("action.send")}
      placement="above"
      align="end"
    >
      {(tooltipProps) => (
        <button
          ref={sendButtonRef}
          className={`send-button ${sendEnabled ? "ready" : ""} ${isSending ? "is-sending" : ""}`}
          type="button"
          aria-label={isSending ? t("action.sending") : t("action.send")}
          disabled={!sendEnabled}
          onClick={() => submitDocument("button", localDocument, localValue)}
          {...tooltipProps}
        >
          <Send size={ICON_SIZE.input} />
        </button>
      )}
    </Tooltip>
  );

  const sendingAccountLabel = sendingAccount
    ? t("composer.sendingAs", {
        account: sendingAccount.name === sendingAccount.userId
          ? sendingAccount.userId
          : `${sendingAccount.name} (${sendingAccount.userId})`
      })
    : undefined;

  const replyQuoteText = replyQuote ? replyQuoteBody(replyQuote) : null;
  return (
    <section
      ref={sectionRef}
      className={`composer${editorOnly ? " is-editor-only" : ""}${fileDragActive ? " is-file-drag-over" : ""}`}
      aria-label={ariaLabel}
      data-file-drag-over={fileDragActive ? "true" : "false"}
      onDragEnter={onAttachmentDragEnter}
      onDragOver={onAttachmentDragOver}
      onDragLeave={onAttachmentDragLeave}
      onDrop={onAttachmentDrop}
    >
      <div className="composer-drop-overlay" aria-hidden={!fileDragActive}>
        {t("composer.dropFiles")}
      </div>
      {notice ? (
        <p className="composer-notice" role="status">
          {notice}
        </p>
      ) : null}
      {scheduledSendPersistenceFailed ? (
        <p className="composer-notice" role="status">
          {t("scheduled.persistenceFailed")}
        </p>
      ) : null}
      {!editorOnly && assistantDraft ? (
        <div className="composer-assistant-draft" role="note">
          <span className="composer-assistant-draft-label">
            <Bot size={ICON_SIZE.small} aria-hidden="true" />
            <span>{t("composer.assistantDraftMarker", { client: assistantDraft.client_name })}</span>
          </span>
          {onDismissAssistantDraft ? (
            <Tooltip label={t("composer.assistantDraftDismiss")} placement="below">
              {(tooltipProps) => (
                <button
                  className="icon-button"
                  type="button"
                  aria-label={t("composer.assistantDraftDismiss")}
                  onMouseDown={keepComposerFocus}
                  onClick={onDismissAssistantDraft}
                  {...tooltipProps}
                >
                  <X size={ICON_SIZE.small} />
                </button>
              )}
            </Tooltip>
          ) : null}
        </div>
      ) : null}
      {!editorOnly && composerMode.kind === "reply" ? (
        <div className="composer-reply-banner">
          {replyQuote ? (
            <div className="composer-reply-quote">
              <div className="composer-reply-quote-copy">
                <span className="composer-reply-quote-sender" dir="auto">
                  {peopleFacingLabel(replyQuote.sender_label)}
                </span>
                {replyQuote.formatted || replyQuoteText !== null ? (
                  <ComposerReplyBody
                    key={replyQuote.event_id}
                    quote={replyQuote}
                    text={replyQuoteText ?? ""}
                    codeBlockWrap={codeBlockWrap}
                    onOpenMatrixTarget={onOpenMatrixTarget}
                  />
                ) : null}
              </div>
              <ReplyQuoteThumbnail
                quote={replyQuote}
                state={replyQuoteThumbnail}
                surface="composer"
              />
            </div>
          ) : (
            <span className="composer-reply-label">{t("composer.replying")}</span>
          )}
          <Tooltip label={t("composer.cancelReply")} placement="below">
            {(tooltipProps) => (
              <button
                className="icon-button"
                type="button"
                aria-label={t("composer.cancelReply")}
                onClick={onCancelReply}
                {...tooltipProps}
              >
                <X size={ICON_SIZE.small} />
              </button>
            )}
          </Tooltip>
        </div>
      ) : null}
      <div className="composer-tools">
        <Tooltip label={t("composer.bold")} placement="below">
          {(tooltipProps) => (
            <button
              className="icon-button"
              type="button"
              aria-label={t("composer.bold")}
              disabled={!canInsert}
              onMouseDown={keepComposerFocus}
              onClick={() => applyInlineFormat("bold")}
              {...tooltipProps}
            >
              <Bold size={ICON_SIZE.input} />
            </button>
          )}
        </Tooltip>
        <Tooltip label={t("composer.italic")} placement="below">
          {(tooltipProps) => (
            <button
              className="icon-button"
              type="button"
              aria-label={t("composer.italic")}
              disabled={!canInsert}
              onMouseDown={keepComposerFocus}
              onClick={() => applyInlineFormat("italic")}
              {...tooltipProps}
            >
              <Italic size={ICON_SIZE.input} />
            </button>
          )}
        </Tooltip>
        <Tooltip label={t("composer.link")} placement="below">
          {(tooltipProps) => (
            <button
              className="icon-button"
              type="button"
              aria-label={t("composer.link")}
              disabled={!canInsert}
              onMouseDown={keepComposerFocus}
              onClick={applyLinkMarkdown}
              {...tooltipProps}
            >
              <Link2 size={ICON_SIZE.input} />
            </button>
          )}
        </Tooltip>
        <Tooltip label={t("composer.list")} placement="below">
          {(tooltipProps) => (
            <button
              className="icon-button"
              type="button"
              aria-label={t("composer.list")}
              disabled={!canInsert}
              onMouseDown={keepComposerFocus}
              onClick={() => applyBlockPrefix("- ", isListLine)}
              {...tooltipProps}
            >
              <List size={ICON_SIZE.input} />
            </button>
          )}
        </Tooltip>
        <Tooltip label={t("composer.quote")} placement="below">
          {(tooltipProps) => (
            <button
              className="icon-button"
              type="button"
              aria-label={t("composer.quote")}
              disabled={!canInsert}
              onMouseDown={keepComposerFocus}
              onClick={() => applyBlockPrefix("> ", isQuoteLine)}
              {...tooltipProps}
            >
              <TextQuote size={ICON_SIZE.input} />
            </button>
          )}
        </Tooltip>
        <Tooltip label={t("composer.code")} placement="below">
          {(tooltipProps) => (
            <button
              className="icon-button"
              type="button"
              aria-label={t("composer.code")}
              disabled={!canInsert}
              onMouseDown={keepComposerFocus}
              onClick={applyCodeMarkdown}
              {...tooltipProps}
            >
              <Code2 size={ICON_SIZE.input} />
            </button>
          )}
        </Tooltip>
        {/* Multi-account only: the toolbar row names the sender by Matrix ID,
            since display names alone do not tell accounts apart. */}
        {!editorOnly && sendingAccount ? (
          <span
            className="composer-sending-as"
            title={sendingAccountLabel}
            aria-label={sendingAccountLabel}
          >
            <span
              className={`composer-sending-as-dot ${sendingAccount.colorClassName}`}
              aria-hidden="true"
            />
            <span className="composer-sending-as-id" aria-hidden="true">
              {sendingAccount.userId}
            </span>
          </span>
        ) : null}
        {/* #453: this is an on/off switch for `SettingsValues.composer.math_mode`,
            not an insert-markup action like the buttons beside it. It speaks the
            same switch vocabulary as the settings panels so the state is
            readable at rest. */}
        <Tooltip
          label={mathModeEnabled ? t("composer.mathModeOn") : t("composer.mathModeOff")}
          placement="below"
          align="end"
        >
          {(tooltipProps) => (
            <button
              className="composer-math-toggle"
              type="button"
              role="switch"
              aria-checked={mathModeEnabled}
              aria-label={mathModeEnabled ? t("composer.mathModeOn") : t("composer.mathModeOff")}
              onMouseDown={keepComposerFocus}
              onClick={() => {
                void onMathModeChange(!mathModeEnabled);
              }}
              {...tooltipProps}
            >
              <Sigma size={ICON_SIZE.input} aria-hidden="true" />
              <span>{t("composer.mathMode")}</span>
              <span className="composer-math-switch-track" aria-hidden="true">
                <span className="composer-math-switch-thumb" />
              </span>
            </button>
          )}
        </Tooltip>
        {previewAvailable ? (
          <button
            className="composer-preview-toggle"
            type="button"
            aria-pressed={previewing}
            aria-keyshortcuts={IS_MAC_PLATFORM ? "Meta+Shift+P" : "Control+Shift+P"}
            onMouseDown={keepComposerFocus}
            onClick={() => (previewing ? closePreview() : setPreviewOpen(true))}
          >
            <Eye size={ICON_SIZE.input} aria-hidden="true" />
            <span>{t("composer.preview")}</span>
          </button>
        ) : null}
      </div>
      <MentionAutocomplete
        open={autocompleteOpen}
        listboxId={autocompleteListboxId}
        activeIndex={activeMentionIndex}
        candidates={activeMentionSuggestions}
        loading={mentionCandidatesLoading}
        activeOptionId={activeMentionOptionId}
        anchorRef={sectionRef}
        onDismiss={closeAutocompleteForCurrentQuery}
        onAccept={acceptMention}
        onMouseDown={keepComposerFocus}
      />
      {previewing && renderPreview ? (
        <ComposerPreviewPane
          document={localDocument}
          roomId={roomId}
          renderKey={mathModeEnabled ? "math" : "plain"}
          renderPreview={renderPreview}
          codeBlockWrap={codeBlockWrap}
          onOpenMatrixTarget={onOpenMatrixTarget}
          onExit={closePreview}
        />
      ) : null}
      {pendingGif && !editorOnly ? (
        <div
          className="composer-pending-gif"
          role="region"
          aria-label={t("composer.gifPendingLabel")}
          data-testid="composer-pending-gif"
        >
          <div className="composer-pending-gif-media">
            {pendingGifSrc ? (
              <AnimatedGifImage
                className="composer-pending-gif-image"
                src={pendingGifSrc}
                stillSrc={pendingGifStillSrc}
                alt={pendingGif.title || t("composer.gifPendingLabel")}
                width={pendingGif.preview_width || undefined}
                height={pendingGif.preview_height || undefined}
                byteSize={
                  pendingGifMediaEntry?.kind === "ready"
                    ? pendingGifMediaEntry.byte_count
                    : null
                }
              />
            ) : (
              <span className="composer-pending-gif-loading">
                {t("timeline.gifRemoteLoading")}
              </span>
            )}
          </div>
          <div className="composer-pending-gif-meta">
            <span className="composer-pending-gif-title">
              {pendingGif.title || t("composer.gifPendingLabel")}
            </span>
          </div>
          <button
            type="button"
            className="icon-button composer-pending-gif-remove"
            aria-label={t("composer.gifPendingRemove")}
            data-testid="composer-pending-gif-remove"
            onClick={() => setPendingGif(null)}
          >
            <X size={ICON_SIZE.compact} aria-hidden="true" />
          </button>
        </div>
      ) : null}
      <ImeInlineMentionEditor
        ref={editorRef}
        hidden={previewing}
        aria-label={ariaLabel}
        className="composer-inline-editor"
        data-placeholder={placeholder ?? t("composer.placeholder", { roomName })}
        document={localDocument}
        editable={canEdit}
        syncKey={draftKey}
        onDocumentChange={(nextDocument) => updateLocalDocument(nextDocument)}
        onSelectionChange={setDocumentSelection}
        // #1368: an outside press dismisses the suggestions for the current
        // mention query. Returning to the editor starts a new editing session,
        // so the same query offers its candidates again instead of staying
        // suppressed for the rest of the draft's life.
        onFocus={() => setDismissedMentionKey(null)}
        onKeyDown={onComposerKeyDown}
        onPaste={(event) => {
          const files = filesFromAttachmentTransfer(event.clipboardData);
          if (!canAttach) {
            // #1904: swallow an image paste an editor cannot stage, but leave a
            // text paste to the editor. Reading the native clipboard here would
            // hand the files to a surface that has nowhere to put them. #2090:
            // the editor takes the paste when it is editable and refuses it when
            // it is read-only, so this branch must not rewrite the draft either.
            if (files.length > 0 || attachmentPasteNeedsNativeImageRead(event.clipboardData)) {
              event.preventDefault();
            }
            return;
          }
          if (files.length > 0) {
            event.preventDefault();
            void attachDroppedOrPastedFiles(files);
          } else if (attachmentPasteNeedsNativeImageRead(event.clipboardData)) {
            event.preventDefault();
            void attachNativeClipboardImage();
          }
        }}
      />
      {uniqueResolvedCustomEmojis.length > 0 && !previewing ? (
        <div
          className="composer-resolved-emojis"
          role="status"
          aria-label={t("composer.customEmojiResolved")}
        >
          {uniqueResolvedCustomEmojis.map((entry) => (
            <span
              key={`${entry.shortcode}:${entry.url}`}
              className="composer-resolved-emoji-chip"
              data-resolved-shortcode={entry.shortcode}
            >
              <CustomEmojiImage
                mxcUri={entry.url}
                alt={`:${entry.shortcode}:`}
                title={entry.body}
                className="composer-resolved-emoji-img"
              />
              <span className="composer-resolved-emoji-code">:{entry.shortcode}:</span>
            </span>
          ))}
        </div>
      ) : null}
      {!editorOnly ? <div className="composer-footer">
        {preferSendFirst ? (
          <>
            {sendControl}
            {footerControls}
          </>
        ) : (
          <>
            {footerControls}
            {sendControl}
          </>
        )}
      </div> : (
        // #498: inline edits keep the shared emoji picker while attachment,
        // scheduled-send, and send controls stay out of the edit surface.
        <div className="composer-edit-aux">{emojiControl}</div>
      )}
      {scheduleOpen && onScheduleSend ? (
        <ImeSafeForm className="scheduled-send-form" onSubmit={submitSchedule}>
          <label className="scheduled-send-field">
            <span>{t("scheduled.timeInput")}</span>
            <input
              aria-label={t("scheduled.timeInput")}
              type="datetime-local"
              value={scheduleValue}
              onChange={(event) => setScheduleValue(event.currentTarget.value)}
            />
          </label>
          <ScheduledSendTimeAdjustments value={scheduleValue} onChange={setScheduleValue} />
          <div className="scheduled-send-form-actions">
            <button className="dialog-button" type="button" onClick={() => setScheduleOpen(false)}>
              {t("action.cancel")}
            </button>
            <button
              className="dialog-button is-primary"
              type="submit"
              disabled={!canEdit || scheduledSendTimestampFromInput(scheduleValue) === null}
            >
              {t("scheduled.schedule")}
            </button>
          </div>
        </ImeSafeForm>
      ) : null}
      {onStartPoll ? (
        <PollCreatorDialog
          open={pollCreatorOpen}
          returnFocusRef={plusMenuTriggerRef}
          onClose={closePollCreator}
          onSubmit={onStartPoll}
        />
      ) : null}
    </section>
  );
});

/** Mouse-driven adjusted to a native `datetime-local` scheduled-send value (#1124). */
export function ScheduledSendTimeAdjustments({
  value,
  onChange
}: {
  value: string;
  onChange: (value: string) => void;
}) {
  const adjustments: Array<{ id: MessageId; deltaMinutes: number }> = [
    { id: "scheduled.timeEarlierHour", deltaMinutes: -60 },
    { id: "scheduled.timeEarlierTenMinutes", deltaMinutes: -10 },
    { id: "scheduled.timeLaterTenMinutes", deltaMinutes: 10 },
    { id: "scheduled.timeLaterHour", deltaMinutes: 60 }
  ];
  return (
    <div className="scheduled-send-adjustments">
      {adjustments.map(({ id, deltaMinutes }) => (
        <button
          key={id}
          className="dialog-button scheduled-send-adjustment"
          type="button"
          aria-label={t(id)}
          onClick={() => onChange(shiftScheduledSendValue(value, deltaMinutes))}
        >
          {t(id)}
        </button>
      ))}
    </div>
  );
}

type MentionSection = {
  key: "users" | "room";
  label: string;
  candidates: Array<{ candidate: MentionCandidate; index: number }>;
};

function mentionSections(candidates: MentionCandidate[]): MentionSection[] {
  const users: MentionSection["candidates"] = [];
  const roomMentions: MentionSection["candidates"] = [];
  candidates.forEach((candidate, index) => {
    const item = { candidate, index };
    if (candidate.target.kind === "roomMention") {
      roomMentions.push(item);
    } else {
      users.push(item);
    }
  });
  return [
    ...(users.length ? [{ key: "users" as const, label: t("composer.mentionUsers"), candidates: users }] : []),
    ...(roomMentions.length
      ? [
          {
            key: "room" as const,
            label: t("composer.mentionRoomNotification"),
            candidates: roomMentions
          }
        ]
      : [])
  ];
}

function MentionOption({
  active,
  candidate,
  id,
  onAccept,
  onMouseDown
}: {
  active: boolean;
  candidate: MentionCandidate;
  id: string;
  onAccept: (candidate: MentionCandidate) => void;
  onMouseDown: (event: MouseEvent<HTMLButtonElement>) => void;
}) {
  const meta = mentionOptionMeta(candidate);
  const displayLabel = peopleFacingLabel(candidate.label);
  return (
    <button
      id={id}
      className={`composer-autocomplete-option ${active ? "is-active" : ""}`}
      key={candidate.key}
      type="button"
      role="option"
      aria-label={mentionOptionAriaLabel(candidate)}
      aria-selected={active ? "true" : "false"}
      data-mention-key={candidate.key}
      onMouseDown={onMouseDown}
      onClick={() => onAccept(candidate)}
    >
      <EntityAvatar
        avatar={candidate.avatar ?? null}
        className={`mention-option-avatar ${
          candidate.target.kind === "roomMention" ? "is-room-mention" : "is-user"
        }`}
        colorSeed={mentionTargetKey(candidate.target)}
        fallback={candidate.target.kind === "roomMention" ? "@" : avatarInitial(displayLabel)}
      />
      <span className="mention-option-main">
        <span className="mention-option-label" dir="auto">
          {displayLabel}
        </span>
        {candidate.membership === "invited" && (
          <span className="mention-option-meta mention-option-membership">
            {t("people.membershipInvited")}
          </span>
        )}
        <span className="mention-option-meta" dir="auto" aria-hidden="true">
          {meta}
        </span>
      </span>
    </button>
  );
}

function mentionOptionMeta(candidate: MentionCandidate): string {
  switch (candidate.target.kind) {
    case "user":
      return candidate.target.user_id;
    case "room":
      return candidate.target.room_id;
    case "roomMention":
      return t("composer.mentionRoomNotificationDescription");
  }
}

function mentionOptionAriaLabel(candidate: MentionCandidate): string {
  const meta = mentionOptionMeta(candidate);
  const label = peopleFacingLabel(candidate.label);
  const membership = candidate.membership === "invited" ? t("people.membershipInvited") : "";
  return [label, membership, meta].filter(Boolean).join(" ");
}

const ThreadComposer = memo(function ThreadComposer({
  canEdit,
  composerMode = PLAIN_COMPOSER_MODE,
  document,
  draftKey,
  hasStagedUploads = false,
  stagedUploadsReady = false,
  isSending,
  mathModeEnabled = true,
  recentEmojis = [],
  mentionCandidates = [],
  mentionCandidatesLoading = false,
  notice = null,
  scheduledSendPersistenceFailed = false,
  roomName = t("panel.thread"),
  resolveComposerKeyAction,
  onAttachFiles,
  onCancelReply = ignoreCancelReply,
  replyQuote = null,
  replyQuoteThumbnail,
  onDocumentChange,
  onMathModeChange,
  onRecentEmojisChange,
  onMentionQueryChange,
  onOpenMatrixTarget,
  onScheduleSend,
  onSend,
  onSendStagedUploads,
  onDiagnosticLogEntry,
  sendingAccount = null,
  assistantDraft = null,
  onDismissAssistantDraft,
  codeBlockWrap = true,
  roomId
}: {
  canEdit: boolean;
  /** #1643: the open thread composer's Rust-owned reply mode. */
  composerMode?: ComposerModeProp;
  document: ComposerDocument;
  draftKey: string;
  hasStagedUploads?: boolean;
  stagedUploadsReady?: boolean;
  isSending: boolean;
  mathModeEnabled?: boolean;
  codeBlockWrap?: boolean;
  recentEmojis?: string[];
  mentionCandidates?: MentionCandidate[];
  mentionCandidatesLoading?: boolean;
  notice?: string | null;
  /** Core-owned local scheduled-send save failure (#1159); see the main composer. */
  scheduledSendPersistenceFailed?: boolean;
  roomId?: string | null;
  roomName?: string;
  resolveComposerKeyAction: ResolveComposerKeyAction;
  onAttachFiles?: (files: File[]) => void | Promise<void>;
  onCancelReply?: () => void;
  replyQuote?: ComposerReplyQuote | null;
  replyQuoteThumbnail?: TimelineMediaDownloadState;
  onDocumentChange: (document: ComposerDocument) => void;
  onMathModeChange?: (enabled: boolean) => void | Promise<void>;
  onRecentEmojisChange?: (emojis: string[]) => void | Promise<void>;
  onMentionQueryChange?: (query: string | null) => void;
  onOpenMatrixTarget?: OpenMatrixTargetHandler;
  onScheduleSend?: (sendAtMs: number, document: ComposerDocument) => void | Promise<void>;
  onSend: (document: ComposerDocument) => void | Promise<void>;
  onSendStagedUploads?: () => void;
  onDiagnosticLogEntry?: (entry: DiagnosticLogEntry) => void;
  sendingAccount?: ComposerSendingAccount | null;
  assistantDraft?: AssistantDraftMarker | null;
  onDismissAssistantDraft?: () => void;
}) {
  // #1557: the `roomName` default and the labels below are catalog text.
  useActiveLocaleKey();
  return (
    <Composer
      surface="thread"
      sendingAccount={sendingAccount}
      canEdit={canEdit}
      composerMode={composerMode}
      hasStagedUploads={hasStagedUploads}
      stagedUploadsReady={stagedUploadsReady}
      isSending={isSending}
      mathModeEnabled={mathModeEnabled}
      codeBlockWrap={codeBlockWrap}
      recentEmojis={recentEmojis}
      onMathModeChange={onMathModeChange}
      onRecentEmojisChange={onRecentEmojisChange}
      mentionCandidates={mentionCandidates}
      mentionCandidatesLoading={mentionCandidatesLoading}
      notice={notice}
      scheduledSendPersistenceFailed={scheduledSendPersistenceFailed}
      resolveComposerKeyAction={resolveComposerKeyAction}
      draftKey={draftKey}
      ariaLabel={t("timeline.threadComposer")}
      document={document}
      placeholder={t("timeline.threadPlaceholder")}
      roomId={roomId}
      roomName={roomName}
      onAttachFiles={onAttachFiles}
      onCancelReply={onCancelReply}
      replyQuote={replyQuote}
      replyQuoteThumbnail={replyQuoteThumbnail}
      onDocumentChange={onDocumentChange}
      onMentionQueryChange={onMentionQueryChange}
      onOpenMatrixTarget={onOpenMatrixTarget}
      onScheduleSend={onScheduleSend}
      onSend={onSend}
      onSendStagedUploads={onSendStagedUploads}
      onDiagnosticLogEntry={onDiagnosticLogEntry}
      assistantDraft={assistantDraft}
      onDismissAssistantDraft={onDismissAssistantDraft}
    />
  );
});

const PLAIN_COMPOSER_MODE = { kind: "plain" } as const;

/** Default for a thread composer without a cancel route; one identity keeps Composer's memo. */
function ignoreCancelReply(): void {}

export { ThreadComposer };

function composerBodyLengthBucket(value: string): "empty" | "1-20" | "21-100" | "101-1000" | ">1000" {
  const length = value.trim().length;
  if (length === 0) return "empty";
  if (length <= 20) return "1-20";
  if (length <= 100) return "21-100";
  if (length <= 1_000) return "101-1000";
  return ">1000";
}

/** Shared mention popup used by normal, thread, and inline-edit composers. */
export function MentionAutocomplete({
  open,
  listboxId,
  activeIndex,
  candidates,
  loading,
  activeOptionId,
  anchorRef,
  onDismiss,
  onAccept,
  onMouseDown
}: {
  open: boolean;
  listboxId: string;
  activeIndex: number;
  candidates: MentionCandidate[];
  loading: boolean;
  activeOptionId?: string;
  anchorRef: RefObject<HTMLElement | null>;
  onDismiss: () => void;
  onAccept: (candidate: MentionCandidate) => void;
  onMouseDown: (event: MouseEvent<HTMLButtonElement>) => void;
}) {
  const popupRef = useRef<HTMLDivElement>(null);
  // #1368: the listbox renders in flow without a backdrop, so a press outside
  // the composer dismisses it instead of leaving it over the timeline. Presses
  // inside the composer (the editor, the tools, Send) keep it, because those
  // deliberately keep editing focus.
  useOutsidePressDismissal({
    open,
    kind: "composer-autocomplete",
    contentRef: popupRef,
    triggerRef: anchorRef,
    onDismiss
  });

  // #480: keep the keyboard-selected option visible inside the popup without
  // scrolling any ancestor. Only the popup's own scrollTop is adjusted, so the
  // timeline, composer, and page never jump. Runs again when candidates change
  // so a refreshed/reordered list also keeps the active option visible.
  useEffect(() => {
    const popup = popupRef.current;
    if (!popup) {
      return;
    }
    const activeOption = popup.querySelector<HTMLElement>('[aria-selected="true"]');
    if (!activeOption) {
      return;
    }
    const popupRect = popup.getBoundingClientRect();
    const optionRect = activeOption.getBoundingClientRect();
    const optionTop = optionRect.top - popupRect.top + popup.scrollTop;
    const optionBottom = optionTop + optionRect.height;
    if (optionTop < popup.scrollTop) {
      popup.scrollTop = optionTop;
    } else if (optionBottom > popup.scrollTop + popup.clientHeight) {
      popup.scrollTop = optionBottom - popup.clientHeight;
    }
  }, [activeIndex, candidates]);

  if (!open) {
    return null;
  }
  return (
    <div
      id={listboxId}
      ref={popupRef}
      className="composer-autocomplete"
      role="listbox"
      aria-label={t("composer.mentionSuggestions")}
      aria-activedescendant={activeOptionId}
    >
      {mentionSections(candidates).map((section) => (
        <div className="composer-autocomplete-section" key={section.key} role="presentation">
          <div className="composer-autocomplete-section-heading">{section.label}</div>
          {section.candidates.map(({ candidate, index }) => (
            <MentionOption
              active={index === activeIndex}
              candidate={candidate}
              id={`${listboxId}-option-${index}`}
              key={candidate.key}
              onAccept={onAccept}
              onMouseDown={onMouseDown}
            />
          ))}
        </div>
      ))}
      {loading ? (
        <div className="composer-autocomplete-loading" role="status">
          {t("composer.mentionLoading")}
        </div>
      ) : null}
    </div>
  );
}
