//! The cached summary of one room, patched fact by fact (#2918).
//!
//! A summary outlives the room's timeline: it holds what the list shows and
//! orders by, and no timeline handle, event or media. Each patch reads only
//! what its fact depends on, so a receipt, a rename or a tag never looks at
//! the message history.

use super::{
    MatrixConversationActivity, MatrixDirectTargetsByRoom, MatrixRoomAccessFacts,
    MatrixRoomListRoom, MatrixRoomTags, MatrixUserProfile, PresentLatestEventText, SdkUnreadTrace,
    SdkUnreadTraceLedger,
    activity::{
        ActivityFact, ActivityKnowledge, ActivitySummary, LatestRemoteEvent, RecentActivity,
    },
    cache::{RoomListFact, RoomListProjectionCounters, RoomSignature},
    counts_after_read_marker, effective_room_notification_counts, matrix_parent_space_ids,
    matrix_room_fully_read_event_id, matrix_room_latest_event_facts, matrix_room_list_dm_user_ids,
    matrix_room_listen_to_latest_event, matrix_room_member_display, matrix_room_name_placeholder,
    matrix_room_private_read_receipt_event_id, matrix_room_tags, newest_conversation_activity,
    trace_sdk_unread_snapshot,
};
use matrix_sdk::{latest_events::LatestEventValue, ruma::OwnedEventId};
use std::{
    collections::{BTreeMap, BTreeSet},
    mem::size_of,
};

/// The facts a summary is made of. The others live next to it.
const SUMMARY_FACTS: [RoomListFact; 5] = [
    RoomListFact::Membership,
    RoomListFact::Profiles,
    RoomListFact::SpaceRelations,
    RoomListFact::Receipts,
    RoomListFact::LatestEvents,
];

pub(super) struct CachedRoom {
    pub(super) room: MatrixRoomListRoom,
    pub(super) profiles: BTreeMap<String, MatrixUserProfile>,
    pub(super) notification_mode: Option<koushi_state::RoomNotificationMode>,
    pub(super) signature: RoomSignature,
    pub(super) access: MatrixRoomAccessFacts,
    pub(super) fully_read_event_id: Option<String>,
    pub(super) private_read_receipt_event_id: Option<String>,
    activity: ActivitySummary,
    /// Activity of the SDK's latest event, which may be a local echo.
    latest_activity: Option<MatrixConversationActivity>,
    /// Whether the preview shows an event of the server, whose sender label
    /// follows the room's members.
    latest_is_remote: bool,
    /// The last conversation event of the server that the SDK's latest event
    /// was, or has passed if that is a sticker. A local echo shown in between
    /// does not change it.
    latest_remote_event_id: Option<String>,
    latest_state: LatestEventState,
}

/// How far the preview follows the SDK's latest event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LatestEventState {
    /// Never projected.
    Unknown,
    /// Shows the value of the signature.
    Projected,
    /// The value is an edit whose message was not found. Older history may
    /// bring it without the SDK's value changing, so the next change of the
    /// room looks again.
    OriginalMissing,
    /// The SDK has no latest event.
    Absent,
}

/// What one wake says about one room.
pub(super) struct RoomPatch<'a> {
    pub(super) present: PresentLatestEventText,
    pub(super) facts: &'a BTreeSet<RoomListFact>,
    pub(super) activity: Option<&'a RecentActivity>,
    pub(super) activity_lost: bool,
    /// Events the SDK decrypted late.
    pub(super) decrypted: &'a [OwnedEventId],
    pub(super) decryption_reports_lost: bool,
}

impl CachedRoom {
    /// A summary that knows nothing yet. Every fact must be patched next.
    pub(super) fn unknown(
        room_id: &str,
        signature: RoomSignature,
        access: MatrixRoomAccessFacts,
    ) -> Self {
        Self {
            room: MatrixRoomListRoom {
                display_name_placeholder: None,
                room_id: room_id.to_owned(),
                display_name: room_id.to_owned(),
                avatar_mxc_uri: None,
                is_dm: false,
                dm_user_ids: Vec::new(),
                tags: MatrixRoomTags::default(),
                unread_count: 0,
                notification_count: 0,
                highlight_count: 0,
                marked_unread: false,
                recency_stamp: None,
                conversation_activity: None,
                latest_event: None,
                parent_space_ids: Vec::new(),
                is_encrypted: false,
                joined_members: 0,
            },
            profiles: BTreeMap::new(),
            notification_mode: None,
            signature,
            access,
            fully_read_event_id: None,
            private_read_receipt_event_id: None,
            activity: ActivitySummary::default(),
            latest_activity: None,
            latest_is_remote: false,
            latest_remote_event_id: None,
            latest_state: LatestEventState::Unknown,
        }
    }

    pub(super) fn activity_knowledge(&self) -> ActivityKnowledge {
        self.activity.knowledge()
    }

    /// Whether the preview lacks a message that older history may bring while
    /// the SDK's latest event stays the same.
    pub(super) fn latest_original_missing(&self) -> bool {
        self.latest_state == LatestEventState::OriginalMissing
    }

    /// Bring the summary up to date with one wake. `current` is the signature
    /// taken before the first await of this wake: a change that lands during
    /// the patch stays visible to the next one.
    pub(super) async fn patch(
        &mut self,
        room: &matrix_sdk::Room,
        current: Option<&RoomSignature>,
        patch: RoomPatch<'_>,
        direct_targets_by_room: Option<&MatrixDirectTargetsByRoom>,
        ledger: &mut SdkUnreadTraceLedger,
        counters: &mut RoomListProjectionCounters,
    ) {
        let facts = patch.facts;
        if facts.iter().any(|fact| SUMMARY_FACTS.contains(fact)) {
            counters.room_projections = counters.room_projections.saturating_add(1);
        }
        if let Some(activity) = patch.activity {
            self.activity.apply(activity);
        }
        if patch.activity_lost {
            self.activity.distrust();
        }
        self.activity.decrypted(patch.decrypted);
        if patch.decryption_reports_lost {
            self.activity.decryption_reports_lost();
        }

        let patch_latest_event = facts.contains(&RoomListFact::LatestEvents)
            || (!facts.is_empty() && self.latest_original_missing());
        let no_conversation_ms = if patch_latest_event {
            self.patch_latest_event(room, current, patch.present, counters)
                .await
        } else {
            None
        };
        if facts.contains(&RoomListFact::Profiles) {
            self.patch_profile(room, counters).await;
        }
        if facts.contains(&RoomListFact::Membership) {
            self.patch_members(room, counters).await;
        }
        if [
            RoomListFact::Profiles,
            RoomListFact::Membership,
            RoomListFact::DirectTargets,
        ]
        .iter()
        .any(|fact| facts.contains(fact))
        {
            let (is_dm, dm_user_ids, profiles) =
                project_room_direct_fields(room, direct_targets_by_room, counters).await;
            self.room.is_dm = is_dm;
            self.room.dm_user_ids = dm_user_ids;
            self.profiles = profiles;
        }
        if facts.contains(&RoomListFact::SpaceRelations) {
            counters.state_reads = counters.state_reads.saturating_add(1);
            self.room.parent_space_ids = matrix_parent_space_ids(room).await;
        }
        if facts.contains(&RoomListFact::Receipts) {
            counters.receipt_reads = counters.receipt_reads.saturating_add(2);
            self.fully_read_event_id = matrix_room_fully_read_event_id(room).await;
            self.private_read_receipt_event_id =
                matrix_room_private_read_receipt_event_id(room).await;
        }

        let touched = !facts.is_empty() || patch.activity.is_some();
        match self.activity.knowledge() {
            ActivityKnowledge::Unresolved => self.resolve_activity(room).await,
            ActivityKnowledge::Failed if touched => self.resolve_activity(room).await,
            _ => {}
        }
        if let Some(timestamp_ms) = no_conversation_ms {
            self.latest_remote_event_id = self
                .activity
                .newest_readable_until(timestamp_ms)
                .map(ToString::to_string);
        }
        self.room.conversation_activity =
            newest_conversation_activity(self.activity.newest(), self.latest_activity);

        if facts.contains(&RoomListFact::Receipts) || patch_latest_event {
            self.recount(room, ledger);
        }
        if let Some(current) = current {
            for fact in facts {
                self.signature.adopt(*fact, current);
            }
        }
    }

    /// Returns the time of a new latest event that is no conversation.
    async fn patch_latest_event(
        &mut self,
        room: &matrix_sdk::Room,
        current: Option<&RoomSignature>,
        present: PresentLatestEventText,
        counters: &mut RoomListProjectionCounters,
    ) -> Option<u64> {
        self.room.recency_stamp = room.recency_stamp().map(Into::into);
        matrix_room_listen_to_latest_event(room).await;
        let unchanged = current.is_some_and(|current| current.latest_event_is(&self.signature));
        if unchanged
            && matches!(
                self.latest_state,
                LatestEventState::Projected | LatestEventState::Absent
            )
        {
            return None;
        }
        let value = room.latest_event();
        let is_absent = value.is_none();
        let raw = match &value {
            LatestEventValue::Remote(event) => Some((
                event.event_id().map(ToString::to_string),
                event
                    .timestamp()
                    .map_or(0, |timestamp| u64::from(timestamp.get())),
            )),
            _ => None,
        };
        self.latest_is_remote = raw.is_some();
        let previous = self
            .room
            .latest_event
            .take()
            .filter(|previous| !self.activity.is_withdrawn(&previous.event_id));
        let facts = matrix_room_latest_event_facts(
            room,
            value,
            previous.as_ref(),
            present,
            &mut counters.profile_lookups,
        )
        .await;
        if !unchanged {
            self.activity
                .history_changed(is_absent && self.latest_state == LatestEventState::Projected);
        }
        // An edit keeps the identity of its message, and does not say which
        // that is if the message is missing. An event that is no conversation,
        // such as a sticker, has no summary and speaks for itself.
        let remote = raw.filter(|_| !facts.original_missing).and_then(
            |(event_id, timestamp_ms)| match &facts.summary {
                Some(latest) => Some((latest.event_id.clone(), latest.timestamp_ms)),
                None => Some((event_id?, timestamp_ms)),
            },
        );
        let is_conversation = facts.activity.is_some();
        if (is_absent || remote.is_some())
            && let Some(previous) = self.latest_remote_event_id.take()
        {
            self.activity.latest_event_moved(
                &previous,
                remote
                    .as_ref()
                    .map(|(event_id, timestamp_ms)| LatestRemoteEvent {
                        event_id,
                        timestamp_ms: *timestamp_ms,
                        is_conversation,
                    }),
            );
        }
        let mut no_conversation_ms = None;
        match remote {
            Some((event_id, _)) if is_conversation => self.latest_remote_event_id = Some(event_id),
            Some((_, timestamp_ms)) => no_conversation_ms = Some(timestamp_ms),
            None => {}
        }
        self.latest_state = if is_absent {
            LatestEventState::Absent
        } else if facts.original_missing {
            LatestEventState::OriginalMissing
        } else {
            LatestEventState::Projected
        };
        self.room.latest_event = facts.summary;
        self.latest_activity = facts.activity;
        no_conversation_ms
    }

    async fn patch_profile(
        &mut self,
        room: &matrix_sdk::Room,
        counters: &mut RoomListProjectionCounters,
    ) {
        let name = room.cached_display_name();
        self.room.display_name_placeholder = name.as_ref().and_then(matrix_room_name_placeholder);
        self.room.display_name = name
            .map(|name| name.to_string())
            .unwrap_or_else(|| self.room.room_id.clone());
        self.room.avatar_mxc_uri = room.avatar_url().map(|uri| uri.to_string());
        counters.state_reads = counters.state_reads.saturating_add(1);
        self.room.tags = matrix_room_tags(room).await;
        self.room.is_encrypted = room
            .latest_encryption_state()
            .await
            .map(|state| state.is_encrypted())
            .unwrap_or(false);
    }

    async fn patch_members(
        &mut self,
        room: &matrix_sdk::Room,
        counters: &mut RoomListProjectionCounters,
    ) {
        self.room.joined_members = room.joined_members_count();
        if !self.latest_is_remote {
            return;
        }
        let Some(latest_event) = self.room.latest_event.as_mut() else {
            return;
        };
        let Some(sender) = latest_event
            .sender_id
            .as_deref()
            .and_then(|sender| matrix_sdk::ruma::UserId::parse(sender).ok())
        else {
            return;
        };
        (
            latest_event.sender_label,
            latest_event.sender_avatar_mxc_uri,
        ) = matrix_room_member_display(room, &sender, &mut counters.profile_lookups).await;
    }

    async fn resolve_activity(&mut self, room: &matrix_sdk::Room) {
        if let Some(fact) = self.latest_event_as_newest_activity(room) {
            self.activity.resolve_with(fact);
        } else {
            self.activity.resolve_from_history(room).await;
        }
    }

    /// In a room that is known to be unencrypted, the SDK's latest event is
    /// the newest conversation event. It is resident from the start, so a
    /// session need not read the history of such a room at all. In an
    /// encrypted room a message that cannot be read may be newer.
    fn latest_event_as_newest_activity(&self, room: &matrix_sdk::Room) -> Option<ActivityFact> {
        let latest_event = self.room.latest_event.as_ref()?;
        let encryption = room.encryption_state();
        if !self.latest_is_remote
            || encryption.is_unknown()
            || encryption.is_encrypted()
            || self.activity.is_withdrawn(&latest_event.event_id)
        {
            return None;
        }
        Some(ActivityFact::new(
            matrix_sdk::ruma::EventId::parse(&latest_event.event_id).ok()?,
            self.latest_activity?,
        ))
    }

    /// Counts are resident in the SDK; the read markers may overrule them.
    fn recount(&mut self, room: &matrix_sdk::Room, ledger: &mut SdkUnreadTraceLedger) {
        let marked_unread = room.is_marked_unread();
        let unread_messages = room.num_unread_messages();
        let (notification_count, highlight_count) = effective_room_notification_counts(room);
        if unread_messages > 0 || notification_count > 0 || highlight_count > 0 || marked_unread {
            trace_sdk_unread_snapshot(
                ledger,
                &self.room.room_id,
                SdkUnreadTrace {
                    unread_messages,
                    unread_count: unread_messages,
                    notification_count,
                    highlight_count,
                    marked_unread,
                    latest_event: &self.room.latest_event,
                    fully_read_event_id: self.fully_read_event_id.as_deref(),
                    private_read_receipt_event_id: self.private_read_receipt_event_id.as_deref(),
                    recency_stamp_present: self.room.recency_stamp.is_some(),
                    conversation_activity: self.room.conversation_activity,
                },
            );
        } else {
            ledger.forget(&self.room.room_id);
        }
        self.room.marked_unread = marked_unread;
        (
            self.room.unread_count,
            self.room.notification_count,
            self.room.highlight_count,
        ) = counts_after_read_marker(
            (unread_messages, notification_count, highlight_count),
            marked_unread,
            &self.room.latest_event,
            [
                &self.fully_read_event_id,
                &self.private_read_receipt_event_id,
            ],
        );
    }

    /// Bytes this summary retains. The presented text is the part that depends
    /// on what people wrote, and its length is bounded.
    pub(super) fn retained_bytes(&self) -> usize {
        fn text(value: &Option<String>) -> usize {
            value.as_ref().map_or(0, String::capacity)
        }
        let room = &self.room;
        let latest_event = room.latest_event.as_ref().map_or(0, |latest| {
            latest.event_id.capacity()
                + [
                    &latest.sender_id,
                    &latest.sender_label,
                    &latest.sender_avatar_mxc_uri,
                    &latest.preview,
                    &latest.message_text,
                    &latest.event_type,
                    &latest.relation_type,
                    &latest.relation_event_id,
                    &latest.thread_root_event_id,
                ]
                .into_iter()
                .map(text)
                .sum::<usize>()
                + latest
                    .preview_formulas
                    .iter()
                    .map(|formula| size_of_val(formula) + formula.tex.capacity())
                    .sum::<usize>()
        });
        size_of::<Self>()
            + room.room_id.capacity()
            + room.display_name.capacity()
            + text(&room.avatar_mxc_uri)
            + room
                .dm_user_ids
                .iter()
                .chain(&room.parent_space_ids)
                .map(|id| size_of::<String>() + id.capacity())
                .sum::<usize>()
            + latest_event
            + self
                .profiles
                .iter()
                .map(|(user_id, profile)| {
                    size_of_val(profile) + size_of::<String>() + 2 * user_id.capacity()
                })
                .sum::<usize>()
            + text(&self.fully_read_event_id)
            + text(&self.private_read_receipt_event_id)
            + text(&self.latest_remote_event_id)
            + self.signature.heap_bytes()
            + self.activity.heap_bytes()
    }
}

pub(super) async fn project_room_direct_fields(
    room: &matrix_sdk::Room,
    direct_targets_by_room: Option<&MatrixDirectTargetsByRoom>,
    counters: &mut RoomListProjectionCounters,
) -> (bool, Vec<String>, BTreeMap<String, MatrixUserProfile>) {
    let is_dm = match direct_targets_by_room {
        Some(direct_targets_by_room) => {
            direct_targets_by_room.contains_key(room.room_id().as_str())
        }
        None => {
            if !room.direct_targets().is_empty() {
                true
            } else {
                room.is_direct().await.unwrap_or_else(|_| room.is_dm())
            }
        }
    };
    let empty_direct_targets_by_room = BTreeMap::new();
    let dm_targets_by_room = if is_dm {
        direct_targets_by_room.unwrap_or(&empty_direct_targets_by_room)
    } else {
        &empty_direct_targets_by_room
    };
    let mut profiles = BTreeMap::new();
    let dm_user_ids =
        matrix_room_list_dm_user_ids(room, dm_targets_by_room, is_dm, &mut profiles, counters)
            .await;
    (is_dm, dm_user_ids, profiles)
}
