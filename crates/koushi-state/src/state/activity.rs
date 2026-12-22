use std::fmt;

use serde::{Deserialize, Serialize};

use super::errors::OperationFailureKind;
use super::preview_formula::PreviewFormula;
use super::profile::AvatarImage;

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ActivityState {
    Closed {
        #[serde(default)]
        last_selected_tab: ActivityTab,
    },
    Opening {
        request_id: u64,
        tab: ActivityTab,
    },
    Open {
        active_tab: ActivityTab,
        recent: ActivityStream,
        unread: ActivityStream,
        mark_read: ActivityMarkReadState,
    },
}

impl Default for ActivityState {
    fn default() -> Self {
        Self::Closed {
            last_selected_tab: ActivityTab::Recent,
        }
    }
}

impl ActivityState {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Closed { .. } => "closed",
            Self::Opening { .. } => "opening",
            Self::Open { .. } => "open",
        }
    }
}

impl fmt::Debug for ActivityState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed { last_selected_tab } => formatter
                .debug_struct("ActivityState::Closed")
                .field("last_selected_tab", last_selected_tab)
                .finish(),
            Self::Opening { request_id, tab } => formatter
                .debug_struct("ActivityOpening")
                .field("request_id", request_id)
                .field("tab", tab)
                .finish(),
            Self::Open {
                active_tab,
                recent,
                unread,
                mark_read,
            } => formatter
                .debug_struct("ActivityOpen")
                .field("active_tab", active_tab)
                .field("recent", recent)
                .field("unread", unread)
                .field("mark_read", mark_read)
                .finish(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityTab {
    #[default]
    Recent,
    Unread,
}

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ActivityStream {
    pub rows: Vec<ActivityRow>,
    pub next_batch: Option<String>,
    #[serde(default)]
    pub resolution: ActivityResolutionState,
}

impl fmt::Debug for ActivityStream {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ActivityStream")
            .field("rows", &format_args!("{} row(s)", self.rows.len()))
            .field(
                "next_batch",
                &self.next_batch.as_ref().map(|_| "PageToken(..)"),
            )
            .field("resolution", &self.resolution)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ActivityResolutionState {
    #[default]
    Idle,
    Resolving {
        generation: u64,
        unresolved_room_count: u32,
    },
    Failed {
        generation: u64,
        unresolved_room_count: u32,
        failure_kind: OperationFailureKind,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityRowKind {
    #[default]
    Event,
    RoomUnread,
}

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ActivityRow {
    #[serde(default)]
    pub kind: ActivityRowKind,
    pub room_id: String,
    pub event_id: Option<String>,
    #[serde(default)]
    pub thread_root_event_id: Option<String>,
    #[serde(default)]
    pub sender_id: Option<String>,
    pub room_label: String,
    pub sender_label: Option<String>,
    #[serde(default)]
    pub sender_avatar: Option<AvatarImage>,
    pub preview: Option<String>,
    /// The formulas `preview` shows as text; never serialized.
    #[serde(skip)]
    pub preview_formulas: Vec<PreviewFormula>,
    pub timestamp_ms: u64,
    pub unread: bool,
    pub highlight: bool,
    #[serde(default)]
    pub context_label: String,
}

impl ActivityRow {
    #[expect(
        clippy::too_many_arguments,
        reason = "pre-existing internal signature; grouping its inputs is a separate refactor"
    )]
    pub fn event(
        room_id: String,
        event_id: String,
        sender_id: Option<String>,
        room_label: String,
        sender_label: Option<String>,
        preview: Option<String>,
        timestamp_ms: u64,
        unread: bool,
        highlight: bool,
    ) -> Self {
        Self {
            kind: ActivityRowKind::Event,
            room_id,
            event_id: Some(event_id),
            thread_root_event_id: None,
            sender_id,
            room_label,
            sender_label,
            sender_avatar: None,
            preview,
            preview_formulas: Vec::new(),
            timestamp_ms,
            unread,
            highlight,
            context_label: String::new(),
        }
    }

    pub fn room_unread_placeholder(
        room_id: String,
        room_label: String,
        timestamp_ms: u64,
        highlight: bool,
    ) -> Self {
        Self {
            kind: ActivityRowKind::RoomUnread,
            room_id,
            event_id: None,
            thread_root_event_id: None,
            sender_id: None,
            room_label,
            sender_label: None,
            sender_avatar: None,
            preview: None,
            preview_formulas: Vec::new(),
            timestamp_ms,
            unread: true,
            highlight,
            context_label: String::new(),
        }
    }
}

/// The one Activity row order: newest first, then room id, then event id.
///
/// Living beside [`ActivityRow`] rather than in the producing crate is what
/// keeps it single-sourced: a projection that emits rows and a reducer that
/// normalizes them must agree exactly, or "the rows did not change" becomes
/// false forever and every action re-emits.
pub fn sort_activity_rows(rows: &mut [ActivityRow]) {
    rows.sort_by(|left, right| {
        right
            .timestamp_ms
            .cmp(&left.timestamp_ms)
            .then_with(|| left.room_id.cmp(&right.room_id))
            .then_with(|| left.event_id.cmp(&right.event_id))
    });
}

impl fmt::Debug for ActivityRow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ActivityRow")
            .field("kind", &self.kind)
            .field("room_id", &"RoomId(..)")
            .field("event_id", &self.event_id.as_ref().map(|_| "EventId(..)"))
            .field(
                "thread_root_event_id",
                &self.thread_root_event_id.as_ref().map(|_| "EventId(..)"),
            )
            .field("sender_id", &self.sender_id.as_ref().map(|_| "UserId(..)"))
            .field("room_label", &"RoomLabel(..)")
            .field(
                "sender_label",
                &self.sender_label.as_ref().map(|_| "SenderLabel(..)"),
            )
            .field(
                "sender_avatar",
                &self.sender_avatar.as_ref().map(|_| "AvatarImage(..)"),
            )
            .field("preview", &self.preview.as_ref().map(|_| "Preview(..)"))
            .field("timestamp_ms", &self.timestamp_ms)
            .field("unread", &self.unread)
            .field("highlight", &self.highlight)
            .field(
                "context_label",
                &(!self.context_label.is_empty()).then_some("ContextLabel(..)"),
            )
            .finish()
    }
}

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ActivityMarkReadState {
    #[default]
    Idle,
    Pending {
        request_id: u64,
        target: ActivityMarkReadTarget,
    },
    Failed {
        target: ActivityMarkReadTarget,
        failure_kind: OperationFailureKind,
    },
}

impl fmt::Debug for ActivityMarkReadState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Idle => formatter.write_str("ActivityMarkReadState::Idle"),
            Self::Pending { request_id, target } => formatter
                .debug_struct("ActivityMarkReadPending")
                .field("request_id", request_id)
                .field("target", target)
                .finish(),
            Self::Failed {
                target,
                failure_kind,
            } => formatter
                .debug_struct("ActivityMarkReadFailed")
                .field("target", target)
                .field("kind", failure_kind)
                .finish(),
        }
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ActivityMarkReadTarget {
    Room {
        room_id: String,
        up_to_event_id: String,
    },
    All,
}

impl fmt::Debug for ActivityMarkReadTarget {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Room { .. } => formatter
                .debug_struct("ActivityMarkReadTarget::Room")
                .field("room_id", &"RoomId(..)")
                .field("up_to_event_id", &"EventId(..)")
                .finish(),
            Self::All => formatter.write_str("ActivityMarkReadTarget::All"),
        }
    }
}
