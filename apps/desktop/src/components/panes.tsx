import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type ReactNode
} from "react";
import {
  ArrowDown,
  Bell,
  Check,
  Clock3,
  Compass,
  Image as ImageIcon,
  LockKeyhole,
  LockOpen,
  MessageCircle,
  MoreHorizontal,
  Search,
  Users,
  X
} from "lucide-react";
import { t, tCount } from "../i18n/messages";
import { RoomAccessGlyphIcon } from "./RoomAccessGlyph";
import { Tooltip } from "./Tooltip";
import type {
  StagedUploadOutputSelection,
  ActivityMarkReadTarget,
  ActivityRow,
  ActivityState,
  ActivityStream,
  ActivityTab,
  DesktopSnapshot,
  DirectoryRoomSummary,
  ComposerDocument,
  MentionSurface,
  ResolveComposerKeyAction,
  SearchResult
} from "../domain/types";
import { focusedTimelineKey, roomTimelineKey } from "../domain/coreEvents";
import { invitePreviewLabel } from "../domain/roomDisplayLabel";
import {
  ROOM_ACCESS_CHECKING,
  roomAccessIndicator,
  sidebarRoomAccess
} from "../domain/accessCondition";
import { roomUnreadBadgeTone, sidebarRoomLowPriority } from "../domain/roomBadge";
import {
  ICON_SIZE,
  avatarInitial,
  hasScheduledSendPersistenceFailure,
  roomAccessTooltipLabel,
  operationFailureLabel,
  type ComposerModeProp,
  type OpenContextMenu
} from "../app/uiShared";
import {
  selectForwardDestinations,
  selectMentionCandidates,
  useAppStore
} from "../domain/appStore";
import {
  TimelineView,
  invokeReturnToLiveSafely,
  roomLatestDisplayEventId,
  type TimelineDiagnosticLogEntry,
  type TimelineDiagnostics,
  type OpenSenderDeviceAdvisory,
  type TimelineRowActionHandlers,
  type TimelineThreadAttention,
  type TimelineTransport,
  type ReturnToLiveHandler
} from "./TimelineView";
import { EntityAvatar } from "./Shell";
import {
  MessageArticle,
  RoomMediaGallery,
  ScheduledMessagesList,
  PinnedMessagesEntry,
  SearchResults
} from "./mediaLists";
import {
  MediaViewer,
  imageViewerEntriesFromGallery,
  mediaViewerEntryFromGallery,
  type MediaViewerEntry
} from "./mediaViewer";
import { Composer, type ComposerSendingAccount } from "./composer";
import { UploadStagingDialog, uploadStagingItemsAreSendable } from "./dialogs";
import { ImeSafeForm, ImeTextField } from "./ImeTextControl";
import { useStableEvent } from "./useStableEvent";
import { useTimelineStoreContext } from "./timelineStoreContext";
import { composerReplyQuote } from "../domain/composerReplyQuote";
import { replyQuoteHasThumbnail } from "./timeline/ReplyQuoteThumbnail";
import { touchpadScrollResamplingEnabled } from "./timeline/touchpadScrollResampler";
import { uiDateTimeFormat, uiNumberFormat } from "../domain/intlFormatCache";

const EMPTY_PINNED_EVENTS: DesktopSnapshot["state"]["domain"]["room_interactions"][string]["pinned_events"] = [];

function activityStream(activity: Extract<ActivityState, { kind: "open" }>, tab: ActivityTab): ActivityStream {
  return tab === "recent" ? activity.recent : activity.unread;
}

function activityTabLabel(tab: ActivityTab): string {
  return tab === "recent" ? t("activity.recent") : t("activity.unread");
}

function activityTimestamp(timestampMs: number): string {
  return uiDateTimeFormat({
    dateStyle: "medium",
    timeStyle: "short"
  }).format(new Date(timestampMs));
}

/**
 * #1545: the main pane when no room is selected (a Space with no rooms, or Home
 * after closing Activity). It is an empty state: no room header actions and no
 * composer, because there is no room to act on or send to.
 */
export function NoRoomPane() {
  return (
    <main className="main-pane no-room-pane" aria-labelledby="no-room-title">
      <div className="no-room-empty-state" role="status">
        <p id="no-room-title">{t("room.noRoomSelected")}</p>
      </div>
    </main>
  );
}

export function ActivityPane({
  activity,
  onClose,
  onLoadMore,
  onOpenRow,
  onRequestAvatarThumbnail,
  onRetryResolution,
  onSetTab
}: {
  activity: ActivityState;
  onClose: () => void;
  onLoadMore: (tab: ActivityTab, cursor: string | null) => void;
  onMarkRead: (target: ActivityMarkReadTarget) => void;
  onOpenRow: (row: ActivityRow) => void;
  /** Core-owned visible avatar demand callback shared with sidebar/member surfaces. */
  onRequestAvatarThumbnail?: (mxcUri: string) => void | Promise<void | (() => void)>;
  onRetryResolution: () => void;
  onSetTab: (tab: ActivityTab) => void;
}) {
  const activeTab =
    activity.kind === "open" ? activity.active_tab : activity.kind === "opening" ? activity.tab : "recent";
  const stream = activity.kind === "open" ? activityStream(activity, activeTab) : null;
  const rows = stream?.rows ?? [];
  // The background resolver hydrates Recent history. Verified room summaries
  // in Unread stay usable even when that history request is slow or fails.
  const resolution = activeTab === "recent" && activity.kind === "open"
    ? activity.unread.resolution
    : undefined;
  const visibleRows = activeTab === "unread"
    ? rows.filter((row) => row.kind === "roomUnread")
    : rows;
  const markReadState = activity.kind === "open" ? activity.mark_read : { kind: "idle" as const };

  return (
    <main className="main-pane activity-pane" aria-labelledby="activity-title">
      <header className="channel-header">
        <div className="channel-title">
          <Clock3 size={ICON_SIZE.large} />
          <h1 id="activity-title">{t("workspace.activity")}</h1>
        </div>
        <div className="activity-actions">
          <Tooltip
            label={t("action.close", { title: t("workspace.activity") })}
            placement="below"
            align="end"
          >
            {(tooltipProps) => (
              <button
                className="icon-button"
                type="button"
                aria-label={t("action.close", { title: t("workspace.activity") })}
                onClick={onClose}
                {...tooltipProps}
              >
                <X size={ICON_SIZE.control} />
              </button>
            )}
          </Tooltip>
        </div>
      </header>
      <div className="tabs" role="tablist" aria-label={t("activity.tabs")}>
        {(["recent", "unread"] as ActivityTab[]).map((tab) => (
          <button
            className={`tab ${activeTab === tab ? "is-active" : ""}`}
            role="tab"
            aria-selected={activeTab === tab}
            type="button"
            key={tab}
            disabled={activity.kind !== "open"}
            onClick={() => onSetTab(tab)}
          >
            {activityTabLabel(tab)}
          </button>
        ))}
      </div>
      {markReadState.kind === "failed" ? (
        <p className="activity-status" role="alert">
          {t("activity.markReadFailed")}
        </p>
      ) : null}
      <section className="activity-scroll" aria-label={activityTabLabel(activeTab)}>
        {activity.kind === "opening" ? (
          <div className="activity-empty">
            <Clock3 size={ICON_SIZE.emptyState} />
            <span>{t("activity.loading")}</span>
          </div>
        ) : (
          <>
            {resolution?.kind === "resolving" ? (
              <div className="activity-empty" role="status">
                <Clock3 size={ICON_SIZE.emptyState} />
                <span>{t("activity.resolvingUnread")}</span>
              </div>
            ) : resolution?.kind === "failed" ? (
              <div className="activity-empty" role="alert">
                <span>{t("activity.resolveFailed")}</span>
                <button className="dialog-button secondary" type="button" onClick={onRetryResolution}>
                  {t("activity.retryResolution")}
                </button>
              </div>
            ) : null}
            {visibleRows.length === 0 && resolution?.kind !== "resolving" && resolution?.kind !== "failed" ? (
              <div className="activity-empty">
                <Clock3 size={ICON_SIZE.emptyState} />
                <span>
                  {activeTab === "recent" ? t("activity.noRecent") : t("activity.noUnread")}
                </span>
              </div>
            ) : visibleRows.length > 0 ? (
              <ol className="activity-list">
            {visibleRows.map((row) => {
              const isPlaceholder = row.kind === "roomUnread";
              return (
                <li
                  className={`activity-row ${row.unread ? "is-unread" : ""} ${
                    !isPlaceholder && row.highlight ? "is-highlight" : ""
                  }`}
                  data-event-id={row.event_id ?? undefined}
                  data-room-id={row.room_id}
                  data-kind={row.kind}
                  key={`${row.room_id}:${isPlaceholder ? "roomUnread" : row.event_id}`}
                >
                  {isPlaceholder ? (
                    <button
                      className="activity-row-open"
                      type="button"
                      aria-label={t("activity.openItem", { room: row.room_label })}
                      onClick={() => onOpenRow(row)}
                    >
                      <EntityAvatar
                        avatar={null}
                        className="activity-row-avatar is-room"
                        colorSeed={row.room_id}
                        fallback={avatarInitial(row.room_label)}
                      />
                      <span className="activity-row-body">
                        <span className="activity-row-topline">
                          <strong dir="auto">{row.room_label}</strong>
                        </span>
                        <span className="activity-row-meta">
                          {row.unread ? <span>{t("activity.unreadBadge")}</span> : null}
                        </span>
                      </span>
                    </button>
                  ) : (
                    <button
                      className="activity-row-open"
                      type="button"
                      aria-label={t("activity.openItem", { room: row.room_label })}
                      onClick={() => onOpenRow(row)}
                    >
                      <EntityAvatar
                        avatar={row.sender_avatar}
                        className="activity-row-avatar is-user"
                        colorSeed={row.sender_id ?? row.room_id}
                        fallback={avatarInitial(row.sender_label ?? row.room_label)}
                        onRequestAvatarThumbnail={onRequestAvatarThumbnail}
                      />
                      <span className="activity-row-body">
                        <span className="activity-row-topline">
                          <strong dir="auto">
                            {row.sender_label ?? t("timeline.replyQuoteUnknownSender")}
                          </strong>
                          <time dateTime={new Date(row.timestamp_ms).toISOString()}>
                            {activityTimestamp(row.timestamp_ms)}
                          </time>
                        </span>
                        <span className="activity-row-context" dir="auto">
                          {row.context_label || row.room_label}
                        </span>
                        <span className="activity-row-preview" dir="auto">
                          {row.preview ?? t("activity.noPreview")}
                        </span>
                      </span>
                      <span className="activity-row-badges">
                        {row.unread ? <span>{t("activity.unreadBadge")}</span> : null}
                        {row.highlight ? <span>{t("activity.highlightBadge")}</span> : null}
                      </span>
                    </button>
                  )}
                </li>
              );
            })}
              </ol>
            ) : null}
          </>
        )}
      </section>
      {stream?.next_batch ? (
        <div className="activity-load-more">
          <button
            className="load-more-button"
            type="button"
            onClick={() => onLoadMore(activeTab, stream.next_batch)}
          >
            {t("activity.loadMore")}
          </button>
        </div>
      ) : null}
    </main>
  );
}

export function ExplorePane({
  addressDraft,
  addressNotice,
  isBusy,
  queryDraft,
  serverDraft,
  snapshot,
  onAddressChange,
  onJoinRoom,
  onQueryChange,
  onServerChange,
  onSearch,
  onSubmitAddress
}: {
  /** Matrix address or link to preview; separate from the directory search term. */
  addressDraft: string;
  /**
   * Why the last address submission produced nothing. Rust owns preview/join
   * state; this only explains input that never became a target.
   */
  addressNotice: "user" | "notRecognized" | null;
  isBusy: boolean;
  queryDraft: string;
  /** Homeserver whose public directory to query; blank means the user's own. */
  serverDraft: string;
  snapshot: DesktopSnapshot;
  onAddressChange: (value: string) => void;
  onJoinRoom: (room: DirectoryRoomSummary) => void;
  onQueryChange: (value: string) => void;
  onServerChange: (value: string) => void;
  onSearch: () => void;
  onSubmitAddress: () => void;
}) {
  const queryState = snapshot.state.domain.directory.query;
  const joinState = snapshot.state.domain.directory.join;
  const rooms = queryState.kind === "results" ? queryState.rooms : [];
  const searchDisabled = isBusy || queryState.kind === "querying";

  function submitSearch(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    onSearch();
  }

  function submitAddress(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    onSubmitAddress();
  }

  return (
    <main className="main-pane explore-pane" aria-labelledby="explore-title">
      <header className="channel-header">
        <div className="channel-title">
          <Compass size={ICON_SIZE.large} />
          <h1 id="explore-title">{t("workspace.explore")}</h1>
        </div>
      </header>
      <section className="directory-section" aria-label={t("directory.joinSectionTitle")}>
        <h2>{t("directory.joinSectionTitle")}</h2>
        <ImeSafeForm className="directory-search directory-address-form" onSubmit={submitAddress}>
          <label className="directory-search-field">
            <span>{t("directory.addressLabel")}</span>
            <ImeTextField
              type="text"
              value={addressDraft}
              syncKey="directory-address"
              aria-label={t("directory.addressLabel")}
              placeholder={t("directory.addressPlaceholder")}
              onChange={(event) => onAddressChange(event.currentTarget.value)}
            />
          </label>
          <button
            className="dialog-button is-primary"
            type="submit"
            aria-label={t("directory.preview")}
            disabled={isBusy}
          >
            <Compass size={ICON_SIZE.small} />
            <span>{t("directory.preview")}</span>
          </button>
        </ImeSafeForm>
        <p className="directory-field-helper">{t("directory.addressHelper")}</p>
        {addressNotice ? (
          <div className="directory-status" role="status">
            {addressNotice === "user"
              ? t("directory.addressIsUser")
              : t("directory.addressNotRecognized")}
          </div>
        ) : null}
      </section>
      <section className="directory-section" aria-label={t("directory.searchSectionTitle")}>
        <h2>{t("directory.searchSectionTitle")}</h2>
        <ImeSafeForm className="directory-search" onSubmit={submitSearch}>
          <label className="directory-search-field">
            <span>{t("directory.searchTermLabel")}</span>
            <ImeTextField
              type="search"
              value={queryDraft}
              syncKey="directory-search"
              aria-label={t("directory.searchTermLabel")}
              placeholder={t("directory.searchPlaceholder")}
              onChange={(event) => onQueryChange(event.currentTarget.value)}
            />
          </label>
          <label className="directory-search-field directory-search-server">
            <span>{t("directory.searchServer")}</span>
            <ImeTextField
              type="text"
              value={serverDraft}
              syncKey="directory-search-server"
              aria-label={t("directory.searchServer")}
              placeholder={t("directory.searchServerPlaceholder")}
              onChange={(event) => onServerChange(event.currentTarget.value)}
            />
          </label>
          <button
            className="dialog-button is-primary"
            type="submit"
            aria-label={t("directory.search")}
            disabled={searchDisabled}
          >
            <Search size={ICON_SIZE.small} />
            <span>
              {queryState.kind === "querying"
                ? t("directory.searching")
                : t("directory.search")}
            </span>
          </button>
        </ImeSafeForm>
        <p className="directory-field-helper">{t("directory.searchServerHelper")}</p>
      </section>
      {queryState.kind === "failed" ? (
        <div className="directory-status" role="status">
          {t("directory.searchFailed", {
            reason: operationFailureLabel(queryState.failureKind)
          })}
        </div>
      ) : null}
      <section className="directory-results" aria-label={t("directory.results")}>
        {queryState.kind === "querying" ? (
          <div className="empty-results" role="status">
            {t("directory.searching")}
          </div>
        ) : rooms.length ? (
          rooms.map((room) => {
            const alias = room.canonical_alias?.trim() || null;
            // Join by alias when there is one, otherwise by room id: a public
            // space often has no canonical alias, and refusing those would
            // make it findable but unjoinable.
            const joinTarget = alias ?? room.room_id;
            const joiningThisRoom =
              joinState.kind === "joining" && joinState.room_id_or_alias === joinTarget;
            const joinFailed =
              joinState.kind === "failed" && joinState.room_id_or_alias === joinTarget
                ? joinState
                : null;
            const isSpace = room.room_type === "m.space";
            const displayName =
              room.name.trim() ||
              alias ||
              t(isSpace ? "directory.unnamedSpace" : "directory.unnamedRoom");
            const canJoin = !joiningThisRoom && !isBusy;
            return (
              <article className="directory-result" key={room.room_id}>
                <div className="directory-result-avatar" aria-hidden="true">
                  <span dir="auto">{avatarInitial(displayName)}</span>
                </div>
                <div className="directory-result-main">
                  <h2>
                    <span className="directory-result-name" dir="auto">
                      {displayName}
                    </span>
                    <span className="directory-result-type">
                      {isSpace ? t("directory.spaceBadge") : t("directory.roomBadge")}
                    </span>
                  </h2>
                  <p dir="auto">
                    {room.topic?.trim() || alias || t("directory.noAlias")}
                  </p>
                  <div className="directory-result-meta">
                    <span>
                      {tCount("directory.memberCount", room.joined_members, {
                        count: uiNumberFormat().format(room.joined_members)
                      })}
                    </span>
                    {room.world_readable ? <span>{t("directory.worldReadable")}</span> : null}
                    {room.guest_can_join ? <span>{t("directory.guestCanJoin")}</span> : null}
                  </div>
                  {joinFailed ? (
                    <div className="directory-status" role="status">
                      {t("directory.joinFailed", {
                        reason: operationFailureLabel(joinFailed.failureKind)
                      })}
                    </div>
                  ) : null}
                </div>
                <button
                  className="dialog-button is-primary directory-join-button"
                  type="button"
                  aria-label={t("directory.joinRoom", { name: displayName })}
                  disabled={!canJoin}
                  onClick={() => onJoinRoom(room)}
                >
                  {joiningThisRoom ? t("directory.joining") : t("directory.join")}
                </button>
              </article>
            );
          })
        ) : (
          <div className="empty-results" role="status">
            {t("directory.noResults")}
          </div>
        )}
      </section>
    </main>
  );
}

export function InvitesPane({
  isBusy,
  inviteActionError,
  snapshot,
  onAcceptInvite,
  onDeclineInvite,
  onNewDm
}: {
  isBusy: boolean;
  inviteActionError: {
    roomId: string;
    action: "accept" | "decline";
    kind: "invalidInvite" | "forbidden" | "generic";
  } | null;
  snapshot: DesktopSnapshot;
  onAcceptInvite: (roomId: string) => void;
  onDeclineInvite: (roomId: string) => void;
  onNewDm: () => void;
}) {
  const invites = snapshot.state.domain.invites;
  const [selectedInviteId, setSelectedInviteId] = useState<string | null>(null);
  const selectedInvite =
    invites.find((invite) => invite.room_id === selectedInviteId) ?? invites[0] ?? null;
  const selectedInviteActionError =
    selectedInvite && inviteActionError?.roomId === selectedInvite.room_id
      ? inviteActionError
      : null;

  return (
    <main className="main-pane invites-pane" aria-labelledby="invites-title">
      <header className="channel-header">
        <div className="channel-title">
          <Bell size={ICON_SIZE.large} />
          <h1 id="invites-title">{t("workspace.invites")}</h1>
        </div>
        <div className="channel-actions">
          <button
            className="member-pill"
            type="button"
            aria-label={t("workspace.newDm")}
            onClick={onNewDm}
          >
            <MessageCircle size={ICON_SIZE.small} />
            <span>{t("workspace.newDm")}</span>
          </button>
        </div>
      </header>
      <nav className="tabs" aria-label={t("invite.tabs")}>
        <button className="tab is-active" type="button">
          {t("invite.pendingInvites")}
        </button>
      </nav>
      <section className="invites-layout" aria-label={t("invite.pendingInvites")}>
        <div className="invite-list">
          {invites.length ? (
            invites.map((invite) => {
              const displayName = invitePreviewLabel(invite);
              return (
                <button
                  className={`invite-row ${invite.room_id === selectedInvite?.room_id ? "is-active" : ""}`}
                  key={invite.room_id}
                  type="button"
                  aria-label={displayName}
                  onClick={() => setSelectedInviteId(invite.room_id)}
                >
                  <EntityAvatar
                    avatar={invite.avatar}
                    className={`invite-row-icon ${invite.is_dm ? "is-user" : "is-room"}`}
                    colorSeed={invite.room_id}
                    fallback={avatarInitial(displayName)}
                  />
                  <span className="invite-row-main">
                    <strong dir="auto">{displayName}</strong>
                    <small dir="auto">
                      {invite.inviter_display_name ?? t("invite.unknownInviter")}
                    </small>
                  </span>
                </button>
              );
            })
          ) : (
            <div className="empty-results" role="status">
              {t("invite.noPending")}
            </div>
          )}
        </div>
        <section className="invite-preview" aria-label={t("invite.preview")}>
          {selectedInvite ? (
            <>
              <div className="invite-preview-heading">
                <EntityAvatar
                  avatar={selectedInvite.avatar}
                  className={`invite-preview-icon ${selectedInvite.is_dm ? "is-user" : "is-room"}`}
                  colorSeed={selectedInvite.room_id}
                  fallback={avatarInitial(invitePreviewLabel(selectedInvite))}
                />
                <div>
                  <h2 dir="auto">{invitePreviewLabel(selectedInvite)}</h2>
                  <p dir="auto">
                    {selectedInvite.inviter_display_name
                      ? t("invite.fromInviter", {
                          inviter: selectedInvite.inviter_display_name
                        })
                      : t("invite.unknownInviter")}
                  </p>
                </div>
              </div>
              <div className="settings-summary-grid" aria-label={t("invite.summary")}>
                <SummaryTile
                  label={t("room.type")}
                  value={
                    selectedInvite.is_dm
                      ? t("room.directMessage")
                      : selectedInvite.is_space
                        ? t("search.scopeSpace")
                        : t("search.scopeRoom")
                  }
                />
                {/*
                  #1661: a Space's topic is its description, shown whole with
                  its line breaks.
                */}
                <SummaryTile
                  label={selectedInvite.is_space ? t("space.description") : t("invite.topic")}
                  multiline={selectedInvite.is_space}
                  value={
                    selectedInvite.topic ??
                    (selectedInvite.is_space ? t("space.noDescription") : t("invite.noTopic"))
                  }
                />
              </div>
              {selectedInviteActionError ? (
                <div className="invite-status" role="alert">
                  {selectedInviteActionError.action === "decline"
                    ? t("invite.declineFailed")
                    : selectedInviteActionError.kind === "invalidInvite"
                      ? t("invite.invalidInvite")
                      : selectedInviteActionError.kind === "forbidden"
                        ? t("invite.forbidden")
                        : t("invite.acceptFailed")}
                </div>
              ) : null}
              <div className="invite-actions">
                <button
                  className="dialog-button"
                  type="button"
                  aria-label={t("invite.decline")}
                  disabled={isBusy}
                  onClick={() => onDeclineInvite(selectedInvite.room_id)}
                >
                  <X size={ICON_SIZE.small} />
                  <span>{t("invite.decline")}</span>
                </button>
                <button
                  className="dialog-button is-primary"
                  type="button"
                  aria-label={t("invite.accept")}
                  disabled={isBusy}
                  onClick={() => onAcceptInvite(selectedInvite.room_id)}
                >
                  <Check size={ICON_SIZE.small} />
                  <span>{t("invite.accept")}</span>
                </button>
              </div>
            </>
          ) : (
            <div className="invite-empty-preview">
              <Bell size={ICON_SIZE.emptyState} />
              <span>{t("invite.noPending")}</span>
            </div>
          )}
        </section>
      </section>
    </main>
  );
}

export function SummaryTile({
  label,
  value,
  multiline = false
}: {
  label: string;
  value: string;
  /** Wrap and keep the value's line breaks instead of eliding one line. */
  multiline?: boolean;
}) {
  return (
    <div className={`settings-summary-tile${multiline ? " is-multiline" : ""}`}>
      <span>{label}</span>
      <strong className={multiline ? "settings-summary-tile-multiline" : undefined} dir="auto">
        {value}
      </strong>
    </div>
  );
}

export function TimelinePane({
  activeRoomName,
  sendingAccount = null,
  canEdit = true,
  readOnlyNotice = null,
  composerDocument,
  composerNotice = null,
  composerDraftKey,
  onDismissComposerAssistantDraft,
  composerMode,
  resolveComposerKeyAction,
  searchQuery,
  searchResults,
  showSearchResults,
  snapshot,
  timelineTransport,
  onRequestHistoryKeys,
  accountTabId,
  onCancelReply,
  onCancelScheduledSend,
  onAttachFiles,
  onClearUploadStaging,
  onUpdateStagedUploadCaption,
  onSelectStagedUploadOutput,
  onSendStagedAttachments,
  onLoadStagedUploadPreview,
  onRetryStagedUploadPreparation = () => undefined,
  onUseOriginalStagedUpload = () => undefined,
  onComposerDocumentChange,
  onComposerMathModeChange,
  onRecentEmojisChange = () => undefined,
  onMentionQueryChange,
  onOpenContextMenu,
  onOpenThread,
  onRedactMessage,
  onReply,
  onOpenMatrixTarget,
  onOpenReplyQuote,
  onOpenSenderProfile,
  onStartDirectMessage,
  onOpenSenderDeviceAdvisory,
  onRescheduleScheduledSend,
  onResultSelect,
  onScheduleSend,
  onSendText,
  onSetLocalUserAlias,
  onRequestAvatarThumbnail,
  onUnpinPinnedEvent: _onUnpinPinnedEvent,
  onOpenPinnedMessages = () => undefined,
  onOpenPeople,
  onOpenThreads,
  onToggleRoomInfo,
  onOpenRoomInfoSetting,
  onReturnToLive,
  onTimelineDiagnosticsChange,
  onTimelineDiagnosticLogEntry
}: {
  activeRoomName: string;
  sendingAccount?: ComposerSendingAccount | null;
  canEdit?: boolean;
  /**
   * #1748: the Rust-owned reason sending is closed, shown beside the composer.
   * #2086: it carries its own actions, so React passes the notice element.
   */
  readOnlyNotice?: ReactNode;
  composerDocument: ComposerDocument;
  composerDraftKey?: string;
  /** #1644: removes the assistant marker of the open room's draft. */
  onDismissComposerAssistantDraft?: () => void;
  composerMode: ComposerModeProp;
  resolveComposerKeyAction: ResolveComposerKeyAction;
  searchQuery: string;
  searchResults: SearchResult[];
  showSearchResults: boolean;
  snapshot: DesktopSnapshot;
  timelineTransport: TimelineTransport | null;
  onRequestHistoryKeys?: (roomId: string, forceAll?: boolean) => void;
  accountTabId?: string;
  onCancelReply: () => void;
  onCancelScheduledSend: (scheduledId: string) => void;
  onAttachFiles: (files: File[]) => void | Promise<void>;
  onClearUploadStaging: () => void | Promise<void>;
  onUpdateStagedUploadCaption: (stagedId: string, document: ComposerDocument) => void | Promise<void>;
  onSelectStagedUploadOutput: (
    stagedId: string,
    selection: StagedUploadOutputSelection
  ) => void | Promise<void>;
  onSendStagedAttachments: () => void | Promise<void>;
  onLoadStagedUploadPreview: (stagedId: string, variantId: string) => Promise<number[]>;
  onRetryStagedUploadPreparation?: (stagedId: string) => void | Promise<void>;
  onUseOriginalStagedUpload?: (stagedId: string) => void | Promise<void>;
  onComposerDocumentChange: (document: ComposerDocument) => void;
  onComposerMathModeChange: (enabled: boolean) => void | Promise<void>;
  onRecentEmojisChange?: (emojis: string[]) => void | Promise<void>;
  onMentionQueryChange?: (
    roomId: string,
    surface: MentionSurface,
    query: string | null
  ) => void;
  onOpenContextMenu: OpenContextMenu;
  onOpenThread: TimelineRowActionHandlers["onOpenThread"];
  onRedactMessage: (roomId: string, eventId: string) => void;
  onReply: TimelineRowActionHandlers["onReply"];
  onOpenMatrixTarget?: TimelineRowActionHandlers["onOpenMatrixTarget"];
  onOpenReplyQuote?: TimelineRowActionHandlers["onOpenReplyQuote"];
  onOpenSenderProfile?: TimelineRowActionHandlers["onOpenSenderProfile"];
  onStartDirectMessage?: (userId: string, displayLabel: string) => void;
  onOpenSenderDeviceAdvisory?: OpenSenderDeviceAdvisory;
  onRescheduleScheduledSend: (scheduledId: string, body: string, sendAtMs: number) => void;
  onResultSelect: (roomId: string, eventId: string) => void;
  onScheduleSend: (sendAtMs: number, document: ComposerDocument) => void;
  onSendText: (document: ComposerDocument) => void;
  /** Localized transient notice rendered above the main composer (#450). */
  composerNotice?: string | null;
  onSetLocalUserAlias: (userId: string, alias: string | null) => void;
  /** Core-owned visible avatar demand callback shared with sidebar/member surfaces. */
  onRequestAvatarThumbnail?: (mxcUri: string) => void | Promise<void | (() => void)>;
  /** Kept for fixture compatibility; pinned unpin actions live in the panel. */
  onUnpinPinnedEvent?: (roomId: string, eventId: string) => void;
  onOpenPinnedMessages?: () => void;
  onOpenPeople: () => void;
  onOpenThreads: () => void;
  onToggleRoomInfo: () => void;
  /**
   * #1327: the header access pill opens Room Info at the join-condition
   * property. A caller that cannot address a property falls back to the plain
   * Room Info toggle.
   */
  onOpenRoomInfoSetting?: () => void;
  onReturnToLive?: ReturnToLiveHandler;
  onTimelineDiagnosticsChange?: (diagnostics: TimelineDiagnostics) => void;
  onTimelineDiagnosticLogEntry?: (entry: TimelineDiagnosticLogEntry) => void;
}) {
  const timelineRoomId = snapshot.state.ui.timeline.room_id;
  const currentUserId = snapshot.state.domain.session.user_id ?? null;
  const activeRoom = timelineRoomId
    ? snapshot.state.domain.rooms.find((room) => room.room_id === timelineRoomId) ?? null
    : null;
  const threadUnreadCount = activeRoom?.thread_unread_count ?? 0;
  // #2218: when the open conversation is Low priority, its header Threads count
  // wears the same neutral tone as its sidebar row, and its description says the
  // count stays out of the aggregate totals. The fact is the Rust-projected
  // sidebar row of this room, so the two surfaces cannot disagree.
  const threadBadgeTone = roomUnreadBadgeTone(
    timelineRoomId ? sidebarRoomLowPriority(snapshot.sidebar, timelineRoomId) : false
  );
  const threadBadgeDescriptionId = useId();
  const threadBadgeDescription =
    threadBadgeTone === "lowPriority" && threadUnreadCount > 0
      ? t("room.lowPriorityThreadBreakdown", {
          threads: uiNumberFormat().format(threadUnreadCount)
        })
      : null;
  // #1166: the header shows the active room's own access condition, from the
  // same Rust projection the room list uses. #1327: a DM keeps its real rule, so
  // only the explanation is shortened, never the condition itself.
  const headerRoomAccess = timelineRoomId
    ? sidebarRoomAccess(snapshot.sidebar, timelineRoomId)
    : null;
  const headerAccess = headerRoomAccess
    ? roomAccessIndicator(
        headerRoomAccess.joinRule,
        headerRoomAccess.restricted,
        {
          spaceMembersRoute: headerRoomAccess.spaceMembersRoute,
          allowedRoomNames: headerRoomAccess.allowedRoomNames
        },
        activeRoom?.is_dm ?? false
      ) ?? ROOM_ACCESS_CHECKING
    : null;
  const liveLatestEventId = roomLatestDisplayEventId(activeRoom?.latest_event);
  const threadAttention = snapshot.state.domain.thread_attention;
  const trackingThreadAttention = threadAttention.kind === "tracking" ? threadAttention : null;
  const timelineThreadAttention = useMemo<TimelineThreadAttention | null>(() => {
    if (!timelineRoomId || !trackingThreadAttention || trackingThreadAttention.room_id !== timelineRoomId) {
      return null;
    }
    return {
      rootEventId: trackingThreadAttention.root_event_id,
      notificationCount: trackingThreadAttention.notification_count,
      highlightCount: trackingThreadAttention.highlight_count,
      liveEventMarkerCount: trackingThreadAttention.live_event_marker_count
    };
  }, [
    timelineRoomId,
    trackingThreadAttention?.room_id,
    trackingThreadAttention?.root_event_id,
    trackingThreadAttention?.notification_count,
    trackingThreadAttention?.highlight_count,
    trackingThreadAttention?.live_event_marker_count
  ]);
  // #161: when the main pane is anchored (jump-to-date landed on an event), it
  // renders the focused (event-centered) timeline instead of the live room
  // timeline; the right panel is not opened.
  const mainTimelineAnchorEventId =
    snapshot.state.ui.navigation.main_timeline_anchor?.event_id ?? null;
  // #1981: a reply-quote jump Core settled on a row of the live room timeline.
  const eventNavigation = snapshot.state.ui.navigation.event_navigation;
  const inPlaceEventId = eventNavigation.kind === "inPlace" ? eventNavigation.eventId : null;
  const inPlaceGeneration = eventNavigation.kind === "inPlace" ? eventNavigation.generation : null;
  const inPlaceTarget = useMemo(
    () =>
      inPlaceEventId !== null && inPlaceGeneration !== null && !mainTimelineAnchorEventId
        ? { eventId: inPlaceEventId, generation: inPlaceGeneration }
        : null,
    [inPlaceEventId, inPlaceGeneration, mainTimelineAnchorEventId]
  );
  const timelineKey = useMemo(() => {
    if (!currentUserId || !timelineRoomId) {
      return null;
    }
    if (mainTimelineAnchorEventId) {
      return focusedTimelineKey(currentUserId, timelineRoomId, mainTimelineAnchorEventId);
    }
    return roomTimelineKey(currentUserId, timelineRoomId);
  }, [currentUserId, timelineRoomId, mainTimelineAnchorEventId]);
  const composerModeForComposer = useMemo(
    () => composerMode,
    [
      composerMode.kind,
      composerMode.kind === "reply" ? composerMode.in_reply_to_event_id : null
    ]
  );
  const timelineStoreContext = useTimelineStoreContext();
  const composerReplyQuoteValue = useMemo(
    () =>
      composerMode.kind === "reply"
        ? composerReplyQuote(
            timelineStoreContext?.store,
            timelineKey,
            composerMode.in_reply_to_event_id
          )
        : null,
    [
      composerMode,
      timelineKey,
      timelineStoreContext?.store
    ]
  );
  const pinnedEvents = timelineRoomId
    ? snapshot.state.domain.room_interactions[timelineRoomId]?.pinned_events ?? EMPTY_PINNED_EVENTS
    : EMPTY_PINNED_EVENTS;
  const pinnedEventIds = useMemo(
    () => pinnedEvents.map((event) => event.event_id),
    [pinnedEvents]
  );
  const stagedUploads = snapshot.state.ui.timeline.staged_uploads ?? [];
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
  // Same guard as the staging panel's Send button: every item prepared and
  // none still recompressing (#500).
  const stagedUploadsReady = uploadStagingItemsAreSendable(stagedUploads);
  const mediaGallery = snapshot.state.ui.timeline.media_gallery ?? [];
  const mediaDownloads = snapshot.state.ui.timeline.media_downloads ?? {};
  const mediaGalleryPagination = snapshot.state.ui.timeline.media_gallery_pagination ?? "idle";
  const galleryImageEntries = useMemo(
    () => imageViewerEntriesFromGallery(mediaGallery),
    [mediaGallery]
  );
  // #1969: page the room media browser. Rust owns coalescing and the end; the
  // identity changes with the state, so a caller still at the end asks again.
  const loadOlderMedia = useMemo(
    () =>
      timelineTransport?.paginateMediaGallery && timelineRoomId && mediaGalleryPagination !== "reachedStart"
        ? () => {
            if (mediaGalleryPagination === "loading") {
              return;
            }
            void timelineTransport.paginateMediaGallery?.(timelineRoomId).catch(() => undefined);
          }
        : undefined,
    [mediaGalleryPagination, timelineRoomId, timelineTransport]
  );
  // #1971: only an idle pagination pages on its own. The viewer refires its
  // near-oldest effect whenever this callback's identity changes, so a failed
  // page has to wait for the Retry the gallery offers instead of retrying from
  // the viewer.
  const viewerLoadOlderMedia =
    mediaGalleryPagination === "idle" ? loadOlderMedia : undefined;
  const forwardDestinations = useAppStore(selectForwardDestinations);
  const mentionCandidates = useAppStore((state) =>
    selectMentionCandidates(state, timelineRoomId, "main")
  );
  const mentionCandidateTarget = snapshot.state.domain.mention_candidates.targets.find(
    (target) => target.room_id === timelineRoomId && target.surface === "main"
  );
  const mentionCandidatesLoading =
    mentionCandidateTarget?.completeness === "loading" ||
    mentionCandidateTarget?.completeness === "partial";
  const editMentionCandidates = useAppStore((state) =>
    selectMentionCandidates(state, timelineRoomId, "edit")
  );
  const editMentionCandidateTarget = snapshot.state.domain.mention_candidates.targets.find(
    (target) => target.room_id === timelineRoomId && target.surface === "edit"
  );
  const editMentionCandidatesLoading =
    editMentionCandidateTarget?.completeness === "loading" ||
    editMentionCandidateTarget?.completeness === "partial";
  const resolveComposerKeyActionStable = useStableEvent(resolveComposerKeyAction);
  const onCancelReplyStable = useStableEvent(onCancelReply);
  const onDismissComposerAssistantDraftStable = useStableEvent(() =>
    onDismissComposerAssistantDraft?.()
  );
  const onCancelScheduledSendStable = useStableEvent(onCancelScheduledSend);
  const onAttachFilesStable = useStableEvent(onAttachFiles);
  const onClearUploadStagingStable = useStableEvent(onClearUploadStaging);
  const onUpdateStagedUploadCaptionStable = useStableEvent(onUpdateStagedUploadCaption);
  const onSelectStagedUploadOutputStable = useStableEvent(onSelectStagedUploadOutput);
  const onSendStagedAttachmentsStable = useStableEvent(onSendStagedAttachments);
  const onLoadStagedUploadPreviewStable = useStableEvent(onLoadStagedUploadPreview);
  const onRetryStagedUploadPreparationStable = useStableEvent(onRetryStagedUploadPreparation);
  const onUseOriginalStagedUploadStable = useStableEvent(onUseOriginalStagedUpload);
  const onComposerDocumentChangeStable = useStableEvent(onComposerDocumentChange);
  const onComposerMathModeChangeStable = useStableEvent(onComposerMathModeChange);
  const onRecentEmojisChangeStable = useStableEvent(onRecentEmojisChange);
  const onMentionQueryChangeStable = useStableEvent(
    (roomId: string, surface: MentionSurface, query: string | null) => {
      onMentionQueryChange?.(roomId, surface, query);
    }
  );
  const onComposerMentionQueryChangeStable = useStableEvent((query: string | null) => {
    if (timelineRoomId) {
      onMentionQueryChangeStable(timelineRoomId, "main", query);
    }
  });
  const onOpenContextMenuStable = useStableEvent(onOpenContextMenu);
  const onOpenThreadStable = useStableEvent(onOpenThread);
  const onRedactMessageStable = useStableEvent(onRedactMessage);
  useEffect(() => {
    const quote = composerReplyQuoteValue;
    if (
      !quote ||
      !timelineTransport ||
      !timelineRoomId ||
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
      .requestReplyQuoteThumbnail?.(timelineRoomId, quote.event_id, timelineKey ?? undefined)
      .catch(() => undefined);
  }, [
    composerReplyQuoteValue,
    snapshot.state.ui.timeline.reply_quote_thumbnails,
    timelineKey,
    timelineRoomId,
    timelineTransport
  ]);
  const onReplyStable = useStableEvent(onReply);
  const onOpenMatrixTargetStable = useStableEvent(
    // A pane without in-app navigation must leave matrix.to links external,
    // so absence stays absent rather than becoming a click-swallowing no-op.
    onOpenMatrixTarget ?? (() => undefined)
  );
  const onOpenReplyQuoteStable = useStableEvent(
    onOpenReplyQuote ?? (() => undefined)
  );
  const onOpenSenderProfileStable = useStableEvent(
    onOpenSenderProfile ?? (() => undefined)
  );
  const onOpenSenderDeviceAdvisoryStable = useStableEvent(
    onOpenSenderDeviceAdvisory ?? (() => undefined)
  );
  const onStartDirectMessageStable = useStableEvent(
    onStartDirectMessage ?? (() => undefined)
  );
  const onRescheduleScheduledSendStable = useStableEvent(onRescheduleScheduledSend);
  const onResultSelectStable = useStableEvent(onResultSelect);
  const onScheduleSendStable = useStableEvent(onScheduleSend);
  const onSendTextStable = useStableEvent(onSendText);
  const onSetLocalUserAliasStable = useStableEvent(onSetLocalUserAlias);
  const onOpenPeopleStable = useStableEvent(onOpenPeople);
  const onOpenThreadsStable = useStableEvent(onOpenThreads);
  const onToggleRoomInfoStable = useStableEvent(onToggleRoomInfo);
  const onOpenRoomInfoSettingStable = useStableEvent(
    onOpenRoomInfoSetting ?? onToggleRoomInfo
  );
  const onTimelineDiagnosticsChangeStable = useStableEvent(
    (diagnostics: TimelineDiagnostics) => onTimelineDiagnosticsChange?.(diagnostics)
  );
  const onTimelineDiagnosticLogEntryStable = useStableEvent(
    (entry: TimelineDiagnosticLogEntry) => onTimelineDiagnosticLogEntry?.(entry)
  );
  const [galleryOpen, setGalleryOpen] = useState(false);
  // #1969: an image is tracked by event id against the live image sequence,
  // so older images the media browser adds extend navigation while it is open.
  const [viewer, setViewer] = useState<{
    eventId: string;
    single: MediaViewerEntry;
  } | null>(null);
  const viewerInSequence = viewer
    ? galleryImageEntries.some((entry) => entry.eventId === viewer.eventId)
    : false;
  const viewerEntries = viewer
    ? viewerInSequence
      ? galleryImageEntries
      : [viewer.single]
    : [];
  const viewerIndex = viewer
    ? Math.max(
        0,
        viewerEntries.findIndex((entry) => entry.eventId === viewer.eventId)
      )
    : 0;
  const jumpToLatestRef = useRef<(() => void) | null>(null);
  const registerJumpToLatest = useCallback((handler: (() => void) | null) => {
    jumpToLatestRef.current = handler;
  }, []);

  return (
    <main className="main-pane" aria-label={t("timeline.conversation")}>
      <header className="channel-header">
        <div className="channel-title">
          <EntityAvatar
            avatar={activeRoom?.avatar ?? null}
            className="channel-avatar is-room"
            colorSeed={activeRoom?.room_id ?? activeRoomName}
            fallback={avatarInitial(activeRoomName)}
          />
          <span className="channel-name" dir="auto">{activeRoomName}</span>
          {/* #1327: two independent status pills after the name, on the one
              existing header row. Encryption comes from `is_encrypted`, the
              access condition from the confirmed join rule; neither is derived
              from DM status, directory visibility, history or Space privacy.
              In a narrow pane only the pill text is hidden; the icons and their
              accessible descriptions stay. */}
          {activeRoom ? (
            <Tooltip
              label={t(
                activeRoom.is_encrypted
                  ? "room.encryptedDescription"
                  : "room.notEncryptedDescription"
              )}
              // A room switch dismisses the popup rather than rewriting it.
              resetKey={activeRoom.room_id}
            >
              {(triggerProps) => (
                <span
                  className="channel-status-pill channel-encryption-pill"
                  data-room-encryption={activeRoom.is_encrypted ? "encrypted" : "plaintext"}
                  role="img"
                  tabIndex={0}
                  aria-label={t(
                    activeRoom.is_encrypted ? "room.statusEncrypted" : "room.statusNotEncrypted"
                  )}
                  {...triggerProps}
                >
                  {activeRoom.is_encrypted ? (
                    <LockKeyhole size={ICON_SIZE.small} aria-hidden="true" />
                  ) : (
                    <LockOpen size={ICON_SIZE.small} aria-hidden="true" />
                  )}
                  <span className="channel-status-pill-text">
                    {t(
                      activeRoom.is_encrypted ? "room.statusEncrypted" : "room.statusNotEncrypted"
                    )}
                  </span>
                </span>
              )}
            </Tooltip>
          ) : null}
          {headerAccess ? (
            <Tooltip
              label={roomAccessTooltipLabel(
                headerAccess.descriptionMessageId,
                headerAccess.descriptionAllowedRoomNames,
                headerAccess.descriptionSpaceName
              )}
              resetKey={activeRoom?.room_id ?? null}
            >
              {(triggerProps) => (
                // The pill stays a button: the popup is explanatory and
                // activation opens the join-rule property in Room Info.
                <button
                  className="channel-status-pill channel-access-pill"
                  type="button"
                  data-room-access={headerAccess.glyph}
                  aria-label={t("room.statusShowSetting", {
                    status: t(headerAccess.labelMessageId)
                  })}
                  onClick={onOpenRoomInfoSettingStable}
                  {...triggerProps}
                >
                  <RoomAccessGlyphIcon glyph={headerAccess.glyph} size={ICON_SIZE.small} />
                  <span className="channel-status-pill-text">
                    {t(headerAccess.labelMessageId)}
                  </span>
                </button>
              )}
            </Tooltip>
          ) : null}
        </div>
        <div className="channel-actions">
          <nav className="timeline-header-navigation" aria-label={t("timeline.navigation")}>
            <Tooltip label={t("timeline.latest")} placement="below" align="end">
              {(tooltipProps) => (
                <button
                  className="icon-button timeline-control"
                  type="button"
                  aria-label={t("timeline.latest")}
                  onClick={() => {
                    if (mainTimelineAnchorEventId && onReturnToLive) {
                      invokeReturnToLiveSafely(onReturnToLive);
                      return;
                    }
                    jumpToLatestRef.current?.();
                  }}
                  {...tooltipProps}
                >
                  <ArrowDown size={ICON_SIZE.control} aria-hidden="true" />
                </button>
              )}
            </Tooltip>
          </nav>
          <Tooltip label={t("panel.people")} placement="below" align="end">
            {(tooltipProps) => (
              <button
                className="icon-button"
                type="button"
                aria-label={t("panel.people")}
                onClick={onOpenPeopleStable}
                {...tooltipProps}
              >
                <Users size={ICON_SIZE.panel} />
              </button>
            )}
          </Tooltip>
          <Tooltip label={t("mediaGallery.open")} placement="below" align="end">
            {(tooltipProps) => (
              <button
                className="icon-button"
                type="button"
                aria-label={t("mediaGallery.open")}
                onClick={() => setGalleryOpen((open) => !open)}
                {...tooltipProps}
              >
                <ImageIcon size={ICON_SIZE.panel} />
              </button>
            )}
          </Tooltip>
          {/* #330: the only entry point to this room's threads, so it is always
              offered. The counts render as badges when non-zero. */}
          <Tooltip label={t("workspace.threads")} placement="below" align="end">
            {(tooltipProps) => {
              // #2218: the open bubble's description and the low-priority
              // exclusion sentence coexist, so neither one silences the other.
              const { "aria-describedby": tooltipDescribedBy, ...buttonProps } = tooltipProps;
              const describedBy = [threadBadgeDescription ? threadBadgeDescriptionId : null, tooltipDescribedBy]
                .filter(Boolean)
                .join(" ");
              return (
                <button
                  className="icon-button"
                  type="button"
                  data-count={threadUnreadCount > 0 ? (threadUnreadCount > 99 ? "99+" : uiNumberFormat().format(threadUnreadCount)) : undefined}
                  data-badge-tone={threadBadgeTone}
                  aria-describedby={describedBy || undefined}
                  aria-label={threadUnreadCount > 0
                    ? `${t("workspace.threads")} · ${t("timeline.threadNotificationCount", { count: uiNumberFormat().format(threadUnreadCount) })}`
                    : t("workspace.threads")}
                  onClick={onOpenThreadsStable}
                  {...buttonProps}
                >
                  <MessageCircle size={ICON_SIZE.panel} />
                  {threadBadgeDescription ? (
                    <span className="sr-only" id={threadBadgeDescriptionId}>
                      {threadBadgeDescription}
                    </span>
                  ) : null}
                </button>
              );
            }}
          </Tooltip>
          <Tooltip label={t("room.roomInfo")} placement="below" align="end">
            {(tooltipProps) => (
              <button
                className="icon-button"
                type="button"
                aria-label={t("room.roomInfo")}
                onClick={onToggleRoomInfoStable}
                {...tooltipProps}
              >
                <MoreHorizontal size={ICON_SIZE.panel} />
              </button>
            )}
          </Tooltip>
        </div>
      </header>
      {galleryOpen ? (
        <RoomMediaGallery
          items={mediaGallery}
          mediaDownloads={mediaDownloads}
          pagination={mediaGalleryPagination}
          onLoadOlder={loadOlderMedia}
          onOpenItem={(index) => {
            const opened = mediaGallery[index];
            if (!opened) {
              return;
            }
            // #1810: an image opens in the room's image sequence; a file or
            // video opens alone, because the image viewer never walks past it.
            setViewer({
              eventId: opened.event_id,
              single: mediaViewerEntryFromGallery(opened)
            });
          }}
        />
      ) : null}
      <section className="timeline-scroll">
        {timelineRoomId && pinnedEvents.length > 0 ? (
          <PinnedMessagesEntry count={pinnedEvents.length} onOpen={onOpenPinnedMessages} />
        ) : null}
        {showSearchResults ? (
          <SearchResults
            query={searchQuery}
            results={searchResults}
            rooms={snapshot.state.domain.rooms}
            onResultSelect={onResultSelectStable}
          />
        ) : null}
        <div className="message-list">
          {timelineTransport && timelineRoomId && currentUserId ? (
            // Production path: render from the event-driven timeline store
            // (CoreEvent diffs), never from AppState timeline fields.
            <TimelineView
              touchpadScrollResampling={touchpadScrollResamplingEnabled(snapshot.state.domain.locale_profile?.platform, navigator.userAgent)}
              key={
                mainTimelineAnchorEventId
                  ? `anchored:${timelineRoomId}:${mainTimelineAnchorEventId}`
                  : timelineRoomId
              }
              canWrite={canEdit}
              roomId={timelineRoomId}
              onRequestHistoryKeys={onRequestHistoryKeys}
              historyKeyRecovery={snapshot.state.domain.room_management.history_keys?.[timelineRoomId]}
              timelineKey={timelineKey!}
              accountTabId={accountTabId}
              isAnchored={Boolean(mainTimelineAnchorEventId)}
              inPlaceTarget={inPlaceTarget}
              onReturnToLive={onReturnToLive}
              liveLatestEventId={liveLatestEventId}
              transport={timelineTransport}
              onReply={onReplyStable}
              onOpenMatrixTarget={onOpenMatrixTarget ? onOpenMatrixTargetStable : undefined}
              onOpenReplyQuote={
                onOpenReplyQuote ? onOpenReplyQuoteStable : undefined
              }
              onOpenSenderProfile={
                onOpenSenderProfile ? onOpenSenderProfileStable : undefined
              }
              onStartDirectMessage={
                onStartDirectMessage ? onStartDirectMessageStable : undefined
              }
              senderDeviceAdvisoryUserIds={
                snapshot.state.domain.sender_device_advisories.rooms[timelineRoomId]
              }
              onOpenSenderDeviceAdvisory={
                onOpenSenderDeviceAdvisory ? onOpenSenderDeviceAdvisoryStable : undefined
              }
              onOpenThread={onOpenThreadStable}
              resolveComposerKeyAction={resolveComposerKeyActionStable}
              liveSignals={snapshot.state.domain.live_signals}
              profileUsers={snapshot.state.domain.profile.users}
              ownAvatar={snapshot.state.domain.profile.own.avatar}
              pinnedEventIds={pinnedEventIds}
              forwardDestinations={forwardDestinations}
              onSetLocalUserAlias={onSetLocalUserAliasStable}
              onOpenContextMenu={onOpenContextMenuStable}
              currentUserId={currentUserId}
              ignoredUserIds={snapshot.state.domain.profile.ignored_user_ids}
              codeBlockWrap={snapshot.state.domain.settings.values.display.code_block_wrap}
              recentEmojis={snapshot.state.domain.settings.values.composer.recent_emojis}
              onRecentEmojisChange={onRecentEmojisChangeStable}
              mathModeEnabled={snapshot.state.domain.settings.values.composer.math_mode}
              onMathModeChange={onComposerMathModeChangeStable}
              searchHighlightsByEventId={searchHighlightsByEventId}
              mediaDownloads={mediaDownloads}
              mediaGallery={mediaGallery}
              onLoadOlderMedia={viewerLoadOlderMedia}
              replyQuoteThumbnails={
                snapshot.state.ui.timeline.reply_quote_thumbnails ?? {}
              }
              editMentionCandidates={editMentionCandidates}
              editMentionCandidatesLoading={editMentionCandidatesLoading}
              onMentionQueryChange={onMentionQueryChangeStable}
              onRequestAvatarThumbnail={onRequestAvatarThumbnail}
              continuity={snapshot.state.ui.timeline.continuity ?? { kind: "unknown" }}
              density={snapshot.state.domain.settings.values.appearance.density}
              roomScrollAnchor={
                mainTimelineAnchorEventId
                  ? null
                  : (snapshot.state.ui.navigation.room_scroll_anchors?.[timelineRoomId] ?? null)
              }
              onDiagnosticsChange={onTimelineDiagnosticsChangeStable}
              onDiagnosticLogEntry={onTimelineDiagnosticLogEntryStable}
              onRegisterJumpToLatest={registerJumpToLatest}
              threadAttention={timelineThreadAttention}
            />
          ) : (
            // Browser fixture preview only (no Tauri runtime).
            <div className="message-fixture-list">
              {snapshot.timeline.map((message) => (
                <MessageArticle
                  key={message.event_id}
                  message={message}
                  highlights={
                    searchHighlightsByEventId[message.event_id]?.snippet === message.body
                      ? searchHighlightsByEventId[message.event_id]?.ranges ?? []
                      : []
                  }
                  currentUserId={currentUserId}
                  onOpenContextMenu={onOpenContextMenuStable}
                  onOpenThread={onOpenThreadStable}
                  onRedactMessage={onRedactMessageStable}
                  profileUsers={snapshot.state.domain.profile.users}
                  isIgnored={snapshot.state.domain.profile.ignored_user_ids.includes(message.sender)}
                />
              ))}
            </div>
          )}
        </div>
      </section>
      <ScheduledMessagesList
        items={snapshot.state.ui.timeline.scheduled_sends}
        onCancel={onCancelScheduledSendStable}
        onReschedule={onRescheduleScheduledSendStable}
        canEdit={canEdit}
        mathModeEnabled={snapshot.state.domain.settings.values.composer.math_mode}
        onMathModeChange={onComposerMathModeChangeStable}
      />
      {stagedUploads.length > 0 ? (
        <UploadStagingDialog
          items={stagedUploads}
          onAttachFiles={onAttachFilesStable}
          onClear={onClearUploadStagingStable}
          onUpdateCaption={onUpdateStagedUploadCaptionStable}
          onSelectOutput={onSelectStagedUploadOutputStable}
          onSendAttachments={onSendStagedAttachmentsStable}
          onRetryPreparation={onRetryStagedUploadPreparationStable}
          onUseOriginal={onUseOriginalStagedUploadStable}
          loadPreview={onLoadStagedUploadPreviewStable}
          surface="main"
          canEdit={canEdit}
          resolveComposerKeyAction={resolveComposerKeyActionStable}
          mentionCandidates={mentionCandidates}
          mentionCandidatesLoading={mentionCandidatesLoading}
          onMentionQueryChange={onComposerMentionQueryChangeStable}
          mathModeEnabled={snapshot.state.domain.settings.values.composer.math_mode}
          recentEmojis={snapshot.state.domain.settings.values.composer.recent_emojis}
          onMathModeChange={onComposerMathModeChangeStable}
          onRecentEmojisChange={onRecentEmojisChangeStable}
          roomName={activeRoomName}
        />
      ) : null}
      {/* The notice element owns its own live region and actions. */}
      {readOnlyNotice}
      <Composer
        sendingAccount={sendingAccount}
        canEdit={canEdit}
        composerMode={composerModeForComposer}
        preferSendOnForwardTab
        hasStagedUploads={stagedUploads.length > 0}
        stagedUploadsReady={stagedUploadsReady}
        onSendStagedUploads={onSendStagedAttachmentsStable}
        isSending={Boolean(snapshot.state.ui.timeline.composer.pending_transaction_id)}
        mathModeEnabled={snapshot.state.domain.settings.values.composer.math_mode}
        recentEmojis={snapshot.state.domain.settings.values.composer.recent_emojis}
        onRecentEmojisChange={onRecentEmojisChangeStable}
        mentionCandidates={mentionCandidates}
        mentionCandidatesLoading={mentionCandidatesLoading}
        resolveComposerKeyAction={resolveComposerKeyActionStable}
        document={composerDocument}
        notice={composerNotice}
        scheduledSendCount={snapshot.state.ui.timeline.scheduled_sends.length}
        scheduledSendPersistenceFailed={hasScheduledSendPersistenceFailure(
          snapshot.state.ui.errors
        )}
        draftKey={composerDraftKey ?? timelineRoomId ?? "no-room"}
        assistantDraft={snapshot.state.ui.timeline.composer.assistant_draft ?? null}
        onDismissAssistantDraft={onDismissComposerAssistantDraftStable}
        roomName={activeRoomName}
        onCancelReply={onCancelReplyStable}
        replyQuote={composerReplyQuoteValue}
        replyQuoteThumbnail={
          composerReplyQuoteValue
            ? snapshot.state.ui.timeline.reply_quote_thumbnails?.[
                composerReplyQuoteValue.event_id
              ]
            : undefined
        }
        onAttachFiles={onAttachFilesStable}
        onDocumentChange={onComposerDocumentChangeStable}
        onMathModeChange={onComposerMathModeChangeStable}
        onMentionQueryChange={onComposerMentionQueryChangeStable}
        onScheduleSend={onScheduleSendStable}
        onSend={onSendTextStable}
        onDiagnosticLogEntry={onTimelineDiagnosticLogEntryStable}
      />
      {viewer ? (
        <MediaViewer
          index={viewerIndex}
          items={viewerEntries}
          mediaDownloads={mediaDownloads}
          onClose={() => setViewer(null)}
          onSelectIndex={(next) => {
            const entry = viewerEntries[next];
            if (entry) {
              setViewer({ eventId: entry.eventId, single: entry });
            }
          }}
          onNearOldest={viewerInSequence ? viewerLoadOlderMedia : undefined}
          onRequestDownload={
            timelineTransport && timelineRoomId
              ? (eventId) => {
                  void timelineTransport
                    .downloadMedia(timelineRoomId, eventId, timelineKey ?? undefined)
                    .catch(() => undefined);
                }
              : undefined
          }
        />
      ) : null}
    </main>
  );
}
