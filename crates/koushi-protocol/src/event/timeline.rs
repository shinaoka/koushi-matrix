use std::fmt;

use koushi_state::{
    AvatarImage, AvatarThumbnailState, ComposerDocument, JapaneseCatalogProfile,
    MediaTransferProgress, OperationFailureKind, ReplyQuote, SubmissionId, ThreadsListItem,
    TimelinePoll,
};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::failure::{ReadStateFailureKind, TimelineFailureKind};
use crate::ids::{RequestId, TimelineBatchId, TimelineGeneration, TimelineKey};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CjkTextPolicyEvent {
    JapaneseCatalogProfileChanged { profile: JapaneseCatalogProfile },
}
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ThreadsListEvent {
    Opened {
        request_id: RequestId,
        room_id: String,
        items: Vec<ThreadsListItem>,
        end_reached: bool,
    },
    Updated {
        request_id: RequestId,
        room_id: String,
        items: Vec<ThreadsListItem>,
        is_paginating: bool,
        end_reached: bool,
    },
    PaginationCompleted {
        request_id: RequestId,
        room_id: String,
        items: Vec<ThreadsListItem>,
        end_reached: bool,
    },
    Failed {
        request_id: RequestId,
        room_id: String,
        failure_kind: OperationFailureKind,
    },
}

// #1979: `ThreadsListItem` carries the thread's room id, root event id, senders,
// and both body previews, so the item list is counted rather than printed.
impl fmt::Debug for ThreadsListEvent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct(match self {
            Self::Opened { .. } => "Opened",
            Self::Updated { .. } => "Updated",
            Self::PaginationCompleted { .. } => "PaginationCompleted",
            Self::Failed { .. } => "Failed",
        });
        match self {
            Self::Opened {
                request_id,
                items,
                end_reached,
                ..
            } => debug
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("items_len", &items.len())
                .field("end_reached", end_reached),
            Self::Updated {
                request_id,
                items,
                is_paginating,
                end_reached,
                ..
            } => debug
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("items_len", &items.len())
                .field("is_paginating", is_paginating)
                .field("end_reached", end_reached),
            Self::PaginationCompleted {
                request_id,
                items,
                end_reached,
                ..
            } => debug
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("items_len", &items.len())
                .field("end_reached", end_reached),
            Self::Failed {
                request_id,
                failure_kind,
                ..
            } => debug
                .field("request_id", request_id)
                .field("room_id", &"RoomId(..)")
                .field("failure_kind", failure_kind),
        }
        .finish()
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub enum TimelineEvent {
    InitialItems {
        /// Stable actor-owned projection identity retained across replay for
        /// this actor generation.
        request_id: Option<RequestId>,
        /// Exact command that caused this delivery. Recovery projections have
        /// no command cause and therefore use `None`.
        cause_request_id: Option<RequestId>,
        key: TimelineKey,
        /// Monotonic owner generation for actor replacement fencing.
        actor_generation: u64,
        generation: TimelineGeneration,
        items: Vec<TimelineItem>,
    },
    ItemsUpdated {
        key: TimelineKey,
        generation: TimelineGeneration,
        batch_id: TimelineBatchId,
        /// All numeric `TimelineDiff` indices are relative to the desktop
        /// display sequence immediately before that operation, never to
        /// Core's full navigation sequence.
        diffs: Vec<TimelineDiff>,
    },
    PaginationStateChanged {
        request_id: Option<RequestId>,
        key: TimelineKey,
        direction: PaginationDirection,
        state: PaginationState,
        /// Whether an accepted backward page changed the observable oldest edge.
        /// `None` is used for admission rejection, start, cancellation, and failure.
        prepend_expected: Option<bool>,
    },
    NavigationUpdated {
        key: TimelineKey,
        /// Boxed so the ~144 B snapshot stays out of the inline `TimelineEvent`
        /// (and therefore `CoreEvent`) representation (#1150).
        snapshot: Box<TimelineNavigationSnapshot>,
    },
    GapPositionsUpdated {
        key: TimelineKey,
        /// Monotonic owner generation for actor replacement fencing.
        actor_generation: u64,
        generation: u64,
        positions: Vec<TimelineGapPosition>,
    },
    /// Gap work reached an idle scheduler after terminal processing. A UI
    /// pagination request rejected while repair was active may retry now.
    GapRepairReleased {
        key: TimelineKey,
        /// Monotonic owner generation for actor replacement fencing.
        actor_generation: u64,
        generation: u64,
    },
    /// #1676: a `Focused` timeline paged forward to its end and its projection
    /// now holds the final row, `tail_event_id`. The focused cache never takes
    /// newer live events, so the anchored view may return to live once the
    /// reader rests at that bottom. Emitted after the diffs that commit it.
    FocusedLiveTailReached {
        key: TimelineKey,
        /// Monotonic owner generation for actor replacement fencing.
        actor_generation: u64,
        generation: TimelineGeneration,
        tail_event_id: String,
    },
    SendCompleted {
        request_id: RequestId,
        key: TimelineKey,
        transaction_id: String,
        event_id: String,
    },
    MediaSendQueued {
        request_id: RequestId,
        key: TimelineKey,
        transaction_id: String,
    },
    SubmissionAccepted {
        request_id: RequestId,
        key: TimelineKey,
        submission_id: SubmissionId,
        transaction_id: String,
    },
    SubmissionRejected {
        request_id: RequestId,
        key: TimelineKey,
        submission_id: SubmissionId,
        kind: TimelineFailureKind,
    },
    MessageForwarded {
        request_id: RequestId,
        key: TimelineKey,
        destination_room_id: String,
        transaction_id: String,
        event_id: String,
    },
    MessageSourceLoaded {
        request_id: RequestId,
        key: TimelineKey,
        /// Boxed so the ~208 B source stays out of the inline `TimelineEvent`
        /// (and therefore `CoreEvent`) representation (#1150).
        source: Box<TimelineMessageSource>,
    },
    MediaUploadProgress {
        request_id: Option<RequestId>,
        key: TimelineKey,
        transaction_id: String,
        index: u64,
        progress: MediaTransferProgress,
        source: Option<TimelineMediaSource>,
    },
    MediaDownloadProgress {
        request_id: RequestId,
        key: TimelineKey,
        event_id: String,
        progress: MediaTransferProgress,
    },
    MediaDownloadCompleted {
        request_id: RequestId,
        key: TimelineKey,
        event_id: String,
        /// Opaque handle for the managed cache entry:
        /// `download/<room-hash>/<event-hash>` for the original,
        /// `download/<room-hash>/<event-hash>/<width>x<height>` for a
        /// thumbnail. Never a filesystem path; only the platform adapter
        /// resolves it to a render URL or file.
        source_ref: String,
        byte_count: u64,
        mimetype: Option<String>,
        width: Option<u64>,
        height: Option<u64>,
    },
    MediaDownloadFailed {
        request_id: RequestId,
        key: TimelineKey,
        event_id: String,
        kind: TimelineFailureKind,
    },
    ResyncRequired {
        key: TimelineKey,
        reason: TimelineResyncReason,
    },
    DisplayPolicyUpdated {
        hide_redacted: bool,
        /// #2041: the "show room and member changes" preference, carried on the
        /// same update so one settings change re-derives every affected row.
        show_room_and_member_changes: bool,
    },
    DisplayLabelsUpdated {
        labels: Vec<TimelineDisplayLabelUpdate>,
    },
    PollStarted {
        request_id: RequestId,
        key: TimelineKey,
        event_id: String,
    },
    PollVoteCast {
        request_id: RequestId,
        key: TimelineKey,
        poll_event_id: String,
        event_id: String,
    },
    PollEnded {
        request_id: RequestId,
        key: TimelineKey,
        poll_event_id: String,
        event_id: String,
    },
}
impl fmt::Debug for TimelineEvent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InitialItems {
                request_id,
                cause_request_id,
                generation,
                items,
                ..
            } => formatter
                .debug_struct("InitialItems")
                .field("request_id", request_id)
                .field("cause_request_id", cause_request_id)
                .field("key", &"TimelineKey(..)")
                .field("generation", generation)
                .field("items", items)
                .finish(),
            Self::ItemsUpdated {
                generation,
                batch_id,
                diffs,
                ..
            } => formatter
                .debug_struct("ItemsUpdated")
                .field("key", &"TimelineKey(..)")
                .field("generation", generation)
                .field("batch_id", batch_id)
                .field("diffs", diffs)
                .finish(),
            Self::PaginationStateChanged {
                request_id,
                direction,
                state,
                ..
            } => formatter
                .debug_struct("PaginationStateChanged")
                .field("request_id", request_id)
                .field("key", &"TimelineKey(..)")
                .field("direction", direction)
                .field("state", state)
                .finish(),
            Self::NavigationUpdated { snapshot, .. } => formatter
                .debug_struct("NavigationUpdated")
                .field("key", &"TimelineKey(..)")
                .field("snapshot", snapshot)
                .finish(),
            Self::GapPositionsUpdated {
                actor_generation,
                generation,
                positions,
                ..
            } => formatter
                .debug_struct("GapPositionsUpdated")
                .field("key", &"TimelineKey(..)")
                .field("actor_generation", actor_generation)
                .field("generation", generation)
                .field("gap_count", &positions.len())
                .finish(),
            Self::GapRepairReleased {
                actor_generation,
                generation,
                ..
            } => formatter
                .debug_struct("GapRepairReleased")
                .field("key", &"TimelineKey(..)")
                .field("actor_generation", actor_generation)
                .field("generation", generation)
                .finish(),
            Self::FocusedLiveTailReached {
                actor_generation,
                generation,
                ..
            } => formatter
                .debug_struct("FocusedLiveTailReached")
                .field("key", &"TimelineKey(..)")
                .field("actor_generation", actor_generation)
                .field("generation", generation)
                .field("tail_event_id", &"EventId(..)")
                .finish(),
            Self::SendCompleted { request_id, .. } => formatter
                .debug_struct("SendCompleted")
                .field("request_id", request_id)
                .field("key", &"TimelineKey(..)")
                .field("transaction_id", &"TransactionId(..)")
                .field("event_id", &"EventId(..)")
                .finish(),
            Self::MediaSendQueued { request_id, .. } => formatter
                .debug_struct("MediaSendQueued")
                .field("request_id", request_id)
                .field("key", &"TimelineKey(..)")
                .field("transaction_id", &"TransactionId(..)")
                .finish(),
            Self::SubmissionAccepted {
                request_id,
                submission_id,
                ..
            } => formatter
                .debug_struct("SubmissionAccepted")
                .field("request_id", request_id)
                .field("key", &"TimelineKey(..)")
                .field("submission_id", submission_id)
                .field("transaction_id", &"TransactionId(..)")
                .finish(),
            Self::SubmissionRejected {
                request_id,
                submission_id,
                kind,
                ..
            } => formatter
                .debug_struct("SubmissionRejected")
                .field("request_id", request_id)
                .field("key", &"TimelineKey(..)")
                .field("submission_id", submission_id)
                .field("kind", kind)
                .finish(),
            Self::MessageForwarded { request_id, .. } => formatter
                .debug_struct("MessageForwarded")
                .field("request_id", request_id)
                .field("key", &"TimelineKey(..)")
                .field("destination_room_id", &"RoomId(..)")
                .field("transaction_id", &"TransactionId(..)")
                .field("event_id", &"EventId(..)")
                .finish(),
            Self::MessageSourceLoaded { request_id, .. } => formatter
                .debug_struct("MessageSourceLoaded")
                .field("request_id", request_id)
                .field("key", &"TimelineKey(..)")
                .field("source", &"TimelineMessageSource(..)")
                .finish(),
            Self::MediaUploadProgress {
                request_id,
                index,
                progress,
                source,
                ..
            } => formatter
                .debug_struct("MediaUploadProgress")
                .field("request_id", request_id)
                .field("key", &"TimelineKey(..)")
                .field("transaction_id", &"TransactionId(..)")
                .field("index", index)
                .field("progress", progress)
                .field("source", source)
                .finish(),
            Self::MediaDownloadProgress {
                request_id,
                progress,
                ..
            } => formatter
                .debug_struct("MediaDownloadProgress")
                .field("request_id", request_id)
                .field("key", &"TimelineKey(..)")
                .field("event_id", &"EventId(..)")
                .field("progress", progress)
                .finish(),
            Self::MediaDownloadCompleted {
                request_id,
                byte_count,
                mimetype,
                width,
                height,
                ..
            } => formatter
                .debug_struct("MediaDownloadCompleted")
                .field("request_id", request_id)
                .field("key", &"TimelineKey(..)")
                .field("event_id", &"EventId(..)")
                .field("source_ref", &"SourceRef(..)")
                .field("byte_count", byte_count)
                .field("mimetype", mimetype)
                .field("width", width)
                .field("height", height)
                .finish(),
            Self::MediaDownloadFailed {
                request_id, kind, ..
            } => formatter
                .debug_struct("MediaDownloadFailed")
                .field("request_id", request_id)
                .field("key", &"TimelineKey(..)")
                .field("event_id", &"EventId(..)")
                .field("kind", kind)
                .finish(),
            Self::ResyncRequired { reason, .. } => formatter
                .debug_struct("ResyncRequired")
                .field("key", &"TimelineKey(..)")
                .field("reason", reason)
                .finish(),
            Self::DisplayPolicyUpdated {
                hide_redacted,
                show_room_and_member_changes,
            } => formatter
                .debug_struct("DisplayPolicyUpdated")
                .field("hide_redacted", hide_redacted)
                .field("show_room_and_member_changes", show_room_and_member_changes)
                .finish(),
            Self::DisplayLabelsUpdated { labels } => formatter
                .debug_struct("DisplayLabelsUpdated")
                .field("label_count", &labels.len())
                .finish(),
            Self::PollStarted { request_id, .. } => formatter
                .debug_struct("PollStarted")
                .field("request_id", request_id)
                .field("key", &"TimelineKey(..)")
                .field("event_id", &"EventId(..)")
                .finish(),
            Self::PollVoteCast { request_id, .. } => formatter
                .debug_struct("PollVoteCast")
                .field("request_id", request_id)
                .field("key", &"TimelineKey(..)")
                .field("poll_event_id", &"EventId(..)")
                .field("event_id", &"EventId(..)")
                .finish(),
            Self::PollEnded { request_id, .. } => formatter
                .debug_struct("PollEnded")
                .field("request_id", request_id)
                .field("key", &"TimelineKey(..)")
                .field("poll_event_id", &"EventId(..)")
                .field("event_id", &"EventId(..)")
                .finish(),
        }
    }
}
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineDisplayLabelUpdate {
    pub user_id: String,
    /// #2367: the room this label was resolved for. One sender can carry a
    /// different genuine room name in each room, so a consumer applies a
    /// scoped entry only to that room's timelines. `None` is an account-wide
    /// entry for every room.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_id: Option<String>,
    pub display_label: String,
}
impl fmt::Debug for TimelineDisplayLabelUpdate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineDisplayLabelUpdate")
            .field("user_id", &"UserId(..)")
            .field("room_id", &self.room_id.as_ref().map(|_| "RoomId(..)"))
            .field("display_label", &"DisplayLabel(..)")
            .finish()
    }
}
#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineViewportObservation {
    #[serde(default)]
    pub display_window_revision: Option<u64>,
    pub first_visible_event_id: Option<String>,
    pub last_visible_event_id: Option<String>,
    #[serde(default)]
    pub visible_gap_ids: Vec<TimelineGapId>,
    /// Exact room replies whose content ends remained on screen after scrolling settled.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settled_thread_reply_event_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_thread_reply_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_thread_reply_actor_generation: Option<u64>,
    pub at_bottom: bool,
    /// How the viewport arrived at its current position (#872). The renderer
    /// reports the fact; the read-state machine decides whether it counts as
    /// reading. Defaults to `Programmatic`, the conservative answer for a
    /// sender that does not report it.
    #[serde(default)]
    pub bottom_arrival: TimelineBottomArrival,
}

// #1979: boundary payload; the visible event ids are private, so the gaps are
// counted along with them.
impl fmt::Debug for TimelineViewportObservation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineViewportObservation")
            .field("display_window_revision", &self.display_window_revision)
            .field(
                "first_visible_event_id",
                &self.first_visible_event_id.as_ref().map(|_| "EventId(..)"),
            )
            .field(
                "last_visible_event_id",
                &self.last_visible_event_id.as_ref().map(|_| "EventId(..)"),
            )
            .field("visible_gap_count", &self.visible_gap_ids.len())
            .field(
                "settled_thread_reply_count",
                &self.settled_thread_reply_event_ids.len(),
            )
            .field("at_bottom", &self.at_bottom)
            .field("bottom_arrival", &self.bottom_arrival)
            .finish()
    }
}
/// How a timeline viewport reached its current live edge (#872).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelineBottomArrival {
    /// The reader scrolled, tapped, or typed their way there.
    User,
    /// The content is shorter than the viewport, so every row is on screen.
    ContentFits,
    /// The client scrolled itself there: the open-time snap and the follow-up
    /// snap once variable-height rows have been measured.
    #[default]
    Programmatic,
}
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct TimelineGapId {
    #[serde(with = "crate::u64_decimal_string")]
    pub topology_revision: u64,
    pub ordinal: u32,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineGapPosition {
    pub id: TimelineGapId,
    pub before_item_index: usize,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimelineReadStateSync {
    Synced,
    Pending,
    Failed { kind: ReadStateFailureKind },
    NotRequested,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineDisplayWindow {
    pub revision: u64,
    pub first_event_id: Option<String>,
    pub last_event_id: Option<String>,
    pub reaches_live_end: bool,
}
impl fmt::Debug for TimelineDisplayWindow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TimelineDisplayWindow")
            .field("revision", &self.revision)
            .field("reaches_live_end", &self.reaches_live_end)
            .finish_non_exhaustive()
    }
}

/// #2181: one transaction the room's send table still owns as unsent.
///
/// This is room-wide state, not a row: the bounded display window may not hold
/// the transaction any more, while Resend all / Cancel all must still reach it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelinePendingSendTransaction {
    pub transaction_id: String,
    pub send_state: TimelineSendState,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineNavigationSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_window: Option<TimelineDisplayWindow>,
    /// #2181: every transaction the room's send table still owns as unsent,
    /// independent of the bounded display window. The unsent bar and its
    /// Resend all / Cancel all targets come from this list, never from the rows
    /// that happen to be loaded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_send_transactions: Vec<TimelinePendingSendTransaction>,
    pub read_marker_event_id: Option<String>,
    pub read_marker_display_event_id: Option<String>,
    pub first_unread_event_id: Option<String>,
    /// Activity identity of the displayed row the unread divider precedes.
    pub first_unread_display_event_id: Option<String>,
    pub unread_event_count: u64,
    pub unread_position: TimelineUnreadPosition,
    pub newer_event_count: u64,
    pub can_jump_to_bottom: bool,
    pub local_viewed_event_id: Option<String>,
    pub server_confirmed_read_event_id: Option<String>,
    pub read_state_sync: TimelineReadStateSync,
}
impl fmt::Debug for TimelineNavigationSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineNavigationSnapshot")
            .field(
                "read_marker_event_id",
                &self.read_marker_event_id.as_ref().map(|_| "EventId(..)"),
            )
            .field(
                "read_marker_display_event_id",
                &self
                    .read_marker_display_event_id
                    .as_ref()
                    .map(|_| "EventId(..)"),
            )
            .field(
                "first_unread_event_id",
                &self.first_unread_event_id.as_ref().map(|_| "EventId(..)"),
            )
            .field(
                "first_unread_display_event_id",
                &self
                    .first_unread_display_event_id
                    .as_ref()
                    .map(|_| "EventId(..)"),
            )
            .field(
                "local_viewed_event_id",
                &self.local_viewed_event_id.as_ref().map(|_| "EventId(..)"),
            )
            .field(
                "server_confirmed_read_event_id",
                &self
                    .server_confirmed_read_event_id
                    .as_ref()
                    .map(|_| "EventId(..)"),
            )
            .field("read_state_sync", &self.read_state_sync)
            .field("unread_event_count", &self.unread_event_count)
            .field("unread_position", &self.unread_position)
            .field("newer_event_count", &self.newer_event_count)
            .field("can_jump_to_bottom", &self.can_jump_to_bottom)
            .finish()
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimelineUnreadPosition {
    #[default]
    None,
    AboveViewport,
    InsideViewport,
    BelowViewport,
    Unknown,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PaginationDirection {
    Backward,
    Forward,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PaginationState {
    Idle,
    Paginating,
    EndReached,
    Failed { kind: TimelineFailureKind },
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TimelineResyncReason {
    QueueOverflow,
    SubscriptionRestarted,
    GapSettlementTimeout,
}
/// Stable identity for every renderable item (Viewport/Scrollback contract):
/// remote event id when known, transaction id for local echo, synthetic ids
/// for separators/virtual items.
#[derive(Clone, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum TimelineItemId {
    Event { event_id: String },
    Transaction { transaction_id: String },
    Synthetic { synthetic_id: String },
}
impl fmt::Debug for TimelineItemId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Event { .. } => formatter
                .debug_struct("Event")
                .field("event_id", &"EventId(..)")
                .finish(),
            Self::Transaction { .. } => formatter
                .debug_struct("Transaction")
                .field("transaction_id", &"TransactionId(..)")
                .finish(),
            Self::Synthetic { .. } => formatter
                .debug_struct("Synthetic")
                .field("synthetic_id", &"SyntheticId(..)")
                .finish(),
        }
    }
}
/// Rust-owned outbound send state for timeline local echoes.
///
/// This is a coarse public DTO: raw SDK errors stay in Rust logs/failures and
/// never cross the webview boundary.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TimelineSendState {
    Sending,
    NotSent { reason: TimelineSendFailureReason },
    Cancelled,
    Sent,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimelineSendFailureReason {
    Recoverable,
    Unrecoverable,
}
#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineMessageActions {
    pub can_copy: bool,
    pub can_forward: bool,
    #[serde(default)]
    pub can_reply: bool,
    /// #1704: a remote, non-redacted message-like event that may be pinned.
    /// State events and room notices never are; Unpin does not depend on it.
    #[serde(default)]
    pub can_pin: bool,
    pub can_permalink: bool,
    pub can_view_source: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permalink: Option<String>,
    /// Identity-bearing document for the shared inline edit surface. Plain-only
    /// legacy events remain text-only rather than guessing mention positions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editable_document: Option<ComposerDocument>,
}
impl fmt::Debug for TimelineMessageActions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineMessageActions")
            .field("can_copy", &self.can_copy)
            .field("can_forward", &self.can_forward)
            .field("can_reply", &self.can_reply)
            .field("can_pin", &self.can_pin)
            .field("can_permalink", &self.can_permalink)
            .field("can_view_source", &self.can_view_source)
            .field(
                "permalink",
                &self.permalink.as_ref().map(|_| "Permalink(..)"),
            )
            .field(
                "editable_document",
                &self
                    .editable_document
                    .as_ref()
                    .map(|document| document.mention_intent().targets.len()),
            )
            .finish()
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimelineMegolmSessionReason {
    Initial,
    ExpiredTime,
    ExpiredMessageCount,
    MembershipOrDeviceChange,
    EncryptionSettingsChanged,
    ExplicitDiscard,
    FullMemberListReload,
    RoomSubscription,
    LimitedSyncResponse,
    KeyShareFailure,
    StoreMissing,
    Invalidated,
    Unknown,
    NotRetained,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineMessageSource {
    pub event_id: String,
    pub sender: Option<String>,
    pub timestamp_ms: Option<u64>,
    pub body: Option<String>,
    pub in_reply_to_event_id: Option<String>,
    pub thread_root: Option<String>,
    pub is_redacted: bool,
    pub is_edited: bool,
    pub has_media: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub megolm_session_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub megolm_message_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub megolm_session_rotation_reason: Option<TimelineMegolmSessionReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_json: Option<JsonValue>,
}
impl fmt::Debug for TimelineMessageSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineMessageSource")
            .field("event_id", &"EventId(..)")
            .field("sender", &self.sender.as_ref().map(|_| "UserId(..)"))
            .field("timestamp_ms", &self.timestamp_ms)
            .field("body", &self.body.as_ref().map(|_| "MessageBody(..)"))
            .field(
                "in_reply_to_event_id",
                &self.in_reply_to_event_id.as_ref().map(|_| "EventId(..)"),
            )
            .field(
                "thread_root",
                &self.thread_root.as_ref().map(|_| "EventId(..)"),
            )
            .field("is_redacted", &self.is_redacted)
            .field("is_edited", &self.is_edited)
            .field("has_media", &self.has_media)
            .field(
                "megolm_session_fingerprint",
                &self
                    .megolm_session_fingerprint
                    .as_ref()
                    .map(|_| "MegolmSessionFingerprint(..)"),
            )
            .field("megolm_message_index", &self.megolm_message_index)
            .field(
                "megolm_session_rotation_reason",
                &self.megolm_session_rotation_reason,
            )
            .field(
                "original_json",
                &self.original_json.as_ref().map(|_| "OriginalEventJson(..)"),
            )
            .finish()
    }
}
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineCodeBlock {
    pub language: Option<String>,
    pub body: String,
}
impl fmt::Debug for TimelineCodeBlock {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineCodeBlock")
            .field(
                "language",
                &self.language.as_ref().map(|_| "CodeBlockLanguage(..)"),
            )
            .field("body", &"CodeBlockBody(..)")
            .finish()
    }
}
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineFormattedBody {
    pub html: String,
    pub plain_text: String,
    pub code_blocks: Vec<TimelineCodeBlock>,
}
impl fmt::Debug for TimelineFormattedBody {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineFormattedBody")
            .field("html", &"FormattedHtml(..)")
            .field("plain_text", &"FormattedPlainText(..)")
            .field("code_blocks", &self.code_blocks.len())
            .finish()
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimelineMessageKind {
    #[default]
    Text,
    Emote,
    Notice,
}
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineSpoilerSpan {
    /// Start offset in JavaScript string units for the rendered text source.
    pub start_utf16: usize,
    /// End offset in JavaScript string units for the rendered text source.
    pub end_utf16: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}
impl fmt::Debug for TimelineSpoilerSpan {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineSpoilerSpan")
            .field("start_utf16", &self.start_utf16)
            .field("end_utf16", &self.end_utf16)
            .field("reason", &self.reason.as_ref().map(|_| "SpoilerReason(..)"))
            .finish()
    }
}
/// Rust-owned plain-text link range. The URL itself is the authoritative,
/// Unicode-aware extraction from the message body; React renders anchors at
/// these UTF-16 offsets without re-parsing the text.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineLinkRange {
    pub url: String,
    /// Start offset in JavaScript string units for the rendered body text.
    pub start_utf16: usize,
    /// End offset in JavaScript string units for the rendered body text.
    pub end_utf16: usize,
}
impl fmt::Debug for TimelineLinkRange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineLinkRange")
            .field("url", &"Url(..)")
            .field("start_utf16", &self.start_utf16)
            .field("end_utf16", &self.end_utf16)
            .finish()
    }
}
/// #2341: a composer draft as the timeline will draw it once sent.
///
/// Core builds the event content with the send path's own builder and projects
/// it with the timeline's own message projection, so the fields are exactly the
/// body-rendering fields of the sent message's `TimelineItem`.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ComposerPreview {
    /// Nothing would be sent.
    Empty,
    /// The draft sends as this message.
    Message {
        body: Option<String>,
        message_kind: TimelineMessageKind,
        sender_label: Option<String>,
        spoiler_spans: Vec<TimelineSpoilerSpan>,
        formatted: Option<TimelineFormattedBody>,
        link_ranges: Vec<TimelineLinkRange>,
        mentioned_user_ids: Vec<String>,
        mentions_room: bool,
    },
    /// The draft is a command (`/join`, `/invite`, ...), not a message.
    NotPreviewable,
}
impl fmt::Debug for ComposerPreview {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("Empty"),
            Self::Message {
                message_kind,
                formatted,
                ..
            } => formatter
                .debug_struct("Message")
                .field("message_kind", message_kind)
                .field("body", &"MessageBody(..)")
                .field("formatted", &formatted.is_some())
                .finish_non_exhaustive(),
            Self::NotPreviewable => formatter.write_str("NotPreviewable"),
        }
    }
}
/// Timeline item DTO. Phase 5 concretizes content kinds from the SDK
/// projection; the identity contract is stable from Phase 1.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TimelineNoticeI18nKey {
    #[serde(rename = "timeline.notice.roomCreate")]
    RoomCreate,
    #[serde(rename = "timeline.notice.roomPowerLevels")]
    RoomPowerLevels,
    #[serde(rename = "timeline.notice.roomGuestAccess")]
    RoomGuestAccess,
    #[serde(rename = "timeline.notice.roomEncryption")]
    RoomEncryption,
    #[serde(rename = "timeline.notice.spaceParent")]
    SpaceParent,
    #[serde(rename = "timeline.notice.roomJoinRules")]
    RoomJoinRules,
    #[serde(rename = "timeline.notice.roomHistoryVisibility")]
    RoomHistoryVisibility,
    #[serde(rename = "timeline.notice.roomPinnedEvents")]
    RoomPinnedEvents,
    #[serde(rename = "timeline.notice.roomPinnedEventPinned")]
    RoomPinnedEventPinned,
    #[serde(rename = "timeline.notice.roomPinnedEventUnpinned")]
    RoomPinnedEventUnpinned,
    #[serde(rename = "timeline.notice.profileDisplayNameChanged")]
    ProfileDisplayNameChanged,
    #[serde(rename = "timeline.notice.profileAvatarChanged")]
    ProfileAvatarChanged,
    #[serde(rename = "timeline.notice.profileDisplayNameAndAvatarChanged")]
    ProfileDisplayNameAndAvatarChanged,
    #[serde(rename = "timeline.notice.profileUpdated")]
    ProfileUpdated,
    #[serde(rename = "timeline.notice.roomNameSet")]
    RoomNameSet,
    #[serde(rename = "timeline.notice.roomNameChanged")]
    RoomNameChanged,
    #[serde(rename = "timeline.notice.roomNameRemoved")]
    RoomNameRemoved,
    #[serde(rename = "timeline.notice.roomNameChangedGeneric")]
    RoomNameChangedGeneric,
    #[serde(rename = "timeline.notice.roomTopicSet")]
    RoomTopicSet,
    #[serde(rename = "timeline.notice.roomTopicChanged")]
    RoomTopicChanged,
    #[serde(rename = "timeline.notice.roomTopicRemoved")]
    RoomTopicRemoved,
    #[serde(rename = "timeline.notice.roomAvatarChanged")]
    RoomAvatarChanged,
    #[serde(rename = "timeline.notice.roomAvatarRemoved")]
    RoomAvatarRemoved,
    #[serde(rename = "timeline.notice.roomThirdPartyInvite")]
    RoomThirdPartyInvite,
    #[serde(rename = "timeline.notice.roomUpgraded")]
    RoomUpgraded,
    #[serde(rename = "timeline.notice.malformedEvent")]
    MalformedEvent,
    #[serde(rename = "timeline.notice.unsupportedMessage")]
    UnsupportedMessage,
    #[serde(rename = "timeline.notice.unableToDecrypt")]
    UnableToDecrypt,
    #[serde(rename = "timeline.notice.poll")]
    Poll,
    #[serde(rename = "timeline.notice.liveLocation")]
    LiveLocation,
    #[serde(rename = "timeline.notice.call")]
    Call,
}
/// The classes of state-change notice the reader can hide (#2041).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TimelineNoticeCategory {
    /// A member changed their display name, avatar or room profile.
    #[serde(rename = "profile")]
    Profile,
    /// A member joined, left, was invited, knocked or had a membership update.
    /// A ban or a kick is deliberately not in this class.
    #[serde(rename = "membership")]
    Membership,
}
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineNoticeI18n {
    /// User-authored topic or invitation display name, never an invitation token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement_room_id: Option<String>,
    pub key: TimelineNoticeI18nKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_name: Option<String>,
}
impl fmt::Debug for TimelineNoticeI18n {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineNoticeI18n")
            .field("key", &self.key)
            .field("has_old_name", &self.old_name.is_some())
            .field("has_new_name", &self.new_name.is_some())
            .field("has_value", &self.value.is_some())
            .field(
                "has_replacement_room_id",
                &self.replacement_room_id.is_some(),
            )
            .finish()
    }
}
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineItem {
    pub id: TimelineItemId,
    pub sender: Option<String>,
    #[serde(default)]
    pub sender_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_avatar: Option<AvatarImage>,
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice_i18n: Option<TimelineNoticeI18n>,
    /// #2041: the class of state change a notice row reports, when the
    /// "show room and member changes" preference governs it. Set for a
    /// member's own profile change and for a membership change other than a
    /// ban or a kick; those leave it unset, so they stay visible however the
    /// preference is set.
    ///
    /// It is pure Core bookkeeping — the renderer learns the outcome as
    /// `is_hidden` — so it never crosses the wire.
    #[serde(skip)]
    pub notice_category: Option<TimelineNoticeCategory>,
    #[serde(default)]
    pub message_kind: TimelineMessageKind,
    #[serde(default)]
    pub spoiler_spans: Vec<TimelineSpoilerSpan>,
    pub timestamp_ms: Option<u64>,
    pub in_reply_to_event_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formatted: Option<TimelineFormattedBody>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_quote: Option<ReplyQuote>,
    #[serde(default)]
    pub thread_root: Option<String>,
    #[serde(default)]
    pub thread_summary: Option<ThreadSummaryDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<TimelineMedia>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<TimelinePoll>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_previews: Option<Vec<LinkPreview>>,
    /// #2202: remote GIF URLs projected by Rust ONLY when the opt-in GIF
    /// picker is enabled and the URL host matches the configured provider's
    /// media domain allowlist.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_gifs: Vec<TimelineRemoteGif>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub link_ranges: Vec<TimelineLinkRange>,
    /// User ids this message's `m.mentions` named (#874). The renderer derives
    /// mention pills from the message instead of client-local profile labels,
    /// so the same event renders the same way for every viewer. Empty for
    /// items that are not messages.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentioned_user_ids: Vec<String>,
    /// The message's `m.mentions.room` flag (#1123). The renderer draws the
    /// spec-standard room mention as a pill from the message itself, wherever
    /// it was sent from, exactly as it does for `mentioned_user_ids`.
    #[serde(default)]
    pub mentions_room: bool,
    #[serde(default)]
    pub reactions: Vec<ReactionGroup>,
    #[serde(default)]
    pub can_react: bool,
    #[serde(default)]
    pub is_redacted: bool,
    #[serde(default)]
    pub is_hidden: bool,
    #[serde(default)]
    pub can_redact: bool,
    #[serde(default)]
    pub is_edited: bool,
    #[serde(default)]
    pub can_edit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unable_to_decrypt: Option<TimelineUnableToDecrypt>,
    /// Room-key request presentation state (issue #460): closed stage + code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_state: Option<RoomKeyRequestStateDto>,
    #[serde(default)]
    pub actions: TimelineMessageActions,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send_state: Option<TimelineSendState>,
    /// Rust-owned metadata for the bounded display projection. Canonical
    /// navigation items deliberately leave this unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_metadata: Option<TimelineDisplayMetadata>,
}
/// One allowlisted remote GIF URL projected from a text message (#2202).
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineRemoteGif {
    pub url: String,
    pub provider: koushi_state::GifProviderKind,
    /// `true` when the trimmed message body consists solely of this URL.
    pub standalone: bool,
}

impl fmt::Debug for TimelineRemoteGif {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineRemoteGif")
            .field("url", &"RemoteGifUrl(..)")
            .field("provider", &self.provider)
            .field("standalone", &self.standalone)
            .finish()
    }
}

/// Rust-owned room-key request presentation state for a timeline item
/// (issue #460). Only closed tokens cross the wire.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoomKeyRequestStage {
    Sent,
    Automatic,
    StillWaiting,
    Withheld,
    DecryptionRecovered,
    SendFailed,
}
/// Closed `m.room_key.withheld` codes correlatable from the SDK store
/// (issue #460). The SDK retains exactly these four codes; everything else
/// renders the generic refusal copy.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoomKeyRequestWithheldCode {
    Blacklisted,
    Unverified,
    Unauthorised,
    Unavailable,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomKeyRequestStateDto {
    pub stage: RoomKeyRequestStage,
    pub withheld_code: Option<RoomKeyRequestWithheldCode>,
}
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineUnableToDecrypt {
    pub session_id: Option<String>,
    pub reason: TimelineUnableToDecryptReason,
    pub can_request_keys: bool,
    /// Closed recovery-stage token (issue #478), present while a standard-only
    /// recovery operation is running or settled for this session.
    pub recovery_stage: Option<String>,
    /// Closed terminal-guidance token (issue #478), present when automatic
    /// recovery is exhausted or impossible.
    pub recovery_guidance: Option<String>,
}

// #1979: the session id is a megolm fingerprint, the same class the message
// source already redacts.
impl fmt::Debug for TimelineUnableToDecrypt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineUnableToDecrypt")
            .field(
                "session_id",
                &self.session_id.as_ref().map(|_| "SessionId(..)"),
            )
            .field("reason", &self.reason)
            .field("can_request_keys", &self.can_request_keys)
            .field("recovery_stage", &self.recovery_stage)
            .field("recovery_guidance", &self.recovery_guidance)
            .finish()
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimelineUnableToDecryptReason {
    MissingRoomKey,
    Withheld,
    Malformed,
    Unknown,
}
impl fmt::Debug for TimelineItem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineItem")
            .field("id", &self.id)
            .field("sender", &self.sender.as_ref().map(|_| "UserId(..)"))
            .field(
                "sender_label",
                &self.sender_label.as_ref().map(|_| "SenderLabel(..)"),
            )
            .field(
                "sender_avatar",
                &self.sender_avatar.as_ref().map(|_| "AvatarImage(..)"),
            )
            .field("body", &self.body.as_ref().map(|_| "MessageBody(..)"))
            .field(
                "notice_i18n",
                &self.notice_i18n.as_ref().map(|notice| notice.key),
            )
            .field("message_kind", &self.message_kind)
            .field("spoiler_spans", &self.spoiler_spans.len())
            .field("timestamp_ms", &self.timestamp_ms)
            .field(
                "in_reply_to_event_id",
                &self.in_reply_to_event_id.as_ref().map(|_| "EventId(..)"),
            )
            .field(
                "formatted",
                &self.formatted.as_ref().map(|_| "TimelineFormattedBody(..)"),
            )
            .field(
                "reply_quote",
                &self.reply_quote.as_ref().map(|quote| quote.state.as_str()),
            )
            .field(
                "thread_root",
                &self.thread_root.as_ref().map(|_| "EventId(..)"),
            )
            .field(
                "thread_summary",
                &self.thread_summary.as_ref().map(|_| "ThreadSummary(..)"),
            )
            .field("media", &self.media)
            .field("poll", &self.poll)
            .field(
                "link_previews",
                &self
                    .link_previews
                    .as_ref()
                    .map(|previews| format!("{} preview(s)", previews.len())),
            )
            .field("remote_gifs", &self.remote_gifs.len())
            .field("link_ranges", &self.link_ranges.len())
            .field("reactions", &self.reactions)
            .field("can_react", &self.can_react)
            .field("is_redacted", &self.is_redacted)
            .field("is_hidden", &self.is_hidden)
            .field("can_redact", &self.can_redact)
            .field("is_edited", &self.is_edited)
            .field("can_edit", &self.can_edit)
            .field("unable_to_decrypt", &self.unable_to_decrypt)
            .field("actions", &self.actions)
            .field("send_state", &self.send_state)
            .field(
                "display_metadata",
                &self.display_metadata.as_ref().map(|metadata| metadata.kind),
            )
            .finish()
    }
}
/// #2097: Rust-owned version metadata for a `.md` attachment that belongs to a
/// multi-version chain within the same thread.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct MarkdownDocumentVersion {
    /// 1-based version number in timeline order (`1, 2, ...`).
    pub version: u32,
    /// Event id of the immediately preceding version (`None` for v1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_event_id: Option<String>,
}
impl fmt::Debug for MarkdownDocumentVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MarkdownDocumentVersion")
            .field("version", &self.version)
            .field(
                "previous_event_id",
                &self.previous_event_id.as_ref().map(|_| "EventId(..)"),
            )
            .finish()
    }
}
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineMedia {
    #[serde(default)]
    pub source_revision: u64,
    pub kind: TimelineMediaKind,
    pub filename: String,
    pub source: TimelineMediaSource,
    pub mimetype: Option<String>,
    pub size: Option<u64>,
    pub width: Option<u64>,
    pub height: Option<u64>,
    pub thumbnail: Option<TimelineMediaThumbnail>,
    /// #2097: present when two or more `.md` attachments share the same exact
    /// filename in the same thread (root included).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_version: Option<MarkdownDocumentVersion>,
}
impl fmt::Debug for TimelineMedia {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineMedia")
            .field("kind", &self.kind)
            .field("filename", &"MediaFilename(..)")
            .field("source", &self.source)
            .field("mimetype", &self.mimetype)
            .field("size", &self.size)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("thumbnail", &self.thumbnail)
            .field("document_version", &self.document_version)
            .finish()
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TimelineMediaKind {
    Image,
    File,
    Audio,
    Video,
    Sticker,
}
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineMediaSource {
    pub mxc_uri: String,
    pub encrypted: bool,
    pub encryption_version: Option<String>,
}
impl fmt::Debug for TimelineMediaSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineMediaSource")
            .field("mxc_uri", &"MxcUri(..)")
            .field("encrypted", &self.encrypted)
            .field("encryption_version", &self.encryption_version)
            .finish()
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineMediaThumbnail {
    pub source: TimelineMediaSource,
    pub mimetype: Option<String>,
    pub size: Option<u64>,
    pub width: Option<u64>,
    pub height: Option<u64>,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LinkPreviewState {
    #[default]
    Pending,
    Loading,
    Ready,
    Failed,
    TooLarge,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LinkPreviewImage {
    pub source: TimelineMediaSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u64>,
    #[serde(default)]
    pub thumbnail: AvatarThumbnailState,
}
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct LinkPreview {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<LinkPreviewImage>,
    #[serde(default)]
    pub state: LinkPreviewState,
}
impl fmt::Debug for LinkPreview {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LinkPreview")
            .field("state", &self.state)
            .field("has_image", &self.image.is_some())
            .finish()
    }
}
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ThreadSummaryDto {
    pub reply_count: u32,
    pub latest_event_id: Option<String>,
    pub latest_sender: Option<String>,
    #[serde(default)]
    pub latest_sender_label: Option<String>,
    pub latest_body_preview: Option<String>,
    /// The formulas `latest_body_preview` shows as text; never serialized.
    #[serde(skip)]
    pub latest_preview_formulas: Vec<koushi_state::PreviewFormula>,
    pub latest_timestamp_ms: Option<u64>,
    /// #1259: replies posted since this client last read the thread, derived from the
    /// bundled summary's `reply_count` and a session-scoped read marker. `0` when the
    /// thread is read or has no new remote replies. It is not the homeserver's own
    /// unread count and carries no mention information.
    #[serde(default)]
    pub unread_count: u32,
}

// #1979: boundary DTO; the latest event id, sender and body preview are private.
impl fmt::Debug for ThreadSummaryDto {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ThreadSummaryDto")
            .field("reply_count", &self.reply_count)
            .field(
                "latest_event_id",
                &self.latest_event_id.as_ref().map(|_| "EventId(..)"),
            )
            .field(
                "latest_sender",
                &self.latest_sender.as_ref().map(|_| "UserId(..)"),
            )
            .field(
                "latest_sender_label",
                &self.latest_sender_label.as_ref().map(|_| "SenderLabel(..)"),
            )
            .field(
                "latest_body_preview",
                &self.latest_body_preview.as_ref().map(|_| "MessageBody(..)"),
            )
            .field("latest_timestamp_ms", &self.latest_timestamp_ms)
            .field("unread_count", &self.unread_count)
            .finish()
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TimelineDisplayKind {
    Event,
    ThreadRoot,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineDisplayMetadata {
    pub row_id: String,
    pub kind: TimelineDisplayKind,
    pub content_event_id: Option<String>,
    pub activity_event_id: Option<String>,
    pub display_timestamp_ms: Option<u64>,
    /// #2041: how many consecutive same-kind notices this row stands for. `1`
    /// (or absent on the wire) is an ordinary row. Grouping is display only:
    /// every source event keeps its own row in Core and in the DTO stream, and
    /// the renderer draws the head row alone until the group is expanded.
    #[serde(default, skip_serializing_if = "is_one")]
    pub group_count: u32,
    /// #2041: 0-based position of this row inside its group.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub group_position: u32,
    /// #2041: expansion key, stable while the group grows. `None` for a row
    /// that is not part of a group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
}

fn is_one(value: &u32) -> bool {
    *value == 1
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

impl fmt::Debug for TimelineDisplayMetadata {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineDisplayMetadata")
            .field("row_id", &"RowId(..)")
            .field("kind", &self.kind)
            .field(
                "content_event_id",
                &self.content_event_id.as_ref().map(|_| "EventId(..)"),
            )
            .field(
                "activity_event_id",
                &self.activity_event_id.as_ref().map(|_| "EventId(..)"),
            )
            .field("display_timestamp_ms", &self.display_timestamp_ms)
            // #2041: the expansion key embeds the head event id, so it is
            // redacted like every other identity in this struct.
            .field("group_count", &self.group_count)
            .field("group_position", &self.group_position)
            .field("group_id", &self.group_id.as_ref().map(|_| "GroupId(..)"))
            .finish()
    }
}
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReactionGroup {
    pub key: String,
    /// The true number of senders, never bounded by `sender_preview`.
    pub count: u32,
    pub reacted_by_me: bool,
    pub my_reaction_event_id: Option<String>,
    /// The first senders of this key, naming order as the SDK reported them.
    ///
    /// Never the complete list: Core caps it at
    /// `koushi_core`'s `REACTION_SENDER_PREVIEW_LIMIT`, so a renderer derives
    /// "N more" from `count - sender_preview.len()` instead of inferring a
    /// complete list from the length.
    pub sender_preview: Vec<ReactionSender>,
}
impl fmt::Debug for ReactionGroup {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReactionGroup")
            // A reaction key is free-form sender text, so it is redacted like a
            // body even though it is usually a public emoji (#1878).
            .field("key", &"ReactionKey(..)")
            .field("count", &self.count)
            .field("reacted_by_me", &self.reacted_by_me)
            .field(
                "my_reaction_event_id",
                &self.my_reaction_event_id.as_ref().map(|_| "EventId(..)"),
            )
            .field("sender_preview", &self.sender_preview)
            .finish()
    }
}
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReactionSender {
    pub user_id: String,
    pub display_label: Option<String>,
}
impl fmt::Debug for ReactionSender {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReactionSender")
            .field("user_id", &"UserId(..)")
            .field(
                "display_label",
                &self.display_label.as_ref().map(|_| "SenderLabel(..)"),
            )
            .finish()
    }
}
/// `VectorDiff`-shaped update preserving positional operations so the UI can
/// distinguish prepend pagination from live append/update/remove.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TimelineDiff {
    PushFront { item: TimelineItem },
    PushBack { item: TimelineItem },
    Insert { index: usize, item: TimelineItem },
    Set { index: usize, item: TimelineItem },
    Remove { index: usize },
    Truncate { length: usize },
    Clear,
    Reset { items: Vec<TimelineItem> },
}

#[cfg(test)]
mod tests;
