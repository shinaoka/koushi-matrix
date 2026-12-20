import { type FormEvent, type ReactNode, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  Clock3,
  Edit3,
  FileText,
  Image as ImageIcon,
  Paperclip,
  Pin,
  PinOff,
  X
} from "lucide-react";
import { t } from "../i18n/messages";
import type {
  ComposerDocument,
  DesktopSnapshot,
  ScheduledSendItem,
  SearchResult,
  TimelineMediaDownloadState,
  MediaGalleryPagination,
  TimelineMediaGalleryItem,
  TimelineMessage,
  TextRange,
  UserProfile
} from "../domain/types";
import type { TimelineKey } from "../domain/coreEvents";
import { displaySourceRevision, type DisplayDemandPort } from "../domain/displayDemand";
import {
  DisplayDemandViewClient,
  allocateDisplayDemandPane,
  type DisplayDemandSlot
} from "./timeline/displayDemandClient";
import { contextMenuItems } from "../domain/contextMenus";
import { useImageDecodeSupport } from "../backend/imageDecodeSupport";
import {
  mediaSourceUrl,
  renderableThumbnailSourceUrl
} from "../backend/linkMediaRuntime";
import {
  renderTimelineMessageText,
  type TimelineRowActionHandlers
} from "./TimelineView";
import { ImeSafeForm } from "./ImeTextControl";
import { Composer, ScheduledSendTimeAdjustments } from "./composer";
import { EntityAvatar } from "./Shell";
import { Tooltip } from "./Tooltip";
import { documentFromText, plainBodyFromDocument } from "../domain/composerDocument";
import {
  ICON_SIZE,
  formatUploadBytes,
  mediaGalleryItemLabel,
  isImageLikeMediaKind,
  formatTime,
  formatScheduledSendTime,
  scheduledSendDeliveryLabel,
  datetimeLocalValueFromTimestamp,
  scheduledSendTimestampFromInput,
  avatarInitial,
  roomDisplayLabel,
  peopleFacingLabel,
  type OpenContextMenu
} from "../app/uiShared";

/**
 * #1969: the end of the gallery. While it is in view and Rust reports more
 * media may exist, the gallery asks Rust for the next media-browser page; a
 * page that adds nothing leaves it in view, so paging continues until media
 * fills the view or the room start is reached.
 */
function MediaGalleryEnd({
  pagination,
  onLoadOlder
}: {
  pagination: MediaGalleryPagination;
  onLoadOlder: () => void;
}) {
  const endRef = useRef<HTMLDivElement | null>(null);
  const [endVisible, setEndVisible] = useState(false);

  useEffect(() => {
    const node = endRef.current;
    if (!node) {
      return;
    }
    if (typeof IntersectionObserver === "undefined") {
      setEndVisible(true);
      return;
    }
    const observer = new IntersectionObserver((entries) => {
      setEndVisible(entries.some((entry) => entry.isIntersecting));
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    if (endVisible && pagination === "idle") {
      onLoadOlder();
    }
  }, [endVisible, onLoadOlder, pagination]);

  return (
    <div className="room-media-gallery-end" ref={endRef} role="status">
      {pagination === "loading" ? <span>{t("mediaGallery.loadingOlder")}</span> : null}
      {pagination === "failed" ? (
        <>
          <span>{t("mediaGallery.loadOlderFailed")}</span>
          <button className="dialog-button" type="button" onClick={onLoadOlder}>
            {t("mediaGallery.retry")}
          </button>
        </>
      ) : null}
    </div>
  );
}

function RoomMediaGallery({
  items,
  mediaDownloads,
  onOpenItem,
  pagination = "reachedStart",
  onLoadOlder,
  displayDemandPort,
  timelineKey,
  displayMedia
}: {
  items: TimelineMediaGalleryItem[];
  mediaDownloads: Record<string, TimelineMediaDownloadState>;
  onOpenItem: (index: number) => void;
  /** #1969: Rust's media-browser state; absent where nothing can page. */
  pagination?: MediaGalleryPagination;
  onLoadOlder?: () => void;
  /** #2605: gallery-surface display demand port sharing the account ledger. */
  displayDemandPort?: DisplayDemandPort | null;
  timelineKey?: TimelineKey | null;
  displayMedia?: Record<string, TimelineMediaDownloadState>;
}) {
  useImageDecodeSupport();
  const canLoadOlder = onLoadOlder !== undefined && pagination !== "reachedStart";
  const end = canLoadOlder ? (
    <MediaGalleryEnd pagination={pagination} onLoadOlder={onLoadOlder} />
  ) : null;

  const containerRef = useRef<HTMLElement | null>(null);
  const tileRefs = useRef(new Map<string, HTMLButtonElement>());
  const [visibleEventIds, setVisibleEventIds] = useState<ReadonlySet<string>>(() => new Set());

  const measureVisibleTiles = useCallback(() => {
    const container = containerRef.current;
    if (!container) {
      setVisibleEventIds((prev) => (prev.size === 0 ? prev : new Set()));
      return;
    }
    const rootRect = container.getBoundingClientRect();
    // Missing measurement or zero-height clipped viewport -> zero visible tiles (#2605 AC1).
    if (rootRect.height <= 0 || rootRect.width <= 0) {
      setVisibleEventIds((prev) => (prev.size === 0 ? prev : new Set()));
      return;
    }
    const next = new Set<string>();
    for (const [eventId, node] of tileRefs.current) {
      const rect = node.getBoundingClientRect();
      if (
        rect.width > 0 &&
        rect.height > 0 &&
        rect.bottom > rootRect.top &&
        rect.top < rootRect.bottom &&
        rect.right > rootRect.left &&
        rect.left < rootRect.right
      ) {
        next.add(eventId);
      }
    }
    setVisibleEventIds((prev) => {
      if (prev.size === next.size && [...next].every((id) => prev.has(id))) {
        return prev;
      }
      return next;
    });
  }, []);

  useLayoutEffect(() => {
    measureVisibleTiles();
  }, [items, measureVisibleTiles]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    const onScroll = () => measureVisibleTiles();
    container.addEventListener("scroll", onScroll, { passive: true });
    let resizeObserver: ResizeObserver | null = null;
    if (typeof ResizeObserver !== "undefined") {
      resizeObserver = new ResizeObserver(onScroll);
      resizeObserver.observe(container);
    }
    let intersectionObserver: IntersectionObserver | null = null;
    if (typeof IntersectionObserver !== "undefined") {
      intersectionObserver = new IntersectionObserver(
        (entries) => {
          const rootRect = container.getBoundingClientRect();
          if (rootRect.height <= 0 || rootRect.width <= 0) {
            setVisibleEventIds((prev) => (prev.size === 0 ? prev : new Set()));
            return;
          }
          setVisibleEventIds((prev) => {
            const next = new Set(prev);
            let changed = false;
            for (const entry of entries) {
              const eventId = (entry.target as HTMLElement).dataset.galleryEventId;
              if (!eventId) continue;
              if (entry.isIntersecting) {
                if (!next.has(eventId)) {
                  next.add(eventId);
                  changed = true;
                }
              } else if (next.has(eventId)) {
                next.delete(eventId);
                changed = true;
              }
            }
            return changed ? next : prev;
          });
        },
        { root: container }
      );
      for (const node of tileRefs.current.values()) {
        intersectionObserver.observe(node);
      }
    }
    return () => {
      container.removeEventListener("scroll", onScroll);
      resizeObserver?.disconnect();
      intersectionObserver?.disconnect();
    };
  }, [items, measureVisibleTiles]);

  const galleryPaneRef = useRef<string | null>(null);
  galleryPaneRef.current ??= allocateDisplayDemandPane();
  const [grantRevision, setGrantRevision] = useState(0);
  const [demandClient, setDemandClient] = useState<DisplayDemandViewClient | null>(null);
  const timelineKeyHash = timelineKey ? JSON.stringify(timelineKey) : "";

  useEffect(() => {
    if (!displayDemandPort || !timelineKey) {
      setDemandClient(null);
      return;
    }
    const client = new DisplayDemandViewClient({
      port: displayDemandPort,
      pane: galleryPaneRef.current!,
      surface: "gallery",
      timelineKey,
      actorGeneration: 0,
      timelineGeneration: 0,
      onGrantsChanged: () => setGrantRevision((value) => value + 1)
    });
    setDemandClient(client);
    return () => client.dispose();
  }, [displayDemandPort, timelineKeyHash]);

  const gallerySlots = useMemo<DisplayDemandSlot[]>(() => {
    const slots: DisplayDemandSlot[] = [];
    for (const item of items) {
      if (!visibleEventIds.has(item.event_id)) continue;
      if (!isImageLikeMediaKind(item.media.kind)) continue;
      slots.push({
        row: item.event_id,
        slot: "gallery",
        sourceEventId: item.event_id,
        sourceRevision: displaySourceRevision(item.media.source.mxc_uri),
        purpose: "galleryPreview"
      });
    }
    return slots;
  }, [items, visibleEventIds]);

  useLayoutEffect(() => {
    demandClient?.setSlots(gallerySlots);
  }, [demandClient, gallerySlots]);

  const permittedSlotsByEvent = useMemo(() => {
    const map = new Map<string, DisplayDemandSlot>();
    if (!demandClient) return map;
    for (const slot of gallerySlots) {
      if (demandClient.permits(slot)) {
        map.set(slot.row, slot);
      }
    }
    return map;
  }, [demandClient, gallerySlots, grantRevision]);

  if (items.length === 0) {
    return (
      <section
        ref={containerRef}
        className="room-media-gallery room-media-gallery-empty"
        role="region"
        aria-label={t("mediaGallery.region")}
      >
        {canLoadOlder ? null : (
          <div className="room-media-gallery-empty-state">
            <ImageIcon size={ICON_SIZE.control} aria-hidden="true" />
            <span>{t("mediaGallery.empty")}</span>
          </div>
        )}
        {end}
      </section>
    );
  }

  return (
    <section
      ref={containerRef}
      className="room-media-gallery"
      role="region"
      aria-label={t("mediaGallery.region")}
    >
      {items.map((item, index) => {
        const label = mediaGalleryItemLabel(item);
        const isVisible = visibleEventIds.has(item.event_id);
        const permittedSlot = displayDemandPort ? permittedSlotsByEvent.get(item.event_id) : null;
        const displayEntry =
          permittedSlot && displayMedia
            ? displayMedia[`${item.event_id}:${permittedSlot.sourceRevision}`]
            : undefined;
        const download = mediaDownloads[item.event_id];
        const readySource =
          displayEntry?.kind === "ready"
            ? displayEntry
            : download?.kind === "ready"
              ? download
              : null;
        // #2605: Attach a preview `<img src>` ONLY for visible tiles (and, when
        // display demand is active, only while granted). On a miss or offscreen
        // tile, retain the existing `<ImageIcon>` placeholder.
        const canRenderPreview =
          isImageLikeMediaKind(item.media.kind) &&
          isVisible &&
          (!displayDemandPort || Boolean(permittedSlot));
        const previewUrl =
          canRenderPreview && readySource
            // media-boundary: gallery tile source, only for a visible tile granted by the gallery display view.
            ? mediaSourceUrl(
                readySource.source_ref,
                readySource.mime_type ?? item.media.mimetype
              )
            : null;
        return (
          <button
            ref={(node) => {
              if (node) {
                tileRefs.current.set(item.event_id, node);
              } else {
                tileRefs.current.delete(item.event_id);
              }
            }}
            className="room-media-gallery-item"
            data-gallery-event-id={item.event_id}
            key={item.event_id}
            type="button"
            aria-label={t("mediaGallery.openItem", { filename: label })}
            onClick={() => onOpenItem(index)}
          >
            {previewUrl ? (
              <img
                className="room-media-gallery-preview"
                // media-boundary: renders the granted previewUrl above; null when not granted.
                src={previewUrl}
                alt={label}
                loading="lazy"
              />
            ) : isImageLikeMediaKind(item.media.kind) ? (
              <ImageIcon size={ICON_SIZE.control} aria-hidden="true" />
            ) : (
              <FileText size={ICON_SIZE.control} aria-hidden="true" />
            )}
            <span className="room-media-gallery-name" dir="auto">
              {label}
            </span>
            <span className="room-media-gallery-meta">
              {item.media.size !== null ? formatUploadBytes(item.media.size) : item.media.kind}
              {item.media.source.encrypted ? ` - ${t("mediaGallery.encrypted")}` : ""}
              {download?.kind === "pending" ? ` - ${t("mediaGallery.noPreview")}` : ""}
            </span>
          </button>
        );
      })}
      {end}
    </section>
  );
}

function isLocalDispatching(item: ScheduledSendItem): boolean {
  return item.handle.kind === "local" && item.is_dispatching === true;
}

function ScheduledMessagesList({
  items,
  onCancel,
  onReschedule,
  canEdit,
  mathModeEnabled,
  onMathModeChange,
  renderItemMeta,
  notice = null
}: {
  items: ScheduledSendItem[];
  onCancel: (scheduledId: string) => void;
  onReschedule: (scheduledId: string, document: ComposerDocument, sendAtMs: number) => void;
  /**
   * The composer's send admission (#1983). A locked session must not offer a
   * second editable box for a pending send.
   */
  canEdit: boolean;
  /**
   * Optional per-item context (destination room label, thread-reply flag). The
   * selected-room pane omits it; the scoped right panel supplies it.
   */
  renderItemMeta?: (item: ScheduledSendItem) => ReactNode;
  /** Required: an omitted setting renders as "on" with no-op handler (#1903). */
  mathModeEnabled: boolean;
  onMathModeChange: (enabled: boolean) => void | Promise<void>;
  /** #2541: localized failure reported for a refused scheduled-send request. */
  notice?: string | null;
}) {
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editDocument, setEditDocument] = useState<ComposerDocument>(() => documentFromText(""));
  const [editValue, setEditValue] = useState("");

  // #1983: the lock can arrive while the editor is already open, so the editor
  // closes with it instead of leaving a box the composer refuses to accept.
  useEffect(() => {
    if (!canEdit) setEditingId(null);
  }, [canEdit]);


  if (items.length === 0) {
    return null;
  }

  // #1993: mixed lists are possible on an MSC4140 server (an encrypted-room
  // schedule falls back to this device), so one account label would present a
  // local reservation as server-held, or the reverse.
  const hasLocalDelivery = items.some((item) => item.handle.kind === "local");
  const hasServerDelivery = items.some((item) => item.handle.kind === "server");
  const deliveryHeading =
    hasLocalDelivery && hasServerDelivery
      ? t("scheduled.mixedDelivery")
      : scheduledSendDeliveryLabel(items[0]!.handle);

  function openEdit(item: ScheduledSendItem) {
    setEditingId(item.scheduled_id);
    setEditDocument(item.document ?? documentFromText(item.body));
    setEditValue(datetimeLocalValueFromTimestamp(item.send_at_ms));
  }

  function submitEdit(event: FormEvent<HTMLFormElement>, item: ScheduledSendItem) {
    event.preventDefault();
    // #1983: every write from this list converges here, so the lock is checked
    // once on the way out rather than at each control that could reach it.
    if (!canEdit) {
      setEditingId(null);
      return;
    }
    if (isLocalDispatching(item)) {
      setEditingId(null);
      return;
    }
    const sendAtMs = scheduledSendTimestampFromInput(editValue);
    if (sendAtMs === null) {
      return;
    }
    if (!plainBodyFromDocument(editDocument).trim()) {
      return;
    }
    onReschedule(item.scheduled_id, editDocument, sendAtMs);
    setEditingId(null);
  }

  return (
    <section className="scheduled-messages" aria-label={t("scheduled.title")}>
      <div className="scheduled-messages-heading">
        <span>
          <Clock3 size={ICON_SIZE.compact} aria-hidden="true" />
          <strong>{t("scheduled.title")}</strong>
        </span>
        <span className="scheduled-messages-delivery-summary">{deliveryHeading}</span>
      </div>
      {/* The account capability says what the server supports, not how these
          reservations will be delivered, so both the heading and this notice read
          the entries themselves (#1993). */}
      {hasLocalDelivery ? (
        <p className="scheduled-messages-note">{t("scheduled.localFallbackNotice")}</p>
      ) : null}
      {notice ? (
        <p className="scheduled-messages-note" role="status">
          {notice}
        </p>
      ) : null}
      <ul className="scheduled-message-list">
        {items.map((item) => {
          const isEditing = editingId === item.scheduled_id;
          const dispatching = isLocalDispatching(item);
          return (
            <li className="scheduled-message-item" key={item.scheduled_id}>
              <div className="scheduled-message-main">
                <span className="scheduled-message-time">
                  <span>{formatScheduledSendTime(item.send_at_ms)}</span>
                  <span className="scheduled-message-delivery">
                    {scheduledSendDeliveryLabel(item.handle)}
                  </span>
                  {dispatching ? (
                    <span className="scheduled-message-delivery">{t("action.sending")}</span>
                  ) : null}
                </span>
                <span className="scheduled-message-body" dir="auto">
                  {item.body}
                </span>
                {renderItemMeta ? renderItemMeta(item) : null}
              </div>
              {isEditing ? (
                <ImeSafeForm
                  className="scheduled-message-edit"
                  onSubmit={(event) => submitEdit(event, item)}
                >
                  <Composer
                    editorOnly
                    canEdit={canEdit}
                    ariaLabel={t("scheduled.bodyInput")}
                    composerMode={{ kind: "plain" }}
                    draftKey={`scheduled:${item.scheduled_id}`}
                    isSending={false}
                    mathModeEnabled={mathModeEnabled}
                    onMathModeChange={onMathModeChange}
                    document={editDocument}
                    roomName={t("scheduled.title")}
                    onCancelReply={() => undefined}
                    onDocumentChange={setEditDocument}
                    onSend={() => undefined}
                  />
                  <label className="scheduled-send-field">
                    <span>{t("scheduled.timeInput")}</span>
                    <input
                      aria-label={t("scheduled.timeInput")}
                      type="datetime-local"
                      value={editValue}
                      onChange={(event) => setEditValue(event.currentTarget.value)}
                    />
                  </label>
                  <ScheduledSendTimeAdjustments value={editValue} onChange={setEditValue} />
                  <div className="scheduled-message-actions">
                    <button
                      className="timeline-send-bar-action"
                      type="button"
                      onClick={() => setEditingId(null)}
                    >
                      {t("action.cancel")}
                    </button>
                    <button
                      className="timeline-send-bar-action"
                      type="submit"
                      aria-label={t("scheduled.save")}
                      disabled={
                        dispatching ||
                        scheduledSendTimestampFromInput(editValue) === null ||
                        !plainBodyFromDocument(editDocument).trim()
                      }
                    >
                      {t("settings.propertySave")}
                    </button>
                  </div>
                </ImeSafeForm>
              ) : (
                <div className="scheduled-message-actions">
                  <button
                    className="timeline-send-bar-action"
                    type="button"
                    aria-label={t("scheduled.edit")}
                    disabled={!canEdit || dispatching}
                    onClick={() => openEdit(item)}
                  >
                    <Edit3 size={ICON_SIZE.micro} aria-hidden="true" />
                    <span>{t("context.editMessage")}</span>
                  </button>
                  <button
                    className="timeline-send-bar-action danger"
                    type="button"
                    aria-label={t("scheduled.cancel")}
                    disabled={dispatching}
                    onClick={() => onCancel(item.scheduled_id)}
                  >
                    <X size={ICON_SIZE.micro} aria-hidden="true" />
                    <span>{t("action.cancel")}</span>
                  </button>
                </div>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}

function PinnedEventsList({
  roomId,
  pinnedEvents,
  profileUsers = {},
  canWrite,
  onOpen,
  onUnpin
}: {
  roomId: string;
  pinnedEvents: DesktopSnapshot["state"]["domain"]["room_interactions"][string]["pinned_events"];
  profileUsers?: Record<string, UserProfile>;
  /**
   * #2087: unpinning is a room-state write every member reads, so it is closed
   * while the composer reports that nothing can be sent — the same rule the
   * message row's Pin follows. Opening a pinned message is a read and stays.
   */
  canWrite: boolean;
  onOpen?: (roomId: string, eventId: string, threadRootEventId: string | null) => void;
  onUnpin: (roomId: string, eventId: string) => void;
}) {
  return (
    <section className="pinned-events" aria-label={t("timeline.pinnedMessages")}>
      <div className="pinned-events-heading">
        <Pin size={ICON_SIZE.compact} aria-hidden="true" />
        <span>{t("timeline.pinnedMessages")}</span>
      </div>
      <div className="pinned-events-list">
        {pinnedEvents.map((event) => {
          const profile = event.sender ? profileUsers[event.sender] : undefined;
          const senderLabel = peopleFacingLabel(
            profile?.display_label,
            event.sender_label,
            event.sender
          );
          const avatarSource =
            profile?.avatar?.thumbnail.kind === "ready"
              // media-boundary: pinned-events popover sender avatar from the profile projection; popover-lifetime consumer.
              ? renderableThumbnailSourceUrl(profile.avatar.thumbnail.source_ref)
              : null;
          return (
          <div className="pinned-event" key={event.event_id}>
            <button
              className="pinned-event-main pinned-event-open"
              type="button"
              aria-label={
                event.body_preview ??
                (event.state === "unableToDecrypt"
                  ? t("timeline.pinnedEventUnableToDecrypt")
                  : t("timeline.pinnedMessage"))
              }
              onClick={() =>
                onOpen?.(roomId, event.event_id, event.thread_root_event_id ?? null)
              }
            >
              <EntityAvatar
                avatar={profile?.avatar ?? null}
                className="pinned-event-avatar"
                colorSeed={event.sender}
                fallback={avatarInitial(senderLabel)}
                sourceUrl={avatarSource}
              />
              <span className="pinned-event-details">
                <span className="pinned-event-sender" dir="auto">
                  {senderLabel}
                </span>
              <span className="pinned-event-body" dir="auto">
                {event.redacted
                  ? t("timeline.redactedMessage")
                  : event.state === "unableToDecrypt"
                    ? t("timeline.pinnedEventUnableToDecrypt")
                    : event.state === "unavailable"
                      ? t("timeline.pinnedEventUnavailable")
                  : event.body_preview ?? t("timeline.pinnedMessage")}
              </span>
              {event.timestamp_ms ? (
                <time className="pinned-event-time" dateTime={new Date(event.timestamp_ms).toISOString()}>
                  {formatScheduledSendTime(event.timestamp_ms)}
                </time>
              ) : null}
              </span>
            </button>
            {canWrite ? (
              <Tooltip label={t("timeline.unpinMessage")} placement="below" align="end">
                {(tooltipProps) => (
                  <button
                    className="pinned-event-action"
                    type="button"
                    aria-label={t("timeline.unpinMessage")}
                    onClick={() => onUnpin(roomId, event.event_id)}
                    {...tooltipProps}
                  >
                    <PinOff size={ICON_SIZE.micro} aria-hidden="true" />
                  </button>
                )}
              </Tooltip>
            ) : null}
          </div>
          );
        })}
      </div>
    </section>
  );
}

function PinnedMessagesEntry({
  count,
  onOpen
}: {
  count: number;
  onOpen: () => void;
}) {
  return (
    <button
      className="pinned-events-entry"
      type="button"
      aria-label={t("timeline.pinnedMessagesCount", { count })}
      onClick={onOpen}
    >
      <Pin size={ICON_SIZE.compact} aria-hidden="true" />
      <span>{t("timeline.pinnedMessagesCount", { count })}</span>
    </button>
  );
}

function SearchResults({
  indexingPending = false,
  pending = false,
  tooShortMinChars = null,
  query,
  results,
  rooms,
  onResultSelect
}: {
  indexingPending?: boolean;
  pending?: boolean;
  tooShortMinChars?: number | null;
  query: string;
  results: SearchResult[];
  rooms: DesktopSnapshot["state"]["domain"]["rooms"];
  onResultSelect: (roomId: string, eventId: string) => void;
}) {
  if (!query.trim()) {
    return null;
  }

  return (
    <section className="search-results" aria-busy={pending || undefined}>
      <div className="search-results-header">
        <span dir="auto">
            {pending
              ? t("search.searchingFor", { query })
              : tooShortMinChars !== null
                ? t("search.tooShort")
              : t(results.length === 1 ? "search.resultCountOne" : "search.resultCountMany", {
                  count: results.length,
                  query
                })}
        </span>
      </div>
      <div className="result-list">
        {!pending && results.length ? (
          results.map((result) => {
            const room = rooms.find((candidate) => candidate.room_id === result.room_id);
            return (
              <button
                className="result-button"
                key={`${result.room_id}:${result.event_id}`}
                type="button"
                onClick={() => onResultSelect(result.room_id, result.event_id)}
              >
                <span dir="auto">{highlight(result.snippet, result.highlights)}</span>
                <span className="result-meta">
                  <span dir="auto">{result.context_label ?? (room ? roomDisplayLabel(room) : null) ?? result.room_id}</span> ·{" "}
                  <time dateTime={new Date(result.timestamp_ms).toISOString()}>
                    {formatScheduledSendTime(result.timestamp_ms)}
                  </time>{" "}
                  · {matchFieldLabel(result.match_field)}
                </span>
              </button>
            );
          })
        ) : (
          <div className="empty-results">
            {t(
              pending
                ? "search.searching"
                : tooShortMinChars !== null
                  ? "search.tooShort"
                : indexingPending
                  ? "search.indexingPending"
                  : "search.noExactMatches"
            )}
          </div>
        )}
      </div>
    </section>
  );
}

function MessageArticle({
  currentUserId,
  message,
  highlights,
  onOpenContextMenu,
  onOpenThread,
  onRedactMessage,
  profileUsers,
  isIgnored
}: {
  currentUserId: string | null;
  message: TimelineMessage;
  highlights: TextRange[];
  onOpenContextMenu?: OpenContextMenu;
  onOpenThread: TimelineRowActionHandlers["onOpenThread"];
  onRedactMessage: (roomId: string, eventId: string) => void;
  profileUsers: Record<string, UserProfile>;
  isIgnored: boolean;
}) {
  const canManage = currentUserId === message.sender;
  const profile = profileUsers[message.sender];
  const senderDisplayLabel = peopleFacingLabel(
    profile?.display_label,
    profile?.display_name,
    profile?.original_display_label
  );

  return (
    <article
      className="message"
      data-event-id={message.event_id}
      onContextMenu={
        onOpenContextMenu
          ? (event) =>
              onOpenContextMenu(
                event,
                { kind: "message", message },
                contextMenuItems({
                  kind: "message",
                  canManage,
                  // This article renders `TimelineMessage`, which carries no
                  // Rust-owned `can_edit`, and it has no inline editing surface
                  // (#1100). Editing belongs to the timeline row.
                  canEdit: false,
                  canReply: false,
                  hasThread: true,
                  senderUserId: message.sender,
                  currentUserId: currentUserId ?? "",
                  roomId: message.room_id,
                  eventId: message.event_id,
                  isIgnored
                })
              )
          : undefined
      }
    >
      <div className="avatar" aria-hidden="true">
        {avatarInitial(senderDisplayLabel)}
      </div>
      <div className="message-main">
        <div className="message-heading">
          <span className="sender" dir="auto">{senderDisplayLabel}</span>
          <span className="time">{formatTime(message.timestamp_ms)}</span>
          {canManage ? (
            <span className="message-actions">
              <Tooltip label={t("timeline.redactMessage")} placement="below" align="end">
                {(tooltipProps) => (
                  <button
                    className="message-action"
                    type="button"
                    aria-label={t("timeline.redactMessage")}
                    onClick={() => onRedactMessage(message.room_id, message.event_id)}
                    {...tooltipProps}
                  >
                    <X size={ICON_SIZE.micro} />
                  </button>
                )}
              </Tooltip>
            </span>
          ) : null}
        </div>
        <div className="message-body" dir="auto">
          {renderTimelineMessageText(message.body, highlights, profileUsers)}
        </div>
        {message.attachment_filename ? (
          <div className="attachment">
            <Paperclip size={ICON_SIZE.small} />
            <span dir="auto">{message.attachment_filename}</span>
          </div>
        ) : null}
        {message.reply_count ? (
          <button
            className="reply-link"
            type="button"
            onClick={() =>
              onOpenThread(message.room_id, message.event_id, "existingThread")
            }
          >
            {t("timeline.viewReplies", { count: message.reply_count })}
          </button>
        ) : null}
      </div>
    </article>
  );
}

function highlight(text: string, ranges: SearchResult["highlights"]) {
  const valid = ranges
    .filter(
      ({ start_utf16, end_utf16 }) =>
        start_utf16 >= 0 && end_utf16 > start_utf16 && end_utf16 <= text.length
    )
    .sort((left, right) => left.start_utf16 - right.start_utf16);
  if (!valid.length) return text;

  const nodes: ReactNode[] = [];
  let cursor = 0;
  valid.forEach(({ start_utf16, end_utf16 }, index) => {
    if (start_utf16 < cursor) return;
    nodes.push(text.slice(cursor, start_utf16));
    nodes.push(
      <mark key={`${start_utf16}:${end_utf16}:${index}`}>
        {text.slice(start_utf16, end_utf16)}
      </mark>
    );
    cursor = end_utf16;
  });
  nodes.push(text.slice(cursor));
  return nodes;
}

function matchFieldLabel(field: SearchResult["match_field"]): string {
  switch (field) {
    case "messageBody":
      return t("search.matchMessage");
    case "attachmentFileName":
      return t("search.matchAttachmentFileName");
  }
}

export {
  RoomMediaGallery,
  ScheduledMessagesList,
  PinnedEventsList,
  PinnedMessagesEntry,
  SearchResults,
  MessageArticle
};
