import type {
  CoreEventPayload,
  TimelineBottomArrival,
  TimelineGapId,
  TimelineKey
} from "../../domain/coreEvents";
import type {
  MarkdownDocumentDiffDto,
  MediaSaveNameFacts,
  TimelineFormattedBodyDto
} from "../../backend/linkMediaPort";
import type { ComposerDocument, TimelineScrollAnchor } from "../../domain/types";
import type { DisplayDemandPort } from "../../domain/displayDemand";

// ---------------------------------------------------------------------------
// Transport interface (Tauri IPC, browser fake, or test mock)
// ---------------------------------------------------------------------------

export interface TimelineTransport {
  /** Subscribe to `koushi-desktop://event`; returns an unsubscribe fn. */
  listenCoreEvents(listener: (payload: CoreEventPayload) => void): () => void;
  /** Re/subscribe this key after the listener is active so InitialItems cannot be missed. */
  ensureSubscribed?(timelineKey: TimelineKey): Promise<void>;
  /** Ask Core to restore the bounded room window to its live end. */
  returnToLive?(timelineKey: TimelineKey): Promise<void>;
  /** Invoke a backward-pagination command for this timeline key. */
  paginateBackwards(timelineKey: TimelineKey): Promise<void>;
  /** Request newer history for an anchored (`Focused`) timeline key. */
  paginateForwards?(timelineKey: TimelineKey): Promise<void>;
  repairTimeline?(roomId: string): Promise<void>;
  /** Send a reaction command for a timeline event. */
  sendReaction(roomId: string, eventId: string, reactionKey: string): Promise<void>;
  /** Retry a failed outbound send queue item. */
  retrySend(roomId: string, transactionId: string): Promise<void>;
  /** Cancel/delete an outbound send queue item. */
  cancelSend(roomId: string, transactionId: string): Promise<void>;
  /** Redact a reaction event. */
  redactReaction(
    roomId: string,
    eventId: string,
    reactionKey: string,
    reactionEventId: string
  ): Promise<void>;
  /** Send a read receipt for a room event. */
  sendReadReceipt(roomId: string, eventId: string, threadRootEventId?: string | null): Promise<void>;
  /** Advance the fully-read marker for a room event. */
  setFullyRead(roomId: string, eventId: string): Promise<void>;
  /** Set typing state for a room. */
  setTyping(roomId: string, isTyping: boolean): Promise<void>;
  /** Edit a timeline event's message body. */
  editMessage(
    roomId: string,
    eventId: string,
    document: ComposerDocument
  ): Promise<void>;
  /** Redact a timeline event. */
  redactMessage(roomId: string, eventId: string): Promise<void>;
  /** Pin a timeline event in the room. */
  pinEvent(roomId: string, eventId: string): Promise<void>;
  /** Unpin a timeline event in the room. */
  unpinEvent(roomId: string, eventId: string): Promise<void>;
  /** Save a timeline event to the user's personal saved messages (#60). */
  saveMessage?(roomId: string, eventId: string): Promise<void>;
  /** Remove a timeline event from the user's personal saved messages (#60). */
  unsaveMessage?(roomId: string, eventId: string): Promise<void>;
  /** Cast a vote on an MSC3381 poll (#50). */
  /** #2519: the clicked option; Rust owns the pending selection and vote payload. */
  castPollVote?(roomId: string, pollEventId: string, optionId: string): Promise<void>;
  /** End an MSC3381 poll (creator-only, #50). */
  endPoll?(roomId: string, pollEventId: string): Promise<void>;
  /** Fetch a Rust-allowlisted remote GIF URL into the bounded cache (#2202). */
  fetchRemoteGifMedia?(url: string): Promise<void>;
  /** Download an event-backed media attachment. */
  downloadMedia(roomId: string, eventId: string, timelineKey?: TimelineKey): Promise<void>;
  /**
   * #2545 stage 4: the typed display demand operation. When present, the
   * timeline sends its visible reply-quote slots as replace demand and Core
   * releases a quote's thumbnail state with its last grant; without it (a
   * browser fake or a test transport) visible quotes use
   * `requestReplyQuoteThumbnail`.
   */
  displayDemand?: DisplayDemandPort;
  /** Request the 96×96 thumbnail for a quoted original. */
  requestReplyQuoteThumbnail?(
    roomId: string,
    quotedEventId: string,
    timelineKey?: TimelineKey
  ): Promise<void>;
  /**
   * #1969: page the room's media browser so the gallery reaches media older
   * than the loaded timeline. Rust coalesces a request while a page is in
   * flight and ignores one after the room start.
   */
  paginateMediaGallery?(roomId: string): Promise<void>;
  /** Save an already downloaded media file through the host desktop shell. */
  saveMediaFile?(
    sourceRef: string,
    filename: string,
    saveName?: MediaSaveNameFacts | null
  ): Promise<void>;
  /**
   * #2096: read an already downloaded attachment's text for an inline preview.
   * It carries the timeline's account tab like `saveMediaFile`, so a read that
   * lands while the reader switches accounts still resolves that row's cache.
   */
  readMediaText?(sourceRef: string): Promise<string>;
  /** #2097: read a downloaded Markdown attachment, rendered by Core. */
  readMediaMarkdown?(sourceRef: string): Promise<TimelineFormattedBodyDto>;
  /** #2097: compute a line-level diff between two downloaded Markdown versions in Core. */
  readMediaMarkdownDiff?(
    previousSourceRef: string,
    currentSourceRef: string
  ): Promise<MarkdownDocumentDiffDto>;
  /** #2096: the bytes of a downloaded PDF, routed to the same tab as `readMediaText`. */
  readMediaPdf?(sourceRef: string): Promise<Uint8Array>;
  readMediaBytes?(sourceRef: string): Promise<Uint8Array>;
  /** Download a Matrix avatar thumbnail and return its cancelable request sequence. */
  downloadAvatarThumbnail?(mxcUri: string): Promise<string | void>;
  /** Cancel a renderer-owned avatar thumbnail demand. */
  cancelAvatarThumbnail?(mxcUri: string, requestSequence: string): Promise<void>;
  /** Request a Rust-owned safe source DTO for an event-backed item. */
  loadMessageSource(roomId: string, eventId: string): Promise<void>;
  /** Request missing room keys for an undecryptable event and retry decryption. */
  requestRoomKey(
    roomId: string,
    eventId: string,
    origin: "user" | "automatic",
    timelineKey?: TimelineKey
  ): Promise<void>;
  /** Forward an event-backed message through Rust-owned source projection. */
  forwardMessage(
    roomId: string,
    sourceEventId: string,
    destinationRoomId: string
  ): Promise<void>;
  /** Request Rust-owned link-preview metadata for a timeline event. */
  loadLinkPreviews(roomId: string, eventId: string): Promise<void>;
  /** Hide the link previews for a timeline event. */
  hideLinkPreview(roomId: string, eventId: string): Promise<void>;
  /** Report viewport facts; Rust owns marker/count semantics. */
  observeViewport?(
    roomId: string,
    firstVisibleEventId: string | null,
    lastVisibleEventId: string | null,
    visibleGapIds: TimelineGapId[],
    atBottom: boolean,
    /**
     * How the viewport reached its current position (#872): the renderer reports
     * the fact, Rust decides whether it counts as reading.
     */
    bottomArrival: TimelineBottomArrival,
    threadRootEventId: string | null,
    displayWindowRevision?: number,
    settledThreadReplyEventIds?: string[],
    settledThreadReplyGeneration?: number,
    settledThreadReplyActorGeneration?: number
  ): Promise<void>;
  /** Persist the current room-local read/scroll anchor. */
  updateScrollAnchor?(roomId: string, anchor: TimelineScrollAnchor): Promise<void>;
  /** Resolve a timestamp through Rust and open focused context. */
  openAtTimestamp?(roomId: string, timestampMs: number): Promise<void>;
}
