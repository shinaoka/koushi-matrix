import { ArrowUpRight, Bookmark, BookmarkMinus, RefreshCw } from "lucide-react";

import { formatPanelTimestamp, ICON_SIZE, roomDisplayLabel } from "../app/uiShared";
import type {
  RoomSummary,
  SavedMessageItem,
  SavedMessagesFailureKind,
  SavedMessagesState
} from "../domain/types";
import { t, type MessageId } from "../i18n/messages";
import { Tooltip } from "./Tooltip";

export interface SavedMessagesViewProps {
  savedMessages: SavedMessagesState;
  rooms: readonly RoomSummary[];
  onRefresh: () => void;
  onJumpToMessage: (roomId: string, eventId: string) => void;
  onUnsave: (roomId: string, eventId: string) => void;
}

function failureMessageId(kind: SavedMessagesFailureKind): MessageId {
  switch (kind) {
    case "notSaved":
      return "savedMessages.errorNotSaved";
    case "forbidden":
      return "savedMessages.errorForbidden";
    case "network":
      return "savedMessages.errorNetwork";
    case "sessionRequired":
    case "invalidRoomId":
    case "invalidEventId":
    case "server":
    case "sdk":
      return "savedMessages.operationFailed";
  }
}

export function SavedMessagesView({
  savedMessages,
  rooms,
  onRefresh,
  onJumpToMessage,
  onUnsave
}: SavedMessagesViewProps) {
  const roomsById = new Map(rooms.map((room) => [room.room_id, room]));
  const isLoading = savedMessages.load.kind === "loading";
  const loadFailed = savedMessages.load.kind === "failed";
  const items = savedMessages.items;

  return (
    <section
      className="saved-messages-panel"
      aria-label={t("savedMessages.title")}
      aria-busy={isLoading || savedMessages.operation.kind === "working" || undefined}
    >
      <div className="saved-messages-toolbar">
        <Tooltip label={t("savedMessages.refresh")} placement="below" align="end">
          {(tooltipProps) => (
            <button
              className="saved-messages-refresh-button"
              type="button"
              aria-label={t("savedMessages.refresh")}
              disabled={isLoading}
              onClick={onRefresh}
              {...tooltipProps}
            >
              <RefreshCw size={ICON_SIZE.micro} aria-hidden="true" />
              <span>{t("savedMessages.refresh")}</span>
            </button>
          )}
        </Tooltip>
      </div>

      {isLoading && items.length > 0 ? (
        <div className="saved-messages-status" role="status">
          {t("savedMessages.refreshing")}
        </div>
      ) : null}

      {savedMessages.operation.kind === "working" ? (
        <div className="saved-messages-status" role="status">
          {t(
            savedMessages.operation.operation === "save"
              ? "savedMessages.saving"
              : "savedMessages.unsaving"
          )}
        </div>
      ) : null}

      {loadFailed ? (
        <div className="saved-messages-error" role="alert">
          <span>{t("savedMessages.loadFailed")}</span>
          <button className="dialog-button" type="button" onClick={onRefresh}>
            {t("savedMessages.retry")}
          </button>
        </div>
      ) : null}

      {savedMessages.operation.kind === "failed" ? (
        <div className="saved-messages-error" role="alert">
          <span>{t(failureMessageId(savedMessages.operation.failure_kind))}</span>
        </div>
      ) : null}

      {isLoading && items.length === 0 ? (
        <p className="panel-empty-state">{t("savedMessages.loading")}</p>
      ) : items.length === 0 ? (
        <div className="saved-messages-empty">
          <Bookmark size={ICON_SIZE.control} aria-hidden="true" />
          <p className="panel-empty-state">{t("savedMessages.empty")}</p>
          <p className="saved-messages-empty-hint">{t("savedMessages.emptyHint")}</p>
        </div>
      ) : (
        <ul className="saved-messages-list" aria-label={t("savedMessages.title")}>
          {items.map((item) => (
            <SavedMessageRow
              key={`${item.room_id}:${item.event_id}`}
              item={item}
              room={roomsById.get(item.room_id)}
              onJumpToMessage={onJumpToMessage}
              onUnsave={onUnsave}
            />
          ))}
        </ul>
      )}
    </section>
  );
}

function SavedMessageRow({
  item,
  room,
  onJumpToMessage,
  onUnsave
}: {
  item: SavedMessageItem;
  room: RoomSummary | undefined;
  onJumpToMessage: (roomId: string, eventId: string) => void;
  onUnsave: (roomId: string, eventId: string) => void;
}) {
  const roomLabel = room ? roomDisplayLabel(room) : item.room_id;
  const savedAt = savedAtTime(item.ts);

  return (
    <li
      className="saved-messages-row"
      data-saved-room-id={item.room_id}
      data-saved-event-id={item.event_id}
    >
      <button
        className="saved-messages-row-open"
        type="button"
        aria-label={`${t("savedMessages.jumpToMessage")}: ${roomLabel}`}
        onClick={() => onJumpToMessage(item.room_id, item.event_id)}
      >
        <span className="saved-messages-row-icon" aria-hidden="true">
          <Bookmark size={ICON_SIZE.compact} />
        </span>
        <span className="saved-messages-row-details">
          <span className="saved-messages-row-room" dir="auto">
            {roomLabel}
          </span>
          {savedAt ? (
            <time className="saved-messages-row-time" dateTime={savedAt.dateTime}>
              {t("savedMessages.savedAt", { time: savedAt.label })}
            </time>
          ) : null}
        </span>
        <span className="saved-messages-row-jump" aria-hidden="true">
          <ArrowUpRight size={ICON_SIZE.micro} />
        </span>
      </button>
      <Tooltip label={t("savedMessages.unsaveAction")} placement="below" align="end">
        {(tooltipProps) => (
          <button
            className="saved-messages-row-unsave"
            type="button"
            aria-label={t("savedMessages.unsaveAction")}
            onClick={() => onUnsave(item.room_id, item.event_id)}
            {...tooltipProps}
          >
            <BookmarkMinus size={ICON_SIZE.micro} aria-hidden="true" />
          </button>
        )}
      </Tooltip>
    </li>
  );
}

/**
 * Render-safe saved timestamp. Rust rejects out-of-range timestamps, so this is
 * a defensive fallback for stale or synthetic state: an unrenderable `ts`
 * omits the time line instead of throwing `RangeError` and blanking the panel.
 */
function savedAtTime(ts: number): { dateTime: string; label: string } | null {
  const date = new Date(ts);
  if (Number.isNaN(date.getTime())) {
    return null;
  }
  return {
    dateTime: date.toISOString(),
    label: formatPanelTimestamp(ts)
  };
}
