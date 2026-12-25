/**
 * TypeScript types for CoreEvent and AppStateSnapshot IPC payloads.
 *
 * These are the EXACT serialised forms of the Rust CoreEvent payloads as
 * emitted on `koushi-desktop://event` (see `serialize_core_event` in
 * apps/desktop/src-tauri/src/lib.rs). Serde enums are externally tagged:
 * struct variants serialise as `{"Variant":{..}}`, unit variants as
 * `"Variant"`, and newtype wrappers (AccountKey, TimelineGeneration,
 * TimelineBatchId) collapse to their inner value.
 *
 * The wire format is pinned by the Rust contract test
 * `core_event_wire_format_matches_checked_in_contract_artifact` in src-tauri
 * lib.rs. That test compares representative serialized payloads with
 * coreEvents.generated.json, so Rust/TypeScript drift fails locally.
 *
 * Security: message bodies flow in Timeline events. These are visible
 * content (not secrets). Passwords, access tokens, and store keys NEVER
 * appear in any CoreEvent. Do not add debug logging of these payloads in
 * release builds.
 *
 * References:
 *   docs/architecture/overview.md — "Async rule 4" (timeline as diffs),
 *     "Timeline Viewport And Scrollback", "Webview threat model"
 *   docs/superpowers/specs/2026-06-12-headless-core-runtime-design.md
 *     — "Public Runtime API" (CoreEvent enum, TimelineEvent, etc.)
 */

import type {
  AppDomainState,
  AppUiState,
  GifProviderKind,
  AttachmentResult,
  LiveEventReceiptSummary,
  UserProfile,
  ComposerDocument,
  DesktopSnapshot,
  InvitePreview,
  RoomInteractionState,
  RoomLiveSignalMetadata,
  RoomLiveSignals,
  RoomNotificationSettings,
  RoomSummary,
  SearchCrawlerFailureKind,
  SearchCrawlerLastActive,
  SearchCrawlerRoomState,
  SidebarModel,
  SpaceSummary,
  SpaceMemberRoleUpdateOutcome,
  ThreadSnapshot,
  ThreadsListItem,
  TimelineMessage
} from "./types";
import type { LinkPreview } from "./linkPreview";

// ---------------------------------------------------------------------------
// Identity types
// ---------------------------------------------------------------------------

export interface RequestId {
  /** RuntimeConnectionId is a newtype over u64 → plain number on the wire. */
  connection_id: number;
  sequence: number;
}

export interface TimelineKey {
  /** AccountKey is a newtype over String → plain string on the wire. */
  account_key: string;
  kind: TimelineKind;
}

export type TimelineKind =
  | { Room: { room_id: string } }
  | { Thread: { room_id: string; root_event_id: string } }
  | { Focused: { room_id: string; event_id: string } };

export interface ReceiptSourceRef {
  key: TimelineKey;
  /** Scoped view identities use decimal strings, unlike legacy timeline events. */
  projection_request_id: { connection_id: string; sequence: string };
  generation: string;
  event_id: string;
}

export interface ReaderAvatarObservation {
  installed_revision: string;
  sequence: string;
  visible_user_ids: string[];
  prefetch_user_ids: string[];
}

export interface ReaderWindowRequest {
  installed_revision: string;
  sequence: string;
  target: { kind: "index"; start: string } | { kind: "anchor"; user_id: string };
  limit: number;
}

export interface ReaderRow {
  user_id: string;
  display_label: string;
  original_display_label: string;
  initials: string;
  timestamp: { unix_ms: string; locale: "en" | "ja" | "zh-Hans" | "zh-Hant" | "ko" } | null;
  /** Rust wire shape carries only thumbnail state; MXC demand identity stays private. */
  avatar: AvatarThumbnailState | null;
}

export interface ReaderWindow {
  source: ReceiptSourceRef;
  total_count: number;
  start: number;
  rows: ReaderRow[];
  window_sequence: string;
  source_revision: string;
  dependency_revision: string;
  resolved_anchor: { kind: "notRequested" } | { kind: "user"; user_id: string };
}

export type ViewModel =
  | { kind: "timelineReceipts"; source: unknown; summaries: unknown[] }
  | { kind: "readerLoading"; source: ReceiptSourceRef }
  | ({ kind: "readerReady" } & ReaderWindow);

export type ViewDelivery =
  | { kind: "model"; scope: string; revision: string; model: ViewModel }
  | { kind: "retired"; scope: string; reason: string };

export type PaginationDirection = "Backward" | "Forward";

export type PaginationState =
  | "Idle"
  | "Paginating"
  | "EndReached"
  | { Failed: { kind: TimelineFailureKind } };

export type TimelineFailureKind =
  | "InvalidDirection"
  | "NotSubscribed"
  | "InvalidReactionTarget"
  | "InvalidReactionState"
  | "InvalidPollInput"
  | "InvalidPollTarget"
  | "PollAlreadyEnded"
  | "InvalidSendTarget"
  | "InvalidSendState"
  | "SecureBackupRequired"
  | "UnsupportedSlashCommand"
  | "Forbidden"
  | "NotFound"
  | "Network"
  | "Timeout"
  | "TooLarge"
  | "Sdk"
  | "QueueOverflow";

export type ReadStateFailureKind =
  | "timeout"
  | "transport"
  | "rate_limited"
  | "authentication"
  | "server"
  | "capacity"
  | "sdk";

export type TimelineReadStateSync =
  | "synced"
  | "pending"
  | { failed: { kind: ReadStateFailureKind } }
  | "notRequested";

export type TimelineResyncReason =
  | "QueueOverflow"
  | "SubscriptionRestarted"
  | "GapSettlementTimeout";

// ---------------------------------------------------------------------------
// Timeline items (stable identity contract; Viewport/Scrollback)
// ---------------------------------------------------------------------------

export type TimelineItemId =
  | { Event: { event_id: string } }
  | { Transaction: { transaction_id: string } }
  | { Synthetic: { synthetic_id: string } };

export interface ReactionGroup {
  key: string;
  count: number;
  reacted_by_me: boolean;
  my_reaction_event_id: string | null;
  sender_preview: ReactionSender[];
}

export interface ReactionSender {
  user_id: string;
  display_label: string | null;
}

export type TimelineMediaKind = "Image" | "Sticker" | "File" | "Audio" | "Video";

export interface TimelineMediaSource {
  mxc_uri: string;
  encrypted: boolean;
  encryption_version: string | null;
}

export interface TimelineMediaThumbnail {
  source: TimelineMediaSource;
  mimetype: string | null;
  size: number | null;
  width: number | null;
  height: number | null;
}

export interface MarkdownDocumentVersion {
  version: number;
  previous_event_id?: string | null;
}

export interface TimelineMedia {
  source_revision?: number;
  kind: TimelineMediaKind;
  filename: string;
  source: TimelineMediaSource;
  mimetype: string | null;
  size: number | null;
  width: number | null;
  height: number | null;
  thumbnail: TimelineMediaThumbnail | null;
  document_version?: MarkdownDocumentVersion | null;
}

export type { LinkPreview, LinkPreviewImage, LinkPreviewState } from "./linkPreview";

export type TimelineSendFailureReason = "recoverable" | "unrecoverable";

export type TimelineSendState =
  | { kind: "sending" }
  | { kind: "notSent"; reason: TimelineSendFailureReason }
  | { kind: "cancelled" }
  | { kind: "sent" };

export interface TimelineMessageActions {
  can_copy: boolean;
  can_forward: boolean;
  can_reply: boolean;
  /** #1704: Rust-owned Pin eligibility; Unpin does not depend on it. */
  can_pin: boolean;
  can_permalink: boolean;
  can_view_source: boolean;
  permalink?: string | null;
  editable_document?: ComposerDocument | null;
}

export type TimelineMegolmSessionReason =
  | "initial"
  | "expiredTime"
  | "expiredMessageCount"
  | "membershipOrDeviceChange"
  | "encryptionSettingsChanged"
  | "explicitDiscard"
  | "fullMemberListReload"
  | "roomSubscription"
  | "limitedSyncResponse"
  | "keyShareFailure"
  | "storeMissing"
  | "invalidated"
  | "unknown"
  | "notRetained";

export interface TimelineMessageSource {
  event_id: string;
  sender: string | null;
  timestamp_ms: number | null;
  body: string | null;
  in_reply_to_event_id: string | null;
  thread_root: string | null;
  is_redacted: boolean;
  is_edited: boolean;
  has_media: boolean;
  megolm_session_fingerprint?: string | null;
  megolm_message_index?: number | null;
  megolm_session_rotation_reason?: TimelineMegolmSessionReason | null;
  original_json?: unknown | null;
}

export interface TimelineCodeBlock {
  language: string | null;
  body: string;
}

export interface TimelineFormattedBody {
  html: string;
  plain_text: string;
  code_blocks: TimelineCodeBlock[];
}

export type TimelineMessageKind = "text" | "emote" | "notice";

export interface TimelineSpoilerSpan {
  start_utf16: number;
  end_utf16: number;
  reason?: string | null;
}

export interface TimelineLinkRange {
  url: string;
  start_utf16: number;
  end_utf16: number;
}

/**
 * #2341: mirror of `koushi_protocol::event::ComposerPreview`, a composer draft
 * as the timeline will draw it once sent. The `message` fields are the sent
 * message's own body-rendering fields.
 */
export type ComposerPreview =
  | { kind: "empty" }
  | { kind: "notPreviewable" }
  | {
      kind: "message";
      body: string | null;
      message_kind: TimelineMessageKind;
      sender_label: string | null;
      spoiler_spans: TimelineSpoilerSpan[];
      formatted: TimelineFormattedBody | null;
      link_ranges: TimelineLinkRange[];
      mentioned_user_ids: string[];
      mentions_room: boolean;
    };

export type TimelineNoticeI18nKey =
  | "timeline.notice.roomCreate"
  | "timeline.notice.roomPowerLevels"
  | "timeline.notice.roomGuestAccess"
  | "timeline.notice.roomEncryption"
  | "timeline.notice.spaceParent"
  | "timeline.notice.roomJoinRules"
  | "timeline.notice.roomHistoryVisibility"
  | "timeline.notice.roomPinnedEvents"
  | "timeline.notice.roomPinnedEventPinned"
  | "timeline.notice.roomPinnedEventUnpinned"
  | "timeline.notice.profileDisplayNameChanged"
  | "timeline.notice.profileAvatarChanged"
  | "timeline.notice.profileDisplayNameAndAvatarChanged"
  | "timeline.notice.profileUpdated"
  | "timeline.notice.roomNameSet"
  | "timeline.notice.roomNameChanged"
  | "timeline.notice.roomNameRemoved"
  | "timeline.notice.roomNameChangedGeneric"
  | "timeline.notice.roomTopicSet"
  | "timeline.notice.roomTopicChanged"
  | "timeline.notice.roomTopicRemoved"
  | "timeline.notice.roomAvatarChanged"
  | "timeline.notice.roomAvatarRemoved"
  | "timeline.notice.roomThirdPartyInvite"
  | "timeline.notice.roomUpgraded"
  | "timeline.notice.malformedEvent"
  | "timeline.notice.unsupportedMessage"
  | "timeline.notice.unableToDecrypt"
  | "timeline.notice.poll"
  | "timeline.notice.liveLocation"
  | "timeline.notice.call";

export interface TimelineNoticeI18n {
  value?: string | null;
  replacement_room_id?: string | null;
  key: TimelineNoticeI18nKey;
  old_name?: string | null;
  new_name?: string | null;
}

export type PollKind = "disclosed" | "undisclosed";

export interface PollOptionProjection {
  id: string;
  text: string;
  voteCount?: number | null;
  votedByMe: boolean;
  isWinner: boolean;
}

export interface TimelinePoll {
  question: string;
  kind: PollKind;
  maxSelections: number;
  options: PollOptionProjection[];
  ownVoteOptionIds: string[];
  /** Rust-owned unconfirmed selection (#2519); held by the core mutation lane, absent on projected items. */
  pendingOptionIds?: string[];
  totalVotes?: number | null;
  resultsVisible: boolean;
  isEnded: boolean;
  endedAtMs?: number | null;
  hasBeenEdited: boolean;
  canVote: boolean;
  canEnd: boolean;
}

export interface TimelineItem {
  id: TimelineItemId;
  sender: string | null;
  sender_label?: string | null;
  sender_avatar?: AvatarImage | null;
  body: string | null;
  notice_i18n?: TimelineNoticeI18n | null;
  message_kind?: TimelineMessageKind;
  spoiler_spans?: TimelineSpoilerSpan[];
  timestamp_ms: number | null;
  in_reply_to_event_id: string | null;
  formatted?: TimelineFormattedBody | null;
  reply_quote?: ReplyQuote | null;
  thread_root: string | null;
  thread_summary: ThreadSummaryDto | null;
  media?: TimelineMedia | null;
  poll?: TimelinePoll | null;
  link_previews?: LinkPreview[];
  /** Provider-allowlisted remote GIF URLs projected by Rust (#2202). */
  remote_gifs?: TimelineRemoteGif[];
  link_ranges?: TimelineLinkRange[];
  /** User ids this message's `m.mentions` named (#874). Absent when none. */
  mentioned_user_ids?: string[];
  /** The message's `m.mentions.room` flag (#1123). Absent when not set. */
  mentions_room?: boolean;
  reactions: ReactionGroup[];
  can_react: boolean;
  is_redacted: boolean;
  is_hidden: boolean;
  can_redact: boolean;
  is_edited: boolean;
  can_edit: boolean;
  actions?: TimelineMessageActions;
  send_state?: TimelineSendState | null;
  unable_to_decrypt?: TimelineUnableToDecrypt | null;
  request_state?: RoomKeyRequestStateDto | null;
  display_metadata?: TimelineDisplayMetadata | null;
}

export interface TimelineRemoteGif {
  url: string;
  provider: GifProviderKind;
  standalone: boolean;
}

export interface RoomKeyRequestStateDto {
  stage: RoomKeyRequestStage;
  withheldCode: RoomKeyRequestWithheldCode | null;
}

export type RoomKeyRequestStage =
  | "sent"
  | "automatic"
  | "still_waiting"
  | "withheld"
  | "decryption_recovered"
  | "send_failed";

export type RoomKeyRequestWithheldCode =
  | "blacklisted"
  | "unverified"
  | "unauthorised"
  | "unavailable";

export interface TimelineUnableToDecrypt {
  session_id: string | null;
  reason: TimelineUnableToDecryptReason;
  can_request_keys: boolean;
  recovery_stage: string | null;
  recovery_guidance: string | null;
}

export type TimelineUnableToDecryptReason =
  | "missingRoomKey"
  | "withheld"
  | "malformed"
  | "unknown";

export interface ThreadSummaryDto {
  reply_count: number;
  latest_event_id: string | null;
  latest_sender: string | null;
  latest_sender_label?: string | null;
  latest_body_preview: string | null;
  latest_timestamp_ms: number | null;
  /** #1259: replies since this client last read the thread; 0 when read. */
  unread_count?: number;
}

export type TimelineDisplayKind =
  | { kind: "event" }
  | { kind: "threadRoot" };

export interface TimelineDisplayMetadata {
  row_id: string;
  kind: TimelineDisplayKind;
  content_event_id: string | null;
  activity_event_id: string | null;
  display_timestamp_ms: number | null;
  /**
   * #2041: how many consecutive same-kind notices this row stands for; absent
   * (or 1) is an ordinary row. Core groups display rows only — every notice
   * keeps its own row, so search, read state, pins and reactions still address
   * the individual event.
   */
  group_count?: number;
  /** #2041: 0-based position inside the group. */
  group_position?: number;
  /** #2041: expansion key, stable while the group grows. */
  group_id?: string | null;
}

/** Stable string id usable as a React key and a `data-item-id` DOM hook. */
export function timelineItemDomId(id: TimelineItemId): string {
  if ("Event" in id) {
    return id.Event.event_id;
  }
  if ("Transaction" in id) {
    return `txn:${id.Transaction.transaction_id}`;
  }
  return `syn:${id.Synthetic.synthetic_id}`;
}

// ---------------------------------------------------------------------------
// VectorDiff (externally tagged; unit variants are bare strings)
// ---------------------------------------------------------------------------

export type TimelineDiff =
  | { PushFront: { item: TimelineItem } }
  | { PushBack: { item: TimelineItem } }
  | { Insert: { index: number; item: TimelineItem } }
  | { Set: { index: number; item: TimelineItem } }
  | { Remove: { index: number } }
  | { Truncate: { length: number } }
  | "Clear"
  | { Reset: { items: TimelineItem[] } };

export interface MediaTransferProgress {
  current: number;
  total: number;
}

export interface TimelineDisplayLabelUpdate {
  user_id: string;
  /**
   * #2367: the room this label is resolved for. Absent for an account-wide
   * entry, which applies to every room's timelines.
   */
  room_id?: string | null;
  display_label: string;
}

export type TimelineUnreadPosition =
  | "none"
  | "aboveViewport"
  | "insideViewport"
  | "belowViewport"
  | "unknown";

/** #2181: room-wide unsent send state, independent of the bounded display window. */
export interface TimelinePendingSendTransaction {
  transaction_id: string;
  send_state: TimelineSendState;
}

export interface TimelineNavigationSnapshot {
  display_window?: { revision: number; first_event_id: string | null; last_event_id: string | null; reaches_live_end: boolean } | null;
  pending_send_transactions?: TimelinePendingSendTransaction[];
  read_marker_event_id: string | null;
  read_marker_display_event_id: string | null;
  first_unread_event_id: string | null;
  first_unread_display_event_id: string | null;
  unread_event_count: number;
  unread_position: TimelineUnreadPosition;
  newer_event_count: number;
  can_jump_to_bottom: boolean;
  local_viewed_event_id: string | null;
  server_confirmed_read_event_id: string | null;
  read_state_sync: TimelineReadStateSync;
}

export interface TimelineGapId {
  topology_revision: string;
  ordinal: number;
}

export interface TimelineGapPosition {
  id: TimelineGapId;
  before_item_index: number;
}

// ---------------------------------------------------------------------------
// Timeline events (externally tagged on the wire)
// ---------------------------------------------------------------------------

export type TimelineEvent =
  | {
      InitialItems: {
        request_id: RequestId | null;
        /**
         * Exact command cause. Production Rust payloads always include this
         * key; omission is accepted only for legacy and synthetic fixtures.
         */
        cause_request_id?: RequestId | null;
        key: TimelineKey;
        /** Monotonic owner generation; distinct from relay generation. */
        actor_generation?: number;
        /** TimelineGeneration newtype → number. */
        generation: number;
        items: TimelineItem[];
      };
    }
  | {
      ItemsUpdated: {
        key: TimelineKey;
        generation: number;
        /** TimelineBatchId newtype → number. */
        batch_id: number;
        /**
         * All numeric TimelineDiff indices are relative to the desktop display
         * sequence immediately before that operation, never to Core's full
         * navigation sequence.
         */
        diffs: TimelineDiff[];
      };
    }
  | {
      PaginationStateChanged: {
        request_id: RequestId | null;
        key: TimelineKey;
        direction: PaginationDirection;
        state: PaginationState;
        /** Whether an accepted backward page structurally changed the oldest edge. */
        prepend_expected?: boolean | null;
      };
    }
  | {
      NavigationUpdated: {
        key: TimelineKey;
        snapshot: TimelineNavigationSnapshot;
      };
    }
  | {
      GapPositionsUpdated: {
        key: TimelineKey;
        actor_generation: number;
        generation: number;
        positions: TimelineGapPosition[];
      };
    }
  | {
      /** Gap work ended without queued work; a pagination request rejected during repair may retry. */
      GapRepairReleased: {
        key: TimelineKey;
        actor_generation: number;
        generation: number;
      };
    }
  | {
      /** #1676: a Focused timeline's projection holds its forward end's final row. */
      FocusedLiveTailReached: {
        key: TimelineKey;
        actor_generation: number;
        /** TimelineGeneration newtype → number. */
        generation: number;
        tail_event_id: string;
      };
    }
  | {
      SendCompleted: {
        request_id: RequestId;
        key: TimelineKey;
        transaction_id: string;
        event_id: string;
      };
    }
  | {
      MediaSendQueued: {
        request_id: RequestId;
        key: TimelineKey;
        transaction_id: string;
      };
    }
  | {
      SubmissionAccepted: {
        request_id: RequestId;
        key: TimelineKey;
        submission_id: string;
        transaction_id: string;
      };
    }
  | {
      SubmissionRejected: {
        request_id: RequestId;
        key: TimelineKey;
        submission_id: string;
        kind: TimelineFailureKind;
      };
    }
  | {
      MessageForwarded: {
        request_id: RequestId;
        key: TimelineKey;
        destination_room_id: string;
        transaction_id: string;
        event_id: string;
      };
    }
  | {
      MessageSourceLoaded: {
        request_id: RequestId;
        key: TimelineKey;
        source: TimelineMessageSource;
      };
    }
  | {
      MediaUploadProgress: {
        request_id: RequestId | null;
        key: TimelineKey;
        transaction_id: string;
        index: number;
        progress: MediaTransferProgress;
        source: TimelineMediaSource | null;
      };
    }
  | {
      MediaDownloadProgress: {
        request_id: RequestId;
        key: TimelineKey;
        event_id: string;
        progress: MediaTransferProgress;
      };
    }
  | {
      MediaDownloadCompleted: {
        request_id: RequestId;
        key: TimelineKey;
        event_id: string;
        source_ref: string;
        byte_count: number;
        mimetype: string | null;
        width: number | null;
        height: number | null;
      };
    }
  | {
      MediaDownloadFailed: {
        request_id: RequestId;
        key: TimelineKey;
        event_id: string;
        kind: TimelineFailureKind;
      };
    }
  | {
      ResyncRequired: {
        key: TimelineKey;
        reason: TimelineResyncReason;
      };
    }
  | {
      DisplayPolicyUpdated: {
        hide_redacted: boolean;
        show_room_and_member_changes: boolean;
      };
    }
  | {
      DisplayLabelsUpdated: {
        labels: TimelineDisplayLabelUpdate[];
      };
    }
  | {
      PollStarted: {
        request_id: RequestId;
        key: TimelineKey;
        event_id: string;
      };
    }
  | {
      PollVoteCast: {
        request_id: RequestId;
        key: TimelineKey;
        poll_event_id: string;
        event_id: string;
      };
    }
  | {
      PollEnded: {
        request_id: RequestId;
        key: TimelineKey;
        poll_event_id: string;
        event_id: string;
      };
    };

// ---------------------------------------------------------------------------
// Account / Sync / Room / Search events (externally tagged)
// ---------------------------------------------------------------------------

export interface SessionInfo {
  homeserver: string;
  user_id: string;
  device_id: string;
}

export type AccountEvent =
  | { OidcAuthorizationCreated: { request_id: RequestId } }
  | { LoginAdmitted: { request_id: RequestId; account_key: string } }
  | { LoggedIn: { request_id: RequestId; account_key: string } }
  | { SessionRestored: { request_id: RequestId; account_key: string } }
  | { SavedSessionsListed: { request_id: RequestId; sessions: SessionInfo[] } }
  | { RecoveryRequired: { account_key: string } }
  | { RecoveryCompleted: { request_id: RequestId; account_key: string } }
  | { LoggedOut: { request_id: RequestId; account_key: string } }
  | { AccountSwitched: { request_id: RequestId; account_key: string } }
  | { ProfileUpdated: { request_id: RequestId; account_key: string } }
  | {
      AvatarThumbnailDownloaded: {
        request_id: RequestId;
        mxc_uri: string;
        thumbnail: AvatarThumbnailState;
      };
    }
  | { ReportCompleted: { request_id: RequestId; kind: ReportKind } }
  | {
      SavedMessagesUpdated: {
        request_id: RequestId;
        account_key: string;
        items: import("./types").SavedMessageItem[];
      };
    }
  | {
      ImagePacksUpdated: {
        request_id: RequestId;
        account_key: string;
        account_pack: import("./types").ImagePack | null;
        room_packs: Record<string, import("./types").ImagePack[]>;
      };
    }
  | {
      ImagePackExported: {
        request_id: RequestId;
        account_key: string;
        scope: import("./types").ImagePackScope;
        json: string;
      };
    };

export type SyncEvent =
  | { Started: { request_id: RequestId | null } }
  | "Running"
  | "Reconnecting"
  | "Failed"
  | { Stopped: { request_id: RequestId | null } };

export type RoomEvent =
  | { HistoryKeysRequested: { request_id: RequestId; room_id: string; recipients: number } }
  | { RoomCreated: { request_id: RequestId; room_id: string } }
  | { SpaceCreated: { request_id: RequestId; space_id: string } }
  | {
      SpaceChildSet: {
        request_id: RequestId;
        space_id: string;
        child_room_id: string;
      };
    }
  | { UserInvited: { request_id: RequestId; room_id: string; user_id: string } }
  | { InviteAccepted: { request_id: RequestId; room_id: string } }
  | { InviteDeclined: { request_id: RequestId; room_id: string } }
  | { DirectMessageStarted: { request_id: RequestId; room_id: string } }
  | { DirectMessageMissing: { request_id: RequestId } }
  | { RoomJoined: { request_id: RequestId; room_id: string } }
  | { RoomLeft: { request_id: RequestId; room_id: string } }
  | { RoomForgotten: { request_id: RequestId; room_id: string } }
  | { RoomTagSet: { request_id: RequestId; room_id: string; tag: RoomTagKind } }
  | { RoomTagRemoved: { request_id: RequestId; room_id: string; tag: RoomTagKind } }
  | {
      RoomKeyRequestStateChanged: {
        key: TimelineKey;
        event_id: string;
        request_id: RequestId | null;
        stage: RoomKeyRequestStage;
        withheld_code: RoomKeyRequestWithheldCode | null;
      };
    }
  | {
      ComposerSlashCommandRejected: { key: TimelineKey; request_id: RequestId }
    }
  | { PinnedEventsUpdated: { room_id: string; pinned: PinnedEvent[] } }
  | { PinEventCompleted: { request_id: RequestId; room_id: string } }
  | { UnpinEventCompleted: { request_id: RequestId; room_id: string } }
  | {
      DirectoryQueryCompleted: {
        request_id: RequestId;
        query: DirectoryQuery;
        rooms: DirectoryRoomSummary[];
        next_batch: string | null;
      };
    }
  | { DirectoryPreviewLoaded: { request_id: RequestId; room: DirectoryRoomPreview } }
  | { RoomSettingsLoaded: { request_id: RequestId; settings: RoomSettingsSnapshot } }
  | { RoomSettingUpdated: { request_id: RequestId; settings: RoomSettingsSnapshot } }
  | {
      RoomMemberModerated: {
        request_id: RequestId;
        room_id: string;
        target_user_id: string;
        action: RoomModerationAction;
      };
    }
  | {
      RoomMemberRoleUpdated: {
        request_id: RequestId;
        room_id: string;
        target_user_id: string;
        power_level: number;
      };
    }
  | {
      SpaceMemberRoleUpdateSettled: {
        request_id: RequestId;
        space_id: string;
        user_id: string;
        generation: number;
        outcome: SpaceMemberRoleUpdateOutcome;
      };
    }
  | { MarkedAsRead: { request_id: RequestId; room_id: string } }
  | { MarkedAsUnread: { request_id: RequestId; room_id: string; unread: boolean } }
  | { ReportCompleted: { request_id: RequestId; kind: ReportKind } }
  | "RoomListUpdated";

export type ReportKind = "event" | "room" | "user";

export type RoomTagKind = "favourite" | "lowPriority";

export interface PinnedEvent {
  event_id: string;
  sender: string | null;
  sender_label: string | null;
  body_preview: string | null;
  redacted: boolean;
  timestamp_ms?: number | null;
  state?: "ready" | "unableToDecrypt" | "unavailable";
  thread_root_event_id?: string | null;
}

export interface ReplyQuote {
  event_id: string;
  sender: string | null;
  sender_label?: string | null;
  body_preview: string | null;
  formatted?: TimelineFormattedBody | null;
  media?: ReplyQuoteMedia | null;
  // #1328: the quoted message's `m.mentions` facts, so the preview pills the
  // same anchors the quoted row does.
  mentioned_user_ids?: string[];
  /** Canonical `matrix.to` link Rust projects for the original. */
  permalink?: string | null;
  /** Whether the quote's current Rust state may open the original. */
  can_open?: boolean;
  state: ReplyQuoteState;
}

export type ReplyQuoteMediaKind = "image" | "sticker" | "video" | "file" | "audio";

export interface ReplyQuoteMedia {
  kind: ReplyQuoteMediaKind;
  animated?: boolean;
  width?: number | null;
  height?: number | null;
  has_thumbnail_source?: boolean;
  /**
   * #2545: the quoted media source's revision (a stable digest Core projects;
   * an edit that replaces the media changes it). The renderer names it in its
   * display demand.
   */
  source_revision?: number;
}

export type ReplyQuoteState =
  | "loading"
  | "ready"
  | "redacted"
  | "missing"
  | "unsupported"
  | "failed";

export interface DirectoryQuery {
  term: string | null;
  server_name: string | null;
  limit: number | null;
  since: string | null;
}

export interface DirectoryRoomSummary {
  room_id: string;
  canonical_alias: string | null;
  /** Matrix `room_type`, e.g. `m.space`. Absent for an ordinary room. */
  room_type: string | null;
  /** Empty when the entry has no name; the GUI supplies the fallback. */
  name: string;
  topic: string | null;
  avatar_url: string | null;
  joined_members: number;
  world_readable: boolean;
  guest_can_join: boolean;
}

/** Whether a plain join is expected to work. Restricted and knock variants
 * collapse into coarse buckets; the exact join rule is server policy. */
export type DirectoryPreviewJoinability = "open" | "inviteOnly" | "restricted" | "unknown";

/** Membership the current account already has in the previewed room. */
export type DirectoryPreviewMembership = "joined" | "invited" | "none";

export interface DirectoryRoomPreview {
  room_id: string;
  canonical_alias: string | null;
  /** Matrix `room_type`, e.g. `m.space`. Absent for an ordinary room. */
  room_type: string | null;
  /** Empty when the room has no name; the GUI supplies the fallback. */
  name: string;
  topic: string | null;
  joined_members: number;
  joinability: DirectoryPreviewJoinability;
  membership: DirectoryPreviewMembership;
}

export interface RoomSettingsSnapshot {
  room_id: string;
  name: string | null;
  topic: string | null;
  avatar_url: string | null;
  canonical_alias?: string | null;
  alternate_aliases?: string[];
  share_link?: string | null;
  join_rule: RoomJoinRule;
  history_visibility: RoomHistoryVisibility;
  permissions: RoomPermissionFacts;
  members: RoomMemberSummary[];
}

export interface RoomMemberSummary {
  membership: "joined" | "invited" | "unknown";
  user_id: string;
  display_name: string | null;
  display_label: string;
  original_display_label: string;
  avatar_url: string | null;
  power_level: number | null;
  role: RoomMemberRole;
  role_options: RoomMemberRoleOption[];
  user_trust?: UserTrustState;
}

export interface RoomMemberRoleOption {
  power_level: number;
  role: RoomMemberRole;
  requires_confirmation: boolean;
}

export type RoomMemberRole = "creator" | "administrator" | "moderator" | "user";

export type UserTrustState =
  | { kind: "unverified" }
  | { kind: "verified" }
  | { kind: "identityReset" };

export type RoomJoinRule =
  | "public"
  | "invite"
  | "knock"
  | "restricted"
  | "knockRestricted"
  | "private"
  | "unknown";

export type RoomHistoryVisibility = "worldReadable" | "shared" | "invited" | "joined";

export interface RoomPermissionFacts {
  can_edit_settings: boolean;
  can_change_join_rule: boolean;
  can_change_topic: boolean;
  can_edit_roles: boolean;
  can_invite: boolean;
  can_kick: boolean;
  can_ban: boolean;
  can_unban: boolean;
}

export type RoomModerationAction = "kick" | "ban" | "unban";

export type PresenceKind = "online" | "away" | "offline";

export interface AvatarImage {
  mxc_uri: string;
  thumbnail: AvatarThumbnailState;
}

export type AvatarThumbnailState =
  | { kind: "notRequested" }
  | { kind: "loading"; request_id: number }
  | {
      kind: "ready";
      source_ref: string;
      width: number | null;
      height: number | null;
      mime_type: string | null;
    }
  | { kind: "failed"; request_id: number; failureKind: AvatarThumbnailFailureKind };

export type AvatarThumbnailFailureKind =
  | "network"
  | "forbidden"
  | "unsupported"
  | "sdk"
  | "capacity";

export interface LiveReadReceipt {
  user_id: string;
  display_name: string | null;
  original_display_label: string;
  avatar: AvatarImage | null;
  timestamp_ms: number | null;
}

export interface LiveEventReceipts {
  event_id: string;
  receipts: LiveReadReceipt[];
}

export type LiveSignalsEvent =
  | {
      kind: "presenceUpdated";
      user_id: string;
      presence: PresenceKind;
    }
  | {
      kind: "readReceiptSent";
      request_id: RequestId;
      key: TimelineKey;
      event_id: string;
    }
  | {
      kind: "fullyReadSet";
      request_id: RequestId;
      key: TimelineKey;
      event_id: string;
    }
  | {
      kind: "typingSet";
      request_id: RequestId;
      key: TimelineKey;
      is_typing: boolean;
    }
  | {
      kind: "presenceSet";
      request_id: RequestId;
      presence: PresenceKind;
    };

export interface SearchResultItem {
  room_id: string;
  event_id: string;
  snippet: string;
  /** Who sent the matching event. */
  sender_id: string;
  /** When the matching event was sent, in milliseconds since the epoch. */
  timestamp_ms: number;
}

export type SearchEvent = {
  Results: { request_id: RequestId; results: SearchResultItem[] };
  AttachmentsResults: { request_id: RequestId; results: AttachmentResult[] };
  AttachmentsFailed: { request_id: RequestId; message: string };
  IndexUpdated: { room_id: string; event_id: string };
  HistoryCrawlProgress: { room_id: string; processed: number; indexed: number };
  HistoryCrawlCompleted: { room_id: string; indexed: number };
  /** Failure carries only a coarse kind — no raw SDK error text (privacy rule). */
  HistoryCrawlFailed: { room_id: string; failureKind: SearchCrawlerFailureKind };
};

// ---------------------------------------------------------------------------
// E2EE trust events (internally tagged by Rust with `kind`)
// ---------------------------------------------------------------------------

export type TrustOperationFailureKind =
  | "cancelled"
  | "mismatch"
  | "invalidPassphrase"
  | "network"
  | "forbidden"
  | "timeout"
  | "sdk";

export interface VerificationTarget {
  user_id: string;
  device_id: string;
}

export interface SasEmoji {
  symbol: string;
  description: string;
}

export type VerificationFlowState =
  | { kind: "idle" }
  | {
      kind: "requested";
      request_id: number;
      target: VerificationTarget;
      initiator: "us" | "them";
    }
  | {
      kind: "accepted";
      request_id: number;
      target: VerificationTarget;
      initiator: "us" | "them";
    }
  | {
      kind: "sasPresented";
      request_id: number;
      target: VerificationTarget;
      emojis: SasEmoji[];
    }
  | {
      kind: "confirming";
      request_id: number;
      target: VerificationTarget;
      emojis: SasEmoji[];
    }
  | { kind: "done"; request_id: number; target: VerificationTarget }
  | {
      kind: "failed";
      request_id: number;
      target: VerificationTarget;
      failureKind: TrustOperationFailureKind;
    };

export type CrossSigningStatus =
  | { kind: "unknown" }
  | { kind: "missing" }
  | { kind: "bootstrapping"; request_id: number }
  | { kind: "trusted" }
  | { kind: "notTrusted" }
  | { kind: "failed"; request_id: number; failureKind: TrustOperationFailureKind };

export type KeyBackupStatus =
  | { kind: "unknown" }
  | { kind: "disabled" }
  | { kind: "enabling"; request_id: number }
  | { kind: "enabled"; version: string }
  | {
      kind: "restoring";
      request_id: number;
      version: string | null;
      restored_rooms: number;
      total_rooms: number | null;
    }
  | { kind: "failed"; request_id: number; failureKind: TrustOperationFailureKind };

export type IdentityResetState =
  | { kind: "idle" }
  | { kind: "resetting"; request_id: number }
  | { kind: "awaitingAuth"; request_id: number; auth_type: IdentityResetAuthType; approval_url?: string | null }
  | { kind: "failed"; request_id: number; failureKind: TrustOperationFailureKind };

export type IdentityResetAuthType = "uiaa" | "oauth" | "unknown";

export type E2eeTrustEvent =
  | {
      kind: "verificationProgress";
      account_key: string;
      state: VerificationFlowState;
    }
  | {
      kind: "crossSigningChanged";
      account_key: string;
      status: CrossSigningStatus;
    }
  | {
      kind: "keyBackupChanged";
      account_key: string;
      status: KeyBackupStatus;
    }
  | {
      kind: "identityResetChanged";
      account_key: string;
      state: IdentityResetState;
    };

export type ActivityEvent =
  | { Opened: { request_id: RequestId } }
  | { Closed: { request_id: RequestId } }
  | {
      SnapshotLoaded: {
        request_id: RequestId;
        active_tab: ActivityTab;
        recent: ActivityStream;
        unread: ActivityStream;
      };
    }
  | { TabSelected: { request_id: RequestId; tab: ActivityTab } }
  | { ResolutionRetried: { request_id: RequestId; generation: number } }
  | { MarkedRead: { request_id: RequestId; cleared_event_ids: string[] } };

export type ActivityTab = "recent" | "unread";

export interface ActivityStream {
  rows: ActivityRow[];
  next_batch: string | null;
  resolution: ActivityResolutionState;
}

export type ActivityResolutionState =
  | { kind: "idle" }
  | { kind: "resolving"; generation: number; unresolved_room_count: number }
  | { kind: "failed"; generation: number; unresolved_room_count: number; failure_kind: OperationFailureKind };

export type ActivityRowKind = "event" | "roomUnread";

interface ActivityRowBase {
  room_id: string;
  room_label: string;
  timestamp_ms: number;
  unread: boolean;
  highlight: boolean;
  context_label: string;
}

export interface ActivityEventRow extends ActivityRowBase {
  kind: "event";
  event_id: string;
  thread_root_event_id: string | null;
  sender_id: string | null;
  sender_label: string | null;
  sender_avatar: AvatarImage | null;
  preview: string | null;
}

export interface ActivityRoomUnreadRow extends ActivityRowBase {
  kind: "roomUnread";
  event_id: null;
  thread_root_event_id: null;
  sender_id: null;
  sender_label: null;
  sender_avatar: null;
  preview: null;
}

export type ActivityRow = ActivityEventRow | ActivityRoomUnreadRow;

export type LocalEncryptionHealth =
  | "unknown"
  | "healthy"
  | "unavailable"
  | "lockedOrInaccessible"
  | "missingCredential"
  | "resetRequired";

export type EventCacheSubscribeStatus =
  | "enabled"
  | "already_enabled"
  | "subscribe_failed";

export type EventCacheFailureReasonClass = "subscribe_failed";

export type LocalEncryptionEvent =
  | {
      kind: "healthChanged";
      health: LocalEncryptionHealth;
    }
  | {
      kind: "eventCacheStatus";
      encrypted_store: boolean;
      subscribed: boolean;
      subscribe_status: EventCacheSubscribeStatus;
      reason_class?: EventCacheFailureReasonClass;
    };

export type OperationFailureKind =
  | "forbidden"
  | "notFound"
  | "network"
  | "timeout"
  | "tooLarge"
  | "invalid"
  | "sdk";

export interface NativeAttentionSummary {
  unread_count: number;
  highlight_count: number;
  badge_count: number;
  // #1802: Rust-minted alert identity, absent in older snapshots.
  alert_id?: number | null;
  // #1818: Rust-owned room handle; never read here (dedupe is on alert_id).
  alert_room?: number | null;
  candidate: NativeAttentionCandidate | null;
  capabilities: NativeAttentionCapabilities;
}

export interface NativeAttentionCandidate {
  room_display_name: string;
  kind: RoomAttentionKind;
  unread_count: number;
  highlight_count: number;
}

export type RoomAttentionKind = "mention" | "dm" | "message";

export interface NativeAttentionCapabilities {
  notifications: NativeAttentionCapability;
  badge: NativeAttentionCapability;
  overlay_icon: NativeAttentionCapability;
  sound: NativeAttentionCapability;
  tray: NativeAttentionCapability;
  activation: NativeAttentionCapability;
}

export type NativeAttentionCapability = "available" | "unavailable" | "unknown";

export type NativeAttentionEvent =
  | { kind: "summaryUpdated"; summary: NativeAttentionSummary }
  | {
      kind: "dispatchAdmission";
      dispatch_id: { connection_id: number; sequence: number };
      accepted: boolean;
    };

export interface JapaneseCatalogProfile {
  catalog_locale: string;
  complete: boolean;
  missing_message_ids: string[];
}

export type CjkTextPolicyEvent = {
  kind: "japaneseCatalogProfileChanged";
  profile: JapaneseCatalogProfile;
};

export type ThreadsListEvent =
  | {
      kind: "opened";
      request_id: RequestId;
      room_id: string;
      items: ThreadsListItem[];
      end_reached: boolean;
    }
  | {
      kind: "updated";
      request_id: RequestId;
      room_id: string;
      items: ThreadsListItem[];
      is_paginating: boolean;
      end_reached: boolean;
    }
  | {
      kind: "paginationCompleted";
      request_id: RequestId;
      room_id: string;
      items: ThreadsListItem[];
      end_reached: boolean;
    }
  | {
      kind: "failed";
      request_id: RequestId;
      room_id: string;
      failure_kind: OperationFailureKind;
    };

export type StateDeltaPayload = {
  generation: number;
  changed: StateDeltaChangedSlices;
};

export type StateUpdateSnapshotReason = "initial" | "gap" | "lag" | "settlement";

export type StateUpdateEnvelope =
  | {
      protocol_version: 1;
      kind: "delta";
      generation: number;
      account_tab_id?: string;
      changed: StateDeltaChangedSlices;
    }
  | {
      protocol_version: 1;
      kind: "snapshot";
      generation: number;
      account_tab_id?: string;
      snapshot: DesktopSnapshot;
      reason: StateUpdateSnapshotReason;
    };

type StateDeltaDomainChangedSlices = Partial<AppDomainState> & {
  live_signals_rooms?: Record<string, RoomLiveSignals | null>;
  live_signals_receipts_by_room_event?: Record<
    string,
    Record<string, LiveEventReceiptSummary | null>
  >;
  live_signals_focused_receipts_by_room_event?: Record<
    string,
    Record<string, Record<string, LiveEventReceiptSummary | null>>
  >;
  live_signals_thread_receipts_by_room_event?: Record<
    string,
    Record<string, Record<string, LiveEventReceiptSummary | null>>
  >;
  live_signals_room_metadata_by_id?: Record<string, RoomLiveSignalMetadata | null>;
  live_signals_presence_by_user?: Record<string, PresenceKind | null>;
  rooms_by_id?: Record<string, RoomSummary | null>;
  spaces_by_id?: Record<string, SpaceSummary | null>;
  invites_by_id?: Record<string, InvitePreview | null>;
  profile_own?: AppDomainState["profile"]["own"];
  profile_users_by_id?: Record<string, UserProfile | null>;
  profile_room_users_by_room?: Record<
    string,
    Record<string, UserProfile | null> | null
  >;
  profile_local_aliases_by_id?: Record<string, string | null>;
  profile_ignored_user_ids_by_id?: Record<string, boolean>;
  profile_local_alias_update?: AppDomainState["profile"]["local_alias_update"];
  profile_ignored_user_update?: AppDomainState["profile"]["ignored_user_update"];
  profile_update?: AppDomainState["profile"]["update"];
  room_notification_settings_by_id?: Record<string, RoomNotificationSettings | null>;
  room_interactions_by_id?: Record<string, RoomInteractionState | null>;
  search_crawler_rooms_by_id?: Record<string, SearchCrawlerRoomState | null>;
  search_crawler_last_active?: SearchCrawlerLastActive | null;
  activity_recent_rows_by_id?: Record<string, ActivityRow | null>;
  activity_unread_rows_by_id?: Record<string, ActivityRow | null>;
};

export type StateDeltaChangedSlices = {
  state?: {
    schema_version?: number;
    domain?: StateDeltaDomainChangedSlices;
    ui?: Partial<AppUiState>;
  };
  sidebar?: SidebarModel;
  timeline?: TimelineMessage[];
  thread?: ThreadSnapshot | null;
};

// ---------------------------------------------------------------------------
// Failures (externally tagged; unit variants are bare strings)
// ---------------------------------------------------------------------------

export type CoreFailure =
  | "SessionRequired"
  | "SessionNotFound"
  | { LoginFailed: { kind: string } }
  | { RecoveryFailed: { kind: string } }
  | { SyncFailed: { kind: string } }
  | { RoomOperationFailed: { kind: string } }
  | { TimelineOperationFailed: { kind: TimelineFailureKind } }
  | { ReportOperationFailed: { kind: ReportFailureKind } }
  | { SavedMessagesOperationFailed: { kind: import("./types").SavedMessagesFailureKind } }
  | { ImagePacksOperationFailed: { kind: import("./types").ImagePacksFailureKind } }
  | { SearchFailed: { kind: string } }
  | "LocalEncryptionUnavailable"
  | "VerificationInProgress"
  | "PreferenceRejected"
  | "StoreUnavailable"
  | "ShutdownFailed";

export type ReportFailureKind =
  | "Forbidden"
  | "Network"
  | "InvalidUserId"
  | "InvalidRoomId"
  | "InvalidEventId"
  | "Sdk";

// ---------------------------------------------------------------------------
// Intent lifecycle (telemetry-lane event, §4.7 Slice 1)
// ---------------------------------------------------------------------------

/** Reason a SelectRoom intent produced no state change. snake_case wire. */
export type IntentNoOpReason =
  | "session_not_ready"
  | "room_not_in_state"
  | "already_active"
  | "timeline_target_missing"
  | "superseded";

/**
 * Terminal outcome of a user-intent command (Slice 1: SelectRoom only).
 *
 * Internally tagged with `"kind"` and an optional `"reason"` content field.
 * This is a TELEMETRY event — never use it to drive product state in React.
 */
export type IntentOutcome =
  | { kind: "committed" }
  | { kind: "benign_no_op"; reason: IntentNoOpReason }
  | { kind: "failed_no_op"; reason: IntentNoOpReason };

// ---------------------------------------------------------------------------
// CoreEvent envelope (the `koushi-desktop://event` payload shape produced by
// serialize_core_event in src-tauri lib.rs)
// ---------------------------------------------------------------------------

export type CoreEventPayload =
  (
  | { kind: "Account"; event: AccountEvent }
  | { kind: "Sync"; event: SyncEvent }
  | { kind: "Room"; event: RoomEvent }
  | { kind: "Timeline"; event: TimelineEvent }
  | { kind: "LiveSignals"; event: LiveSignalsEvent }
  | { kind: "Search"; event: SearchEvent }
  | { kind: "E2eeTrust"; event: E2eeTrustEvent }
  | { kind: "Activity"; event: ActivityEvent }
  | { kind: "LocalEncryption"; event: LocalEncryptionEvent }
  | { kind: "NativeAttention"; event: NativeAttentionEvent }
  | { kind: "CjkTextPolicy"; event: CjkTextPolicyEvent }
  | { kind: "ThreadsList"; event: ThreadsListEvent }
  | {
      kind: "OperationFailed";
      request_id: RequestId | null;
      failure: CoreFailure;
    }
  /**
   * Telemetry-lane event: terminal outcome of a user-intent command.
   * Slice 1 covers SelectRoom only. Do NOT use this to drive product state.
   */
  | {
      kind: "IntentLifecycle";
      request_id: RequestId;
      outcome: IntentOutcome;
      published_generation: number;
    }
  /** Emitted by the Tauri adapter when EventStreamLag is detected. */
  | { kind: "ResyncMarker" }
  ) & { account_tab_id?: string };

/**
 * Issue #450: whether a CoreEvent reports a recognized-but-unavailable slash
 * command rejection (e.g. /join, /invite). Both the OperationFailed surface
 * and the production submission-path SubmissionRejected surface count.
 */
export function isUnsupportedSlashCommandRejection(
  payload: CoreEventPayload
): boolean {
  if (payload.kind === "OperationFailed") {
    const failure = payload.failure;
    return (
      !!failure &&
      typeof failure === "object" &&
      "TimelineOperationFailed" in failure &&
      failure.TimelineOperationFailed.kind === "UnsupportedSlashCommand"
    );
  }
  if (payload.kind === "Timeline" && "SubmissionRejected" in payload.event) {
    return payload.event.SubmissionRejected.kind === "UnsupportedSlashCommand";
  }
  return false;
}

/**
 * Issue #2066: whether a CoreEvent is Rust refusing a send-family command
 * because Secure Backup has not admitted sending yet. Every command in
 * `requires_send_admission` is answered this way, so the renderer can name the
 * reason instead of looking inert.
 */
export function isSecureBackupSendRefusal(payload: CoreEventPayload): boolean {
  if (payload.kind !== "OperationFailed") {
    return false;
  }
  const failure = payload.failure;
  return (
    !!failure &&
    typeof failure === "object" &&
    "TimelineOperationFailed" in failure &&
    failure.TimelineOperationFailed.kind === "SecureBackupRequired"
  );
}

/**
 * #2541: whether a CoreEvent is Rust refusing a scheduled-send cancel or
 * reschedule because the item is dispatching (Local) or its server handle is
 * stale (the #2534 fence). Both answer with InvalidSendState for the request.
 */
export function isInvalidSendStateRefusal(payload: CoreEventPayload): boolean {
  if (payload.kind !== "OperationFailed") {
    return false;
  }
  const failure = payload.failure;
  return (
    !!failure &&
    typeof failure === "object" &&
    "TimelineOperationFailed" in failure &&
    failure.TimelineOperationFailed.kind === "InvalidSendState"
  );
}

/**
 * Issue #450: whether a keyed slash-command rejection notice belongs to the
 * main composer of `activeRoomId` under the active account (canonical Matrix
 * user id). The account is part of the TimelineKey, so a stale cross-account
 * notice never matches.
 */
export function noticeMatchesMainComposer(
  key: TimelineKey,
  activeRoomId: string,
  activeUserId: string
): boolean {
  return (
    "Room" in key.kind &&
    key.kind.Room.room_id === activeRoomId &&
    key.account_key === activeUserId
  );
}

/**
 * Issue #450: whether a keyed slash-command rejection notice belongs to the
 * open thread composer (room + root event) under the active account.
 */
export function noticeMatchesThreadComposer(
  key: TimelineKey,
  threadRoomId: string,
  threadRootEventId: string,
  activeUserId: string
): boolean {
  return (
    "Thread" in key.kind &&
    key.kind.Thread.room_id === threadRoomId &&
    key.kind.Thread.root_event_id === threadRootEventId &&
    key.account_key === activeUserId
  );
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

export function timelineKeyRoomId(key: TimelineKey): string {
  if ("Room" in key.kind) {
    return key.kind.Room.room_id;
  }
  if ("Thread" in key.kind) {
    return key.kind.Thread.room_id;
  }
  return key.kind.Focused.room_id;
}

/**
 * Canonical semantic identity for a timeline key.
 *
 * Timeline keys cross the Rust -> JavaScript wire and are also constructed in
 * the UI. JSON object field order is not part of their identity, so callers
 * must not use JSON.stringify(key) directly for equality or Map keys.
 */
export function timelineKeyIdentity(key: TimelineKey): string {
  if ("Room" in key.kind) {
    return JSON.stringify([key.account_key, "Room", key.kind.Room.room_id]);
  }
  if ("Thread" in key.kind) {
    return JSON.stringify([
      key.account_key,
      "Thread",
      key.kind.Thread.room_id,
      key.kind.Thread.root_event_id
    ]);
  }
  return JSON.stringify([
    key.account_key,
    "Focused",
    key.kind.Focused.room_id,
    key.kind.Focused.event_id
  ]);
}

export function timelineKeyEquals(a: TimelineKey, b: TimelineKey): boolean {
  return timelineKeyIdentity(a) === timelineKeyIdentity(b);
}

export function roomTimelineKey(accountKey: string, roomId: string): TimelineKey {
  return { account_key: accountKey, kind: { Room: { room_id: roomId } } };
}

export function focusedTimelineKey(
  accountKey: string,
  roomId: string,
  eventId: string
): TimelineKey {
  return {
    account_key: accountKey,
    kind: { Focused: { room_id: roomId, event_id: eventId } }
  };
}

export function threadTimelineKey(
  accountKey: string,
  roomId: string,
  rootEventId: string
): TimelineKey {
  return {
    account_key: accountKey,
    kind: { Thread: { room_id: roomId, root_event_id: rootEventId } }
  };
}

/** How a timeline viewport reached its current live edge (#872). */
export type TimelineBottomArrival = "user" | "content_fits" | "programmatic";
