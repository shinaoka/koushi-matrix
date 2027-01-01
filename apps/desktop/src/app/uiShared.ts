// Shared module-level items extracted from App.tsx.
// This module is PURE — MUST NOT import @tauri-apps/*.

import {
  type MouseEvent
} from "react";

import { uiDateTimeFormat } from "../domain/intlFormatCache";
import { serverNameFromMatrixId } from "../domain/matrixPermalink";
import type {
  ComposerMode,
  ImageUploadCompressionMode,
  ImageUploadCompressionPolicy,
  MentionTarget,
  OperationFailureKind,
  ResolveComposerKeyAction,
  RoomTags,
  TimelineMediaGalleryItem,
  TimelineMediaKind,
  TimelineMessage
} from "../domain/types";
import type { ContextMenuItem } from "../domain/contextMenus";
import { getActiveLocale, t, type MessageId } from "../i18n/messages";
import { forwardDestinationsFrom } from "../domain/roomDisplayLabel";

export {
  collidingRoomLabels,
  forwardDestinationsFrom
} from "../domain/roomDisplayLabel";
export {
  cappedRoomLabel,
  roomDisplayLabel,
  roomListItemLabel,
  roomSpaceLabel,
  roomSpaceLabelsByRoomId
} from "../domain/roomDisplayLabel";

export type { MentionCandidate } from "../domain/projectionTypes";

export function peopleFacingLabel(
  ...projectedLabels: Array<string | null | undefined>
): string {
  for (const label of projectedLabels) {
    const normalized = label?.trim();
    if (normalized && !/^@[^\s:]+:[^\s]+$/u.test(normalized)) {
      return normalized;
    }
  }
  return t("people.unknownUser");
}

// ===== Types =====

export type ContextMenuTarget =
  | {
      kind: "message";
      message: Pick<
        TimelineMessage,
        "sender" | "room_id" | "event_id" | "body" | "reply_count"
      >;
      /**
       * Opens the requesting row's own inline editor (#1100). The row owns both
       * the Edit affordance and the editing surface, so it supplies the action
       * instead of the shell synthesizing an edit from the menu.
       */
      onOpenEdit?: () => void;
      /**
       * Replies through the requesting row's own Reply route (#1643): a
       * thread-pane row targets the thread composer, not the main composer.
       */
      onReply?: () => void;
      onOpenThread?: () => void;
      /**
       * Visible message-text selection captured by the row before the menu took
       * focus (#1155). Renderer-local and ephemeral: it never enters Rust state,
       * a log, or persisted storage.
       */
      selectedText?: string;
    }
  | { kind: "room"; roomId: string; dmUserId?: string | null }
  | { kind: "space"; spaceId: string }
  | { kind: "spaceMember"; spaceId: string; userId: string; generation: number }
  | { kind: "account" };

export type OpenContextMenu = (
  event: MouseEvent<HTMLElement>,
  target: ContextMenuTarget,
  items: ContextMenuItem[]
) => void;

export type ActiveContextMenu = {
  x: number;
  y: number;
  target: ContextMenuTarget;
  items: ContextMenuItem[];
};

export type PrimaryView = "timeline" | "invites" | "explore" | "activity";

/**
 * React-local view of the composer mode. Matrix semantics (the reply target)
 * stay Rust-owned; this is a presentational mapping of the WIRE value
 * `snapshot.state.ui.timeline.composer.mode` (externally tagged ComposerMode).
 */
export type ComposerModeProp =
  | { kind: "plain" }
  | { kind: "reply"; in_reply_to_event_id: string };

export type ImageUploadDimensionsPayload = {
  width: number;
  height: number;
};

export type ImageUploadVariantInfoPayload = {
  mime_type: string;
  byte_count: number;
  dimensions: ImageUploadDimensionsPayload | null;
};

export type ImageUploadVariantKindPayload = "Original" | "Compressed";

export type ImageUploadCompressionStatePayload = {
  mode: ImageUploadCompressionMode;
  policy: ImageUploadCompressionPolicy;
  original: ImageUploadVariantInfoPayload;
  selected: ImageUploadVariantInfoPayload;
  selected_variant: ImageUploadVariantKindPayload;
  skipped_small_image: boolean;
  metadata_stripped: boolean;
  thumbnail_refreshed: boolean;
};

export type UploadMediaThumbnailPayload = {
  mime_type: string;
  bytes: number[];
  width: number;
  height: number;
};

export type PreparedMediaUpload = {
  filename: string;
  mimeType: string;
  bytes: number[];
  imageDimensions?: ImageUploadDimensionsPayload;
  imageCompression?: ImageUploadCompressionStatePayload;
  thumbnail?: UploadMediaThumbnailPayload;
};

export type ImageCompressionVariant = {
  filename: string;
  mimeType: string;
  bytes: number[];
  byteCount: number;
  dimensions: ImageUploadDimensionsPayload;
  previewUrl: string;
  thumbnail: UploadMediaThumbnailPayload;
};

export type ImageCompressionPlan = {
  mode: ImageUploadCompressionMode;
  policy: ImageUploadCompressionPolicy;
  original: ImageCompressionVariant;
  compressed: ImageCompressionVariant;
  skippedSmallImage: boolean;
};

export type ImageCompressionDialogState = {
  plan: ImageCompressionPlan;
  resolve: (choice: ImageUploadVariantKindPayload | "cancel") => void;
};

export type SyncPresentation = {
  state: "running" | "starting" | "reconnecting" | "failed" | "stopped";
  label: string;
  detail: string | null;
  ariaLabel: string;
  restartable: boolean;
  /** Whether sync needs the user's "retry now" (`restart_sync`). */
  offersRetry: boolean;
};

// ===== Constants =====

export const EMPTY_ROOM_TAGS: RoomTags = { favourite: null, low_priority: null };

export const ICON_SIZE = {
  micro: 14,
  /** #1249: the compact room-list access glyphs. */
  access: 12,
  compact: 15,
  small: 16,
  input: 17,
  control: 18,
  panel: 19,
  rail: 20,
  large: 22,
  auth: 23,
  emptyState: 24
} as const;

// ===== Helpers =====

export const ignoreComposerKeyAction: ResolveComposerKeyAction = async () => "noop";

export function formatUploadBytes(byteCount: number): string {
  if (byteCount >= 1024 * 1024) {
    return `${(byteCount / (1024 * 1024)).toFixed(1)} MB`;
  }
  if (byteCount >= 1024) {
    return `${Math.max(1, Math.round(byteCount / 1024))} KB`;
  }
  return `${byteCount} B`;
}

export function formatUploadDimensions(dimensions: ImageUploadDimensionsPayload): string {
  return `${dimensions.width}x${dimensions.height}`;
}

/** Viewer metadata for media whose dimensions may be unknown. */
export function formatDimensions(width: number | null, height: number | null): string | null {
  if (!width || !height) {
    return null;
  }
  return `${width}x${height}`;
}

export function mediaGalleryItemLabel(item: TimelineMediaGalleryItem): string {
  return item.media.filename || item.event_id;
}

/** Media kinds the UI previews and opens through the image viewer. */
export function isImageLikeMediaKind(kind: TimelineMediaKind): boolean {
  return kind === "Image" || kind === "Sticker";
}

export function composerModeProp(mode: ComposerMode): ComposerModeProp {
  return mode === "Plain"
    ? { kind: "plain" }
    : { kind: "reply", in_reply_to_event_id: mode.Reply.in_reply_to_event_id };
}

export function syncStatePresentation(
  sync: import("../domain/types").DesktopSnapshot["state"]["domain"]["sync"]
): SyncPresentation {
  if (typeof sync === "string") {
    switch (sync) {
      case "starting":
        return {
          state: "starting",
          label: t("sync.starting"),
          detail: null,
          ariaLabel: t("sync.starting"),
          restartable: false,
          offersRetry: false
        };
      case "running":
        return {
          state: "running",
          label: t("sync.running"),
          detail: null,
          ariaLabel: t("sync.running"),
          restartable: false,
          offersRetry: false
        };
      case "stopped":
      default:
        return {
          state: "stopped",
          label: t("sync.stopped"),
          detail: null,
          ariaLabel: t("sync.stopped"),
          restartable: true,
          offersRetry: false
        };
    }
  }

  if ("reconnecting" in sync) {
    const detail = syncReasonLabel(sync.reconnecting);
    return {
      state: "reconnecting",
      label: t("sync.reconnecting"),
      detail,
      ariaLabel: detail
        ? t("sync.reconnectingWithReason", { reason: detail })
        : t("sync.reconnecting"),
      restartable: sync.reconnecting !== "sync_failed_auth",
      // Mirrors `SyncState::offers_retry`: other reconnects heal by themselves.
      offersRetry: sync.reconnecting === "sync_stalled"
    };
  }

  const detail = syncReasonLabel(sync.failed);
  return {
    state: "failed",
    label: t("sync.failed"),
    detail,
    ariaLabel: detail ? t("sync.failedWithReason", { reason: detail }) : t("sync.failed"),
    restartable: sync.failed !== "sync_failed_auth",
    offersRetry: sync.failed !== "sync_failed_auth"
  };
}

function syncReasonLabel(reason: string | null | undefined): string | null {
  switch (reason) {
    case "network_offline":
      return t("sync.reasonNetworkOffline");
    case "network_error":
      return t("sync.reasonNetworkError");
    case "sync_stalled":
      return t("sync.reasonStalled");
    case "sync_failed_http":
      return t("sync.reasonHttp");
    case "sync_failed_auth":
      return t("sync.reasonAuth");
    case "sync_failed_store":
      return t("sync.reasonStore");
    case "sync_failed_internal":
      return t("sync.reasonInternal");
    case "":
    case null:
    case undefined:
      return null;
    default:
      return reason;
  }
}

const avatarGraphemeSegmenter = new Intl.Segmenter();

/**
 * Counts user-visible characters (#1217): a decomposed name (base letter plus a
 * combining mark) is one grapheme, so its generated tile is not sized as if it
 * were twice as long. The stored name is never normalised or rewritten.
 */
export function graphemeCount(value: string): number {
  return [...avatarGraphemeSegmenter.segment(value)].length;
}

/**
 * The one placeholder-avatar initial for people, rooms, and Spaces (#1055).
 *
 * Element/Compound's rule (#414): drop one leading Matrix sigil (`@`, `#`,
 * `+`) and take the first grapheme, so accented letters, CJK, and emoji
 * sequences stay whole. It is uppercased here, as Compound's CSS does. The Rust
 * receipt-reader initials in `koushi-core` follow the same rule.
 */
export function avatarInitial(name: string | null | undefined): string {
  const trimmed = (name ?? "").trimStart();
  const value = ["@", "#", "+"].includes(trimmed[0] ?? "") ? trimmed.slice(1) : trimmed;
  const first = avatarGraphemeSegmenter.segment(value.trimStart())[Symbol.iterator]().next();
  const initial = first.done ? "" : first.value.segment.trim();
  return initial ? initial.toUpperCase() : "?";
}

export function elementAvatarColorIndex(id: string): 1 | 2 | 3 | 4 | 5 | 6 {
  const sum = id.split("").reduce((total, character) => total + character.charCodeAt(0), 0);
  return ((sum % 6) + 1) as 1 | 2 | 3 | 4 | 5 | 6;
}

export function operationFailureLabel(kind: OperationFailureKind): string {
  switch (kind) {
    case "forbidden":
      return t("directory.failureForbidden");
    case "notFound":
      return t("directory.failureNotFound");
    case "network":
      return t("directory.failureNetwork");
    case "timeout":
      return t("directory.failureTimeout");
    case "tooLarge":
      return t("directory.failureTooLarge");
    case "invalid":
      return t("directory.failureInvalid");
    case "sdk":
      return t("directory.failureSdk");
    // Policy-edit failure kinds are shown on the Room Info property card, not
    // in the directory lane; the directory label uses the generic SDK failure.
    case "unsupportedPolicyCondition":
    case "policyNotVerified":
      return t("directory.failureSdk");
  }
}

/**
 * The tooltip text for an access condition (#1166, #1220): its explanation, plus
 * the membership routes a restricted rule names.
 *
 * A verified single-Space route substitutes its Space name into the specific
 * message (#1220); otherwise only resolved names are listed, so an unknown or
 * invisible entry adds nothing rather than a guessed label or a raw id.
 */
export function roomAccessTooltipLabel(
  descriptionMessageId: MessageId,
  allowedRoomNames?: readonly string[] | null,
  spaceName?: string | null
): string {
  const trimmedSpaceName = spaceName?.trim();
  if (trimmedSpaceName) {
    return t(descriptionMessageId, { space: trimmedSpaceName });
  }
  const explanation = t(descriptionMessageId);
  const names = (allowedRoomNames ?? []).filter((name) => name.trim().length > 0);
  if (names.length === 0) {
    return explanation;
  }
  return `${explanation} ${t("access.allowedRooms", {
    rooms: names.join(t("access.labelSeparator"))
  })}`;
}

export function serverNameFromRoomId(roomId: string): string | null {
  if (!roomId.startsWith("!")) {
    return null;
  }
  // One owner for "server part of a Matrix id": a second local copy would
  // drift from the parser the join and permalink paths already share.
  return serverNameFromMatrixId(roomId);
}

export function formatTime(timestampMs: number): string {
  return uiDateTimeFormat({
    hour: "2-digit",
    minute: "2-digit"
  }).format(new Date(timestampMs));
}

export function formatPanelTimestamp(timestampMs: number): string {
  return uiDateTimeFormat({
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit"
  }).format(new Date(timestampMs));
}

export function formatScheduledSendTime(timestampMs: number): string {
  return formatPanelTimestamp(timestampMs);
}

export function defaultScheduleDateTimeValue(): string {
  return datetimeLocalValueFromTimestamp(Date.now() + 10 * 60 * 1000);
}

export function datetimeLocalValueFromTimestamp(timestampMs: number): string {
  const date = new Date(timestampMs);
  const pad = (value: number) => String(value).padStart(2, "0");
  return [
    date.getFullYear(),
    "-",
    pad(date.getMonth() + 1),
    "-",
    pad(date.getDate()),
    "T",
    pad(date.getHours()),
    ":",
    pad(date.getMinutes())
  ].join("");
}

/**
 * Shift a `datetime-local` value by whole minutes, keeping the wall-clock format.
 *
 * #1124: the scheduled-send fields are native `datetime-local` controls. Their
 * picker is the platform's, and on Linux it belongs to the WebKitGTK UI process:
 * the date comes from a popup the page cannot drive, and the time of day is only
 * reachable by discovering the control's keyboard segments. These adjustments let
 * the moment be moved with the mouse on every platform, without replacing the
 * native field.
 */
export function shiftScheduledSendValue(value: string, deltaMinutes: number): string {
  const timestampMs = scheduledSendTimestampFromInput(value);
  if (timestampMs === null) {
    return value;
  }
  return datetimeLocalValueFromTimestamp(timestampMs + deltaMinutes * 60_000);
}

/**
 * Error code Core publishes when a local scheduled-send save failed (#1159).
 * Mirrors `SCHEDULED_SEND_PERSISTENCE_FAILED` in
 * `crates/koushi-state/src/reducer/timeline.rs`.
 */
export const SCHEDULED_SEND_PERSISTENCE_FAILED_CODE = "scheduled_send_persistence_failed";

/**
 * Whether the composer must warn that scheduled-send changes are not durable.
 * Acceptance is not durability: the reservation exists in this session's memory
 * but not on disk, so it may not survive a restart.
 */
export function hasScheduledSendPersistenceFailure(
  errors: readonly { code: string }[] | undefined
): boolean {
  // Harness and hand-built snapshots can omit the list entirely; reading it must
  // not throw during render (a component test renders a partial snapshot).
  return (
    errors?.some((error) => error.code === SCHEDULED_SEND_PERSISTENCE_FAILED_CODE) ?? false
  );
}

export function scheduledSendTimestampFromInput(value: string): number | null {
  if (!value.trim()) {
    return null;
  }
  const timestampMs = new Date(`${value}:00`).getTime();
  return Number.isFinite(timestampMs) ? timestampMs : null;
}

/**
 * How one reservation will be delivered (#1993). The account capability says what
 * the server supports and follows the latest schedule operation, so it cannot
 * stand in for a single entry's guarantee.
 */
export function scheduledSendDeliveryLabel(
  handle: import("../domain/types").ScheduledSendHandle
): string {
  switch (handle.kind) {
    case "server":
      return t("scheduled.serverDelayedEvents");
    case "local":
      return t("scheduled.localFallback");
  }
}

type PinnedEvents =
  import("../domain/types").DesktopSnapshot["state"]["domain"]["room_interactions"][string]["pinned_events"];

const NO_PINNED_EVENTS: PinnedEvents = [];
const NO_PINNED_EVENT_IDS: string[] = [];
const pinnedEventIdsByEvents = new WeakMap<PinnedEvents, string[]>();
type SavedMessageItems = import("../domain/types").SavedMessageItem[];
const NO_SAVED_EVENT_IDS: string[] = [];
const savedEventIdsByItemsAndRoom = new WeakMap<SavedMessageItems, Map<string, string[]>>();
const forwardDestinationsByRooms = new WeakMap<
  import("../domain/types").DesktopSnapshot["state"]["domain"]["rooms"],
  {
    // Labels include catalog text (#1050) and Space context (#1403), so a
    // locale or Space-projection change invalidates them.
    spaces: import("../domain/types").DesktopSnapshot["state"]["domain"]["spaces"];
    locale: ReturnType<typeof getActiveLocale>;
    destinations: import("../domain/projectionTypes").TimelineForwardDestination[];
  }
>();

export function pinnedEventsForRoom(
  snapshot: import("../domain/types").DesktopSnapshot,
  roomId: string | null | undefined
): PinnedEvents {
  return roomId
    ? snapshot.state.domain.room_interactions[roomId]?.pinned_events ?? NO_PINNED_EVENTS
    : NO_PINNED_EVENTS;
}

/**
 * Pinned event ids for a room. The result keeps its identity while the Rust
 * projection it derives from does, so it is safe to pass to a memoized view.
 */
export function pinnedEventIdsForRoom(
  snapshot: import("../domain/types").DesktopSnapshot,
  roomId: string | null | undefined
): string[] {
  const events = pinnedEventsForRoom(snapshot, roomId);
  if (events.length === 0) return NO_PINNED_EVENT_IDS;
  let ids = pinnedEventIdsByEvents.get(events);
  if (!ids) {
    ids = events.map((event) => event.event_id);
    pinnedEventIdsByEvents.set(events, ids);
  }
  return ids;
}

/**
 * Saved event ids for a room (#60). Keeps reference identity while
 * `state.domain.saved_messages.items` does, so it is safe to pass to memoized views.
 */
export function savedEventIdsForRoom(
  snapshot: import("../domain/types").DesktopSnapshot,
  roomId: string | null | undefined
): string[] {
  if (!roomId) return NO_SAVED_EVENT_IDS;
  const items = snapshot.state.domain.saved_messages?.items;
  if (!items || items.length === 0) return NO_SAVED_EVENT_IDS;
  let byRoom = savedEventIdsByItemsAndRoom.get(items);
  if (!byRoom) {
    byRoom = new Map<string, string[]>();
    savedEventIdsByItemsAndRoom.set(items, byRoom);
  }
  let ids = byRoom.get(roomId);
  if (!ids) {
    const filtered = items
      .filter((item) => item.room_id === roomId)
      .map((item) => item.event_id);
    ids = filtered.length > 0 ? filtered : NO_SAVED_EVENT_IDS;
    byRoom.set(roomId, ids);
  }
  return ids;
}

/** Identity-stable per `rooms` projection, for the same reason as above. */
export function forwardDestinationsFromSnapshot(
  snapshot: import("../domain/types").DesktopSnapshot
): import("../domain/projectionTypes").TimelineForwardDestination[] {
  const { rooms, spaces } = snapshot.state.domain;
  const locale = getActiveLocale();
  const cached = forwardDestinationsByRooms.get(rooms);
  let destinations =
    cached?.locale === locale && cached.spaces === spaces ? cached.destinations : undefined;
  if (!destinations) {
    destinations = forwardDestinationsFrom(rooms, spaces);
    forwardDestinationsByRooms.set(rooms, { locale, spaces, destinations });
  }
  return destinations;
}

export function activeMentionQuery(value: string): { start: number; end: number; query: string } | null {
  // A completed email-shaped token stays plain text; a bare @ after text can
  // still start an explicit mention. Mention atoms delimit the editable query.
  if (/[a-zA-Z0-9.!#$%&'*+/=?^_`{|}~-]+@[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)+$/u.test(value)) {
    return null;
  }
  const match = /@([^\s@\uFFFC]*)$/u.exec(value);
  if (!match) {
    return null;
  }
  const query = match[1] ?? "";
  return {
    start: value.length - query.length - 1,
    end: value.length,
    query
  };
}

export function mentionTargetKey(target: MentionTarget): string {
  switch (target.kind) {
    case "user":
      return `user:${target.user_id}`;
    case "room":
      return `room:${target.room_id}`;
    case "roomMention":
      return "roomMention";
  }
}

export function threadReplyToTimelineMessage(
  reply: import("../domain/types").ThreadMessage
): import("../domain/types").TimelineMessage {
  return {
    room_id: reply.room_id,
    event_id: reply.event_id,
    sender: reply.sender,
    timestamp_ms: reply.timestamp_ms,
    body: reply.body,
    attachment_filename: null,
    reply_count: 0
  };
}

export function currentSavedSession(
  snapshot: import("../domain/types").DesktopSnapshot
): import("../domain/types").SavedSessionInfo | null {
  const session = snapshot.state.domain.session;
  if (!session.homeserver || !session.user_id || !session.device_id) {
    return null;
  }
  return {
    homeserver: session.homeserver,
    user_id: session.user_id,
    device_id: session.device_id
  };
}

export function shortcutLabelProfileFromLocaleProfile(
  profile: import("../domain/types").LocaleDisplayProfile
): import("../domain/shortcuts").ShortcutLabelProfile {
  return {
    platform: profile.platform,
    modLabel: profile.modifier_labels.primary
  };
}
