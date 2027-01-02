use super::{
    MatrixDirectTargetsByRoom, MatrixInvitePreview, MatrixRoomAccessFacts, MatrixRoomListSnapshot,
    MatrixRoomListSpace, MatrixUserProfile, PresentLatestEventText, SdkUnreadTraceLedger,
    activity::{ActivityKnowledge, RecentActivity},
    matrix_invite_previews_from_rooms, matrix_parent_space_ids, matrix_room_access_facts,
    matrix_room_fully_read_event_id, matrix_room_join_rule_or_default,
    matrix_room_private_read_receipt_event_id, matrix_room_tags, matrix_space_child_room_ids,
    matrix_space_member_user_ids_no_sync, matrix_space_order, normalized_room_topic,
    summary::{CachedRoom, RoomPatch, project_room_direct_fields},
};
use futures_util::{FutureExt, Stream, StreamExt};
use matrix_sdk::notification_settings::NotificationSettings;
use matrix_sdk::ruma::{OwnedEventId, events::push_rules::PushRulesEventContent, push::Ruleset};
use std::{
    collections::{BTreeMap, BTreeSet},
    hash::{DefaultHasher, Hasher},
    pin::Pin,
};

/// Content-free counters for one account's room-list projection cache.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RoomListProjectionCounters {
    pub room_projections: u64,
    pub space_projections: u64,
    pub invite_projections: u64,
    pub access_projections: u64,
    pub membership_enumerations: u64,
    pub profile_lookups: u64,
    pub receipt_reads: u64,
    pub state_reads: u64,
}

impl RoomListProjectionCounters {
    pub fn total_room_and_space_projections(&self) -> u64 {
        self.room_projections.saturating_add(self.space_projections)
    }
}

/// Facts a room-list projection entry can depend on. Invalidation names the
/// affected fact explicitly so the observer never has to rebuild unrelated
/// rooms.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum RoomListFact {
    Membership,
    Profiles,
    SpaceRelations,
    SpaceOrder,
    Access,
    DirectTargets,
    NotificationRules,
    Receipts,
    LatestEvents,
}

/// Per-wake invalidation hints from the entries and base room-update streams.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RoomListProjectionInvalidation {
    /// Unknown/reset/lag: rebuild every fact for every current entry.
    pub full: bool,
    /// Entries-stream wake hints. A room is rebuilt only when its cheap
    /// current signature differs from the cached one (or it is new), which
    /// makes reorders and already-covered stream duplicates free.
    pub observed_rooms: BTreeSet<String>,
    /// Explicitly invalidated facts per room.
    pub room_facts: BTreeMap<String, BTreeSet<RoomListFact>>,
    /// Account-wide fact invalidations.
    pub global_facts: BTreeSet<RoomListFact>,
    /// Space room ids whose membership/create/power-level change can alter
    /// referencing rooms' parent-Space facts. The observer resolves these to
    /// explicit `SpaceRelations` invalidations for referencing rooms.
    pub space_relation_roots: BTreeSet<String>,
    /// The conversation events that syncs brought or withdrew, per room.
    pub activity: BTreeMap<String, RecentActivity>,
    /// Syncs were missed, so what the summaries know about conversation
    /// activity may be wrong.
    pub activity_lost: bool,
}

impl RoomListProjectionInvalidation {
    pub fn full_rebuild() -> Self {
        Self {
            full: true,
            ..Self::default()
        }
    }

    pub fn mark_full(&mut self) {
        self.full = true;
    }

    /// Syncs were missed: rebuild everything, and ask the history once for
    /// each room's newest conversation event.
    pub fn mark_lagged(&mut self) {
        self.full = true;
        self.activity_lost = true;
        self.activity.clear();
    }

    /// Note the conversation events of one sync, in the order syncs arrive.
    pub fn observe_timeline(
        &mut self,
        room_id: &str,
        limited: bool,
        events: &[matrix_sdk::deserialized_responses::TimelineEvent],
    ) {
        let mut observed = RecentActivity::default();
        observed.observe(limited, events);
        if !observed.is_empty() {
            self.activity
                .entry(room_id.to_owned())
                .or_default()
                .append(&observed);
        }
    }

    pub fn invalidate_room(&mut self, room_id: &str, fact: RoomListFact) {
        self.room_facts
            .entry(room_id.to_owned())
            .or_default()
            .insert(fact);
    }

    pub fn invalidate_room_all_facts(&mut self, room_id: &str) {
        let facts = self.room_facts.entry(room_id.to_owned()).or_default();
        facts.extend([
            RoomListFact::Membership,
            RoomListFact::Profiles,
            RoomListFact::SpaceRelations,
            RoomListFact::SpaceOrder,
            RoomListFact::Access,
            RoomListFact::DirectTargets,
            RoomListFact::NotificationRules,
            RoomListFact::Receipts,
            RoomListFact::LatestEvents,
        ]);
    }

    pub fn invalidate_global(&mut self, fact: RoomListFact) {
        self.global_facts.insert(fact);
    }

    pub fn invalidate_space_relation_root(&mut self, room_id: &str) {
        self.space_relation_roots.insert(room_id.to_owned());
    }

    pub fn merge(&mut self, other: &Self) {
        self.full |= other.full;
        self.observed_rooms
            .extend(other.observed_rooms.iter().cloned());
        self.global_facts.extend(other.global_facts.iter().copied());
        self.space_relation_roots
            .extend(other.space_relation_roots.iter().cloned());
        for (room_id, facts) in &other.room_facts {
            self.room_facts
                .entry(room_id.clone())
                .or_default()
                .extend(facts.iter().copied());
        }
        if other.activity_lost {
            self.activity_lost = true;
            self.activity.clear();
        }
        for (room_id, activity) in &other.activity {
            self.activity
                .entry(room_id.clone())
                .or_default()
                .append(activity);
        }
    }
}

pub struct RoomListProjectionResult {
    pub snapshot: MatrixRoomListSnapshot,
    pub access_facts: BTreeMap<String, MatrixRoomAccessFacts>,
}

struct NotificationContext {
    settings: NotificationSettings,
    rules: Ruleset,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct RoomSignature {
    state: matrix_sdk::RoomState,
    is_space: bool,
    cached_display_name: Option<String>,
    avatar_url: Option<String>,
    name: Option<String>,
    topic: Option<String>,
    join_rule: Option<String>,
    history_visibility: String,
    encryption_state: String,
    recency_stamp: Option<u64>,
    joined_members_count: u64,
    are_members_synced: bool,
    unread_messages: u64,
    server_notifications: (u64, u64),
    read_receipts: matrix_sdk_base::read_receipts::ReadReceipts,
    marked_unread: bool,
    is_favourite: bool,
    is_low_priority: bool,
    direct_targets: Vec<String>,
    latest_event: LatestEventSignature,
    heroes: Vec<(String, Option<String>, Option<String>)>,
}

impl RoomSignature {
    fn changed_facts(&self, other: &Self) -> BTreeSet<RoomListFact> {
        let mut facts = BTreeSet::new();
        if self.direct_targets != other.direct_targets {
            facts.insert(RoomListFact::DirectTargets);
        }
        if self.join_rule != other.join_rule || self.history_visibility != other.history_visibility
        {
            facts.insert(RoomListFact::Access);
        }
        if self.state != other.state
            || self.is_space != other.is_space
            || self.joined_members_count != other.joined_members_count
            || self.are_members_synced != other.are_members_synced
            || self.heroes != other.heroes
        {
            facts.insert(RoomListFact::Membership);
        }
        if self.cached_display_name != other.cached_display_name
            || self.avatar_url != other.avatar_url
            || self.name != other.name
            || self.topic != other.topic
            || self.is_favourite != other.is_favourite
            || self.is_low_priority != other.is_low_priority
            || self.heroes != other.heroes
            || self.encryption_state != other.encryption_state
        {
            facts.insert(RoomListFact::Profiles);
        }
        if self.unread_messages != other.unread_messages
            || self.server_notifications != other.server_notifications
            || self.read_receipts != other.read_receipts
            || self.marked_unread != other.marked_unread
        {
            facts.insert(RoomListFact::Receipts);
        }
        if self.recency_stamp != other.recency_stamp || self.latest_event != other.latest_event {
            facts.insert(RoomListFact::LatestEvents);
        }
        if self != other && facts.is_empty() {
            facts.insert(RoomListFact::Profiles);
        }
        facts
    }

    fn update_access_from(&mut self, current: &Self) {
        self.join_rule = current.join_rule.clone();
        self.history_visibility = current.history_visibility.clone();
    }

    /// Mark one fact as projected from `current`. Every field that
    /// [`Self::changed_facts`] compares for the fact is taken, and no other:
    /// a concurrent change of another fact stays visible.
    pub(super) fn adopt(&mut self, fact: RoomListFact, current: &Self) {
        match fact {
            RoomListFact::DirectTargets => {
                self.direct_targets = current.direct_targets.clone();
            }
            RoomListFact::Access => self.update_access_from(current),
            RoomListFact::Membership => {
                self.state = current.state;
                self.is_space = current.is_space;
                self.joined_members_count = current.joined_members_count;
                self.are_members_synced = current.are_members_synced;
                self.heroes = current.heroes.clone();
            }
            RoomListFact::Profiles => {
                self.cached_display_name = current.cached_display_name.clone();
                self.avatar_url = current.avatar_url.clone();
                self.name = current.name.clone();
                self.topic = current.topic.clone();
                self.is_favourite = current.is_favourite;
                self.is_low_priority = current.is_low_priority;
                self.encryption_state = current.encryption_state.clone();
            }
            RoomListFact::Receipts => {
                self.unread_messages = current.unread_messages;
                self.server_notifications = current.server_notifications;
                self.read_receipts = current.read_receipts.clone();
                self.marked_unread = current.marked_unread;
            }
            RoomListFact::LatestEvents => {
                self.recency_stamp = current.recency_stamp;
                self.latest_event = current.latest_event;
            }
            RoomListFact::SpaceRelations
            | RoomListFact::SpaceOrder
            | RoomListFact::NotificationRules => {}
        }
    }

    pub(super) fn latest_event_is(&self, other: &Self) -> bool {
        self.latest_event == other.latest_event
    }

    /// Heap bytes this signature retains.
    pub(super) fn heap_bytes(&self) -> usize {
        let text = |value: &Option<String>| value.as_ref().map_or(0, String::capacity);
        [
            &self.cached_display_name,
            &self.avatar_url,
            &self.name,
            &self.topic,
            &self.join_rule,
        ]
        .into_iter()
        .map(text)
        .sum::<usize>()
            + self.history_visibility.capacity()
            + self.encryption_state.capacity()
            + self
                .direct_targets
                .iter()
                .map(|target| std::mem::size_of::<String>() + target.capacity())
                .sum::<usize>()
            + self
                .heroes
                .iter()
                .map(|hero| {
                    std::mem::size_of_val(hero) + hero.0.capacity() + text(&hero.1) + text(&hero.2)
                })
                .sum::<usize>()
    }
}

/// Tells one value of the SDK's latest event from another without keeping it:
/// an edit, a decryption and a redaction all keep the event ID, and the value
/// itself holds the message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct LatestEventSignature {
    kind: &'static str,
    bytes: usize,
    digest: u64,
}

pub(super) fn latest_event_signature(
    value: &matrix_sdk::latest_events::LatestEventValue,
) -> LatestEventSignature {
    use matrix_sdk::latest_events::LatestEventValue;
    let kind = match value {
        LatestEventValue::None => "none",
        LatestEventValue::Remote(_) => "remote",
        LatestEventValue::RemoteInvite { .. } => "remote_invite",
        LatestEventValue::LocalIsSending(_) => "local_is_sending",
        LatestEventValue::LocalHasBeenSent { .. } => "local_has_been_sent",
        LatestEventValue::LocalCannotBeSent(_) => "local_cannot_be_sent",
    };
    let payload = serde_json::to_vec(value).unwrap_or_default();
    let mut hasher = DefaultHasher::new();
    hasher.write(&payload);
    LatestEventSignature {
        kind,
        bytes: payload.len(),
        digest: hasher.finish(),
    }
}

pub(super) fn room_signature(room: &matrix_sdk::Room) -> RoomSignature {
    let info = room.clone_info();
    let mut direct_targets = room
        .direct_targets()
        .into_iter()
        .map(|target| target.to_string())
        .collect::<Vec<_>>();
    direct_targets.sort();
    RoomSignature {
        state: room.state(),
        is_space: room.is_space(),
        cached_display_name: room.cached_display_name().map(|name| name.to_string()),
        avatar_url: room.avatar_url().map(|uri| uri.to_string()),
        name: info.name().map(ToOwned::to_owned),
        topic: info.topic().map(ToOwned::to_owned),
        join_rule: info.join_rule().map(|rule| format!("{rule:?}")),
        history_visibility: format!("{:?}", info.history_visibility_or_default()),
        encryption_state: format!("{:?}", info.encryption_state()),
        recency_stamp: room.recency_stamp().map(Into::into),
        joined_members_count: info.joined_members_count(),
        are_members_synced: info.are_members_synced(),
        unread_messages: room.num_unread_messages(),
        server_notifications: {
            let counts = room.unread_notification_counts();
            (counts.notification_count, counts.highlight_count)
        },
        read_receipts: room.read_receipts(),
        marked_unread: room.is_marked_unread(),
        is_favourite: room.is_favourite(),
        is_low_priority: room.is_low_priority(),
        direct_targets,
        latest_event: latest_event_signature(&room.latest_event()),
        heroes: info
            .heroes()
            .iter()
            .map(|hero| {
                (
                    hero.user_id.to_string(),
                    hero.display_name.clone(),
                    hero.avatar_url.as_ref().map(ToString::to_string),
                )
            })
            .collect(),
    }
}

struct CachedSpace {
    space: MatrixRoomListSpace,
    complete_members: bool,
    notification_mode: Option<koushi_state::RoomNotificationMode>,
    signature: RoomSignature,
    access: MatrixRoomAccessFacts,
}

struct CachedInvite {
    invite: MatrixInvitePreview,
    signature: RoomSignature,
}

/// Account-owned reusable per-room room-list facts.
pub struct RoomListProjectionState {
    present: PresentLatestEventText,
    rooms: BTreeMap<String, CachedRoom>,
    spaces: BTreeMap<String, CachedSpace>,
    invites: BTreeMap<String, CachedInvite>,
    notification_context: Option<NotificationContext>,
    notification_context_loaded: bool,
    direct_targets_by_room: Option<MatrixDirectTargetsByRoom>,
    counters: RoomListProjectionCounters,
    decryption_reports: Option<DecryptionReports>,
}

/// What the summaries of one session hold, without naming a room.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RoomListSummaryMemory {
    pub rooms: u64,
    pub retained_bytes: u64,
    /// Rooms by what is known about their newest conversation event.
    pub activity_known: u64,
    pub activity_proven_empty: u64,
    pub activity_behind_gap: u64,
    pub activity_beyond_limit: u64,
    /// Unresolved, or the last read failed.
    pub activity_unknown: u64,
}

type DecryptionReports = Pin<
    Box<
        dyn Stream<
                Item = Result<
                    matrix_sdk::event_cache::RedecryptorReport,
                    matrix_sdk::event_cache::BroadcastStreamRecvError,
                >,
            > + Send,
    >,
>;

impl RoomListProjectionState {
    /// `present` makes what the summaries keep of a message's text.
    pub fn new(present: PresentLatestEventText) -> Self {
        Self {
            present,
            rooms: BTreeMap::new(),
            spaces: BTreeMap::new(),
            invites: BTreeMap::new(),
            notification_context: None,
            notification_context_loaded: false,
            direct_targets_by_room: None,
            counters: RoomListProjectionCounters::default(),
            decryption_reports: None,
        }
    }

    pub fn memory(&self) -> RoomListSummaryMemory {
        let mut memory = RoomListSummaryMemory::default();
        for cached in self.rooms.values() {
            memory.rooms += 1;
            memory.retained_bytes += cached.retained_bytes() as u64;
            *match cached.activity_knowledge() {
                ActivityKnowledge::Known => &mut memory.activity_known,
                ActivityKnowledge::ProvenEmpty => &mut memory.activity_proven_empty,
                ActivityKnowledge::Gap => &mut memory.activity_behind_gap,
                ActivityKnowledge::Limit => &mut memory.activity_beyond_limit,
                ActivityKnowledge::Unresolved | ActivityKnowledge::Failed => {
                    &mut memory.activity_unknown
                }
            } += 1;
        }
        memory
    }

    /// The events decrypted late since the last projection, per room, and
    /// whether some reports were lost.
    fn take_late_decryptions(
        &mut self,
        joined_rooms: &[matrix_sdk::Room],
    ) -> (BTreeMap<String, Vec<OwnedEventId>>, bool) {
        let mut decrypted: BTreeMap<String, Vec<OwnedEventId>> = BTreeMap::new();
        let mut lost = false;
        if self.decryption_reports.is_none() {
            self.decryption_reports = joined_rooms.first().and_then(|room| {
                let client = room.client();
                let reports = client.event_cache()?.subscribe_to_decryption_reports();
                Some(Box::pin(reports) as DecryptionReports)
            });
        }
        if let Some(reports) = self.decryption_reports.as_mut() {
            while let Some(Some(report)) = reports.next().now_or_never() {
                match report {
                    Ok(matrix_sdk::event_cache::RedecryptorReport::ResolvedUtds {
                        room_id,
                        events,
                    }) => decrypted
                        .entry(room_id.to_string())
                        .or_default()
                        .extend(events),
                    // The SDK retries after these, and reports what it decrypts.
                    Ok(_) => {}
                    Err(_) => lost = true,
                }
            }
        }
        (decrypted, lost)
    }

    pub fn counters(&self) -> RoomListProjectionCounters {
        self.counters
    }

    pub fn reset_counters(&mut self) {
        self.counters = RoomListProjectionCounters::default();
    }

    pub fn cached_entry_count(&self) -> usize {
        self.rooms.len() + self.spaces.len() + self.invites.len()
    }

    async fn reload_notification_context(&mut self, joined_rooms: &[matrix_sdk::Room]) {
        let first_joined = joined_rooms
            .iter()
            .find(|room| room.state() == matrix_sdk::RoomState::Joined);
        self.notification_context = match first_joined {
            Some(room) => load_notification_context(room).await,
            None => None,
        };
        self.notification_context_loaded = first_joined.is_some();
    }

    pub async fn project(
        &mut self,
        joined_rooms: Vec<matrix_sdk::Room>,
        invited_rooms: Vec<matrix_sdk::Room>,
        direct_targets_by_room: Option<&MatrixDirectTargetsByRoom>,
        invalidation: &RoomListProjectionInvalidation,
        ledger: &mut SdkUnreadTraceLedger,
    ) -> RoomListProjectionResult {
        crate::attribute_history_reads(
            koushi_diagnostics::HistoryOrigin::RoomProjection,
            self.project_facts(
                joined_rooms,
                invited_rooms,
                direct_targets_by_room,
                invalidation,
                ledger,
            ),
        )
        .await
    }

    async fn project_facts(
        &mut self,
        joined_rooms: Vec<matrix_sdk::Room>,
        invited_rooms: Vec<matrix_sdk::Room>,
        direct_targets_by_room: Option<&MatrixDirectTargetsByRoom>,
        invalidation: &RoomListProjectionInvalidation,
        ledger: &mut SdkUnreadTraceLedger,
    ) -> RoomListProjectionResult {
        let joined_ids = joined_rooms
            .iter()
            .filter(|room| room.state() == matrix_sdk::RoomState::Joined)
            .map(|room| room.room_id().to_string())
            .collect::<BTreeSet<_>>();
        let invited_ids = invited_rooms
            .iter()
            .filter(|room| room.state() == matrix_sdk::RoomState::Invited)
            .map(|room| room.room_id().to_string())
            .collect::<BTreeSet<_>>();
        let evicted_room_ids = self
            .rooms
            .keys()
            .filter(|room_id| !joined_ids.contains(*room_id))
            .cloned()
            .collect::<Vec<_>>();
        let evicted_space_ids = self
            .spaces
            .keys()
            .filter(|room_id| !joined_ids.contains(*room_id))
            .cloned()
            .collect::<Vec<_>>();
        for room_id in evicted_room_ids.iter().chain(evicted_space_ids.iter()) {
            ledger.forget(room_id);
        }
        self.rooms.retain(|room_id, _| joined_ids.contains(room_id));
        self.spaces
            .retain(|room_id, _| joined_ids.contains(room_id));
        self.invites
            .retain(|room_id, _| invited_ids.contains(room_id));

        let global = &invalidation.global_facts;
        let full = invalidation.full
            || global.iter().any(|fact| {
                !matches!(
                    fact,
                    RoomListFact::Access
                        | RoomListFact::DirectTargets
                        | RoomListFact::NotificationRules
                        | RoomListFact::SpaceOrder
                )
            });
        let direct_targets_full_refresh = global.contains(&RoomListFact::DirectTargets)
            && (self.direct_targets_by_room.is_none() || direct_targets_by_room.is_none());
        let direct_targets_changed =
            if global.contains(&RoomListFact::DirectTargets) && !direct_targets_full_refresh {
                match (self.direct_targets_by_room.as_ref(), direct_targets_by_room) {
                    (Some(previous), Some(current)) => {
                        let mut changed = BTreeSet::new();
                        for room_id in previous.keys().chain(current.keys()) {
                            if previous.get(room_id) != current.get(room_id) {
                                changed.insert(room_id.clone());
                            }
                        }
                        changed
                    }
                    _ => joined_ids.clone(),
                }
            } else {
                BTreeSet::new()
            };
        let has_joined = joined_rooms
            .iter()
            .any(|room| room.state() == matrix_sdk::RoomState::Joined);
        let reload_notifications = full
            || global.contains(&RoomListFact::NotificationRules)
            || (has_joined && !self.notification_context_loaded);
        if reload_notifications {
            self.reload_notification_context(&joined_rooms).await;
        }
        let reloaded_notifications = reload_notifications;

        let (late_decryptions, decryption_reports_lost) = self.take_late_decryptions(&joined_rooms);
        let mut counters = self.counters;
        let mut snapshot = MatrixRoomListSnapshot::default();
        let mut access_facts = BTreeMap::new();
        let mut user_profiles: BTreeMap<String, MatrixUserProfile> = BTreeMap::new();
        let mut seen_rooms = BTreeSet::new();

        for room in joined_rooms {
            if room.state() != matrix_sdk::RoomState::Joined {
                continue;
            }
            let room_id = room.room_id().to_string();
            if !seen_rooms.insert(room_id.clone()) {
                continue;
            }
            let is_space = room.is_space();
            let observed_room = invalidation.observed_rooms.contains(&room_id);
            let explicit_facts = invalidation
                .room_facts
                .get(&room_id)
                .cloned()
                .unwrap_or_default();
            let mut facts = explicit_facts.clone();
            let mut forced = BTreeSet::new();
            if global.contains(&RoomListFact::Access) {
                facts.insert(RoomListFact::Access);
                forced.insert(RoomListFact::Access);
            }
            if global.contains(&RoomListFact::SpaceOrder) {
                facts.insert(RoomListFact::SpaceOrder);
                forced.insert(RoomListFact::SpaceOrder);
            }
            if global.contains(&RoomListFact::DirectTargets)
                && (direct_targets_full_refresh || direct_targets_changed.contains(&room_id))
            {
                facts.insert(RoomListFact::DirectTargets);
                forced.insert(RoomListFact::DirectTargets);
            }

            let cached_signature = if is_space {
                self.spaces
                    .get(&room_id)
                    .map(|entry| entry.signature.clone())
            } else {
                self.rooms
                    .get(&room_id)
                    .map(|entry| entry.signature.clone())
            };
            let wrong_kind = (is_space && self.rooms.contains_key(&room_id))
                || (!is_space && self.spaces.contains_key(&room_id));
            if cached_signature.is_none() || wrong_kind {
                for fact in all_room_list_facts() {
                    facts.insert(fact);
                    forced.insert(fact);
                }
            }

            let covered_facts = if !full && cached_signature.is_some() && !wrong_kind {
                let mut covered = BTreeSet::new();
                let to_check = explicit_facts
                    .iter()
                    .copied()
                    .filter(|fact| !forced.contains(fact))
                    .collect::<Vec<_>>();
                if !to_check.is_empty() {
                    if is_space {
                        if let Some(cached) = self.spaces.get(&room_id) {
                            for fact in to_check {
                                if space_fact_covered(&room, cached, fact, &mut counters).await {
                                    covered.insert(fact);
                                } else if space_fact_requires_full(fact) {
                                    break;
                                }
                            }
                        }
                    } else if let Some(cached) = self.rooms.get(&room_id) {
                        for fact in to_check {
                            if room_fact_covered(
                                &room,
                                direct_targets_by_room,
                                cached,
                                fact,
                                &mut counters,
                            )
                            .await
                            {
                                covered.insert(fact);
                            }
                        }
                    }
                }
                covered
            } else {
                BTreeSet::new()
            };
            for fact in covered_facts {
                facts.remove(&fact);
            }

            if observed_room && let Some(cached_signature) = cached_signature.as_ref() {
                let current_signature = room_signature(&room);
                if &current_signature != cached_signature {
                    facts.extend(cached_signature.changed_facts(&current_signature));
                }
            }

            if full {
                facts.extend(all_room_list_facts());
            }
            let needs_full = is_space
                && (full
                    || cached_signature.is_none()
                    || wrong_kind
                    || facts.iter().any(|fact| space_fact_requires_full(*fact)));
            let needs_access = full || facts.contains(&RoomListFact::Access);
            let needs_mode =
                full || reloaded_notifications || facts.contains(&RoomListFact::NotificationRules);
            let needs_order = facts.contains(&RoomListFact::SpaceOrder);

            if needs_full {
                // Capture the signature before the projection awaits. The room
                // can change while the projection is reading it (sync updates
                // land on the SDK room asynchronously); a signature read after
                // the awaits could then be newer than the projected summary
                // and make the cache believe the stale summary is current.
                // Keeping the pre-projection signature means any concurrent
                // change is still detected by the next entries wake.
                let projected_signature = room_signature(&room);
                let mode = if needs_mode || !self.spaces.contains_key(&room_id) {
                    notification_mode_for_room(self.notification_context.as_ref(), &room_id).await
                } else {
                    self.spaces
                        .get(&room_id)
                        .and_then(|entry| entry.notification_mode)
                };
                let access = if needs_access {
                    counters.access_projections = counters.access_projections.saturating_add(1);
                    matrix_room_access_facts(&room).await
                } else if let Some(cached) = self.spaces.get(&room_id) {
                    cached.access.clone()
                } else {
                    counters.access_projections = counters.access_projections.saturating_add(1);
                    matrix_room_access_facts(&room).await
                };
                let (space, complete_members) =
                    project_space_full(&room, &room_id, &mut counters).await;
                let mut signature = projected_signature;
                if !needs_access && let Some(previous) = cached_signature.as_ref() {
                    signature.update_access_from(previous);
                }
                self.rooms.remove(&room_id);
                self.spaces.insert(
                    room_id.clone(),
                    CachedSpace {
                        space,
                        complete_members,
                        notification_mode: mode,
                        signature,
                        access,
                    },
                );
            } else if is_space {
                if let Some(cached) = self.spaces.get_mut(&room_id) {
                    let current_signature = needs_access.then(|| room_signature(&room));
                    if needs_mode {
                        cached.notification_mode = notification_mode_for_room(
                            self.notification_context.as_ref(),
                            &room_id,
                        )
                        .await;
                    }
                    if needs_access {
                        counters.access_projections = counters.access_projections.saturating_add(1);
                        cached.access = matrix_room_access_facts(&room).await;
                        cached.space.join_rule = matrix_room_join_rule_or_default(&room);
                        if let Some(current) = current_signature.as_ref() {
                            cached.signature.update_access_from(current);
                        }
                    }
                    if needs_order {
                        counters.state_reads = counters.state_reads.saturating_add(1);
                        cached.space.order = matrix_space_order(&room).await;
                    }
                }
            } else {
                // Taken before the first await, for the reason given above.
                let current = (!facts.is_empty()).then(|| room_signature(&room));
                if needs_access {
                    counters.access_projections = counters.access_projections.saturating_add(1);
                }
                let access = if needs_access {
                    Some(matrix_room_access_facts(&room).await)
                } else {
                    None
                };
                if !self.rooms.contains_key(&room_id)
                    && let (Some(current), Some(access)) = (current.as_ref(), access.as_ref())
                {
                    self.spaces.remove(&room_id);
                    self.rooms.insert(
                        room_id.clone(),
                        CachedRoom::unknown(&room_id, current.clone(), access.clone()),
                    );
                }
                let cached = self.rooms.get_mut(&room_id).expect("room cached");
                if let Some(access) = access {
                    cached.access = access;
                }
                if needs_mode {
                    cached.notification_mode =
                        notification_mode_for_room(self.notification_context.as_ref(), &room_id)
                            .await;
                }
                cached
                    .patch(
                        &room,
                        current.as_ref(),
                        RoomPatch {
                            present: self.present,
                            facts: &facts,
                            activity: invalidation.activity.get(&room_id),
                            activity_lost: invalidation.activity_lost,
                            decrypted: late_decryptions.get(&room_id).map_or(&[], Vec::as_slice),
                            decryption_reports_lost,
                        },
                        direct_targets_by_room,
                        ledger,
                        &mut counters,
                    )
                    .await;
            }

            if is_space {
                let cached = self.spaces.get(&room_id).expect("space cached");
                snapshot.spaces.push(cached.space.clone());
                if cached.complete_members {
                    snapshot.complete_space_member_ids.insert(room_id.clone());
                }
                if let Some(mode) = cached.notification_mode {
                    snapshot
                        .room_notification_modes
                        .insert(room_id.clone(), mode);
                }
                access_facts.insert(room_id.clone(), cached.access.clone());
            } else {
                let cached = self.rooms.get(&room_id).expect("room cached");
                snapshot.rooms.push(cached.room.clone());
                if let Some(mode) = cached.notification_mode {
                    snapshot
                        .room_notification_modes
                        .insert(room_id.clone(), mode);
                }
                for (user_id, profile) in &cached.profiles {
                    user_profiles
                        .entry(user_id.clone())
                        .or_insert_with(|| profile.clone());
                }
                access_facts.insert(room_id.clone(), cached.access.clone());
            }
        }
        snapshot.user_profiles = user_profiles.into_values().collect();

        let mut seen_invited = BTreeSet::new();
        for room in invited_rooms {
            if room.state() != matrix_sdk::RoomState::Invited {
                continue;
            }
            let room_id = room.room_id().to_string();
            if !seen_invited.insert(room_id.clone()) {
                continue;
            }
            let signature = room_signature(&room);
            let forced = full
                || invalidation
                    .room_facts
                    .get(&room_id)
                    .is_some_and(|facts| !facts.is_empty());
            let observed_changed = invalidation.observed_rooms.contains(&room_id)
                && self
                    .invites
                    .get(&room_id)
                    .is_none_or(|entry| entry.signature != signature);
            if forced || observed_changed || !self.invites.contains_key(&room_id) {
                let invite = project_invite_full(&room, &mut counters).await;
                if let Some(invite) = invite {
                    self.invites
                        .insert(room_id.clone(), CachedInvite { invite, signature });
                }
            }
            if let Some(cached) = self.invites.get(&room_id) {
                snapshot.invites.push(cached.invite.clone());
            }
        }

        self.counters = counters;
        self.direct_targets_by_room = direct_targets_by_room.cloned();
        RoomListProjectionResult {
            snapshot,
            access_facts,
        }
    }
}

fn all_room_list_facts() -> [RoomListFact; 9] {
    [
        RoomListFact::Membership,
        RoomListFact::Profiles,
        RoomListFact::SpaceRelations,
        RoomListFact::SpaceOrder,
        RoomListFact::Access,
        RoomListFact::DirectTargets,
        RoomListFact::NotificationRules,
        RoomListFact::Receipts,
        RoomListFact::LatestEvents,
    ]
}

/// The facts of a Space that are projected together.
fn space_fact_requires_full(fact: RoomListFact) -> bool {
    matches!(
        fact,
        RoomListFact::Membership | RoomListFact::Profiles | RoomListFact::SpaceRelations
    )
}

async fn room_fact_covered(
    room: &matrix_sdk::Room,
    direct_targets_by_room: Option<&MatrixDirectTargetsByRoom>,
    cached: &CachedRoom,
    fact: RoomListFact,
    counters: &mut RoomListProjectionCounters,
) -> bool {
    match fact {
        RoomListFact::Access => {
            let signature = room_signature(room);
            signature.join_rule == cached.signature.join_rule
                && signature.history_visibility == cached.signature.history_visibility
        }
        RoomListFact::DirectTargets => {
            let signature = room_signature(room);
            signature.direct_targets == cached.signature.direct_targets
        }
        RoomListFact::NotificationRules => false,
        RoomListFact::SpaceOrder => true,
        RoomListFact::Membership => false,
        RoomListFact::Profiles => {
            let signature = room_signature(room);
            if signature.cached_display_name != cached.signature.cached_display_name
                || signature.avatar_url != cached.signature.avatar_url
                || signature.name != cached.signature.name
                || signature.topic != cached.signature.topic
                || signature.is_favourite != cached.signature.is_favourite
                || signature.is_low_priority != cached.signature.is_low_priority
                || signature.heroes != cached.signature.heroes
                || signature.encryption_state != cached.signature.encryption_state
            {
                return false;
            }
            counters.state_reads = counters.state_reads.saturating_add(1);
            if matrix_room_tags(room).await != cached.room.tags {
                return false;
            }
            if !cached.room.is_dm {
                return true;
            }
            let (is_dm, dm_user_ids, profiles) =
                project_room_direct_fields(room, direct_targets_by_room, counters).await;
            is_dm == cached.room.is_dm
                && dm_user_ids == cached.room.dm_user_ids
                && profiles == cached.profiles
        }
        RoomListFact::Receipts => {
            let signature = room_signature(room);
            if signature.unread_messages != cached.signature.unread_messages
                || signature.server_notifications != cached.signature.server_notifications
                || signature.read_receipts != cached.signature.read_receipts
                || signature.marked_unread != cached.signature.marked_unread
            {
                return false;
            }
            counters.receipt_reads = counters.receipt_reads.saturating_add(1);
            if matrix_room_fully_read_event_id(room).await != cached.fully_read_event_id {
                return false;
            }
            counters.receipt_reads = counters.receipt_reads.saturating_add(1);
            matrix_room_private_read_receipt_event_id(room).await
                == cached.private_read_receipt_event_id
        }
        RoomListFact::SpaceRelations => {
            counters.state_reads = counters.state_reads.saturating_add(1);
            matrix_parent_space_ids(room).await == cached.room.parent_space_ids
        }
        RoomListFact::LatestEvents => {
            let signature = room_signature(room);
            !cached.latest_original_missing()
                && signature.latest_event == cached.signature.latest_event
                && signature.recency_stamp == cached.signature.recency_stamp
        }
    }
}

async fn space_fact_covered(
    room: &matrix_sdk::Room,
    cached: &CachedSpace,
    fact: RoomListFact,
    counters: &mut RoomListProjectionCounters,
) -> bool {
    match fact {
        RoomListFact::Access => {
            let signature = room_signature(room);
            signature.join_rule == cached.signature.join_rule
                && signature.history_visibility == cached.signature.history_visibility
        }
        RoomListFact::NotificationRules | RoomListFact::Membership => false,
        RoomListFact::Profiles => {
            let signature = room_signature(room);
            signature.cached_display_name == cached.signature.cached_display_name
                && signature.avatar_url == cached.signature.avatar_url
                && signature.name == cached.signature.name
                && signature.topic == cached.signature.topic
                && signature.is_favourite == cached.signature.is_favourite
                && signature.is_low_priority == cached.signature.is_low_priority
        }
        RoomListFact::SpaceRelations => {
            counters.state_reads = counters.state_reads.saturating_add(1);
            matrix_space_child_room_ids(room).await == cached.space.child_room_ids
        }
        RoomListFact::SpaceOrder => {
            counters.state_reads = counters.state_reads.saturating_add(1);
            matrix_space_order(room).await == cached.space.order
        }
        RoomListFact::DirectTargets | RoomListFact::Receipts | RoomListFact::LatestEvents => true,
    }
}

async fn load_notification_context(room: &matrix_sdk::Room) -> Option<NotificationContext> {
    let client = room.client();
    let rules = client
        .account()
        .account_data::<PushRulesEventContent>()
        .await
        .ok()
        .flatten()
        .and_then(|raw| raw.deserialize().ok())
        .map(|rules| rules.global)?;
    let settings = client.notification_settings().await;
    Some(NotificationContext { settings, rules })
}

async fn notification_mode_for_room(
    context: Option<&NotificationContext>,
    room_id: &str,
) -> Option<koushi_state::RoomNotificationMode> {
    let context = context?;
    use koushi_state::RoomNotificationMode as Mode;
    use matrix_sdk::notification_settings::RoomNotificationMode as SdkMode;
    let mode = match context
        .settings
        .get_user_defined_room_notification_mode(&matrix_sdk::ruma::RoomId::parse(room_id).ok()?)
        .await
    {
        Some(SdkMode::Mute) => Mode::Mute,
        Some(SdkMode::MentionsAndKeywordsOnly) => Mode::Mentions,
        Some(SdkMode::AllMessages) => Mode::All,
        None => {
            let legacy_id = format!("org.matrix.desktop.notify.room.{room_id}");
            if context.rules.underride.iter().any(|rule| {
                rule.rule_id == legacy_id
                    && rule.enabled
                    && !rule.actions.iter().any(|action| action.should_notify())
            }) {
                Mode::Mentions
            } else {
                Mode::All
            }
        }
    };
    Some(mode)
}

async fn project_space_full(
    room: &matrix_sdk::Room,
    room_id: &str,
    counters: &mut RoomListProjectionCounters,
) -> (MatrixRoomListSpace, bool) {
    counters.space_projections = counters.space_projections.saturating_add(1);
    counters.state_reads = counters.state_reads.saturating_add(1);
    let child_room_ids = matrix_space_child_room_ids(room).await;
    counters.membership_enumerations = counters.membership_enumerations.saturating_add(1);
    let member_user_ids = matrix_space_member_user_ids_no_sync(room).await;
    let complete_members = member_user_ids.is_some() && room.are_members_synced();
    counters.state_reads = counters.state_reads.saturating_add(1);
    let order = matrix_space_order(room).await;
    let space = MatrixRoomListSpace {
        space_id: room_id.to_owned(),
        raw_name: room
            .name()
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty()),
        display_name: room
            .cached_display_name()
            .map(|name| name.to_string())
            .unwrap_or_else(|| room_id.to_owned()),
        avatar_mxc_uri: room.avatar_url().map(|uri| uri.to_string()),
        join_rule: matrix_room_join_rule_or_default(room),
        topic: normalized_room_topic(room),
        child_room_ids,
        member_user_ids: member_user_ids.unwrap_or_default(),
        order,
    };
    (space, complete_members)
}

async fn project_invite_full(
    room: &matrix_sdk::Room,
    counters: &mut RoomListProjectionCounters,
) -> Option<MatrixInvitePreview> {
    counters.invite_projections = counters.invite_projections.saturating_add(1);
    matrix_invite_previews_from_rooms(std::iter::once(room.clone()))
        .await
        .into_iter()
        .next()
}
