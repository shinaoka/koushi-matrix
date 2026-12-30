use super::{
    MatrixDirectTargetsByRoom, MatrixInvitePreview, MatrixRoomAccessFacts, MatrixRoomListRoom,
    MatrixRoomListSnapshot, MatrixRoomListSpace, MatrixUserProfile, SdkUnreadTrace,
    SdkUnreadTraceLedger, effective_room_notification_counts, matrix_invite_previews_from_rooms,
    matrix_parent_space_ids, matrix_room_access_facts, matrix_room_fully_read_event_id,
    matrix_room_join_rule_or_default, matrix_room_latest_event_projection_counted,
    matrix_room_list_dm_user_ids, matrix_room_list_room_from_counts, matrix_room_name_placeholder,
    matrix_room_private_read_receipt_event_id, matrix_room_tags, matrix_space_child_room_ids,
    matrix_space_member_user_ids_no_sync, matrix_space_order, normalized_room_topic,
    trace_sdk_unread_snapshot,
};
use matrix_sdk::notification_settings::NotificationSettings;
use matrix_sdk::ruma::{events::push_rules::PushRulesEventContent, push::Ruleset};
use std::collections::{BTreeMap, BTreeSet};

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

    pub fn merge(&mut self, other: &Self) {
        self.full |= other.full;
        self.observed_rooms
            .extend(other.observed_rooms.iter().cloned());
        self.global_facts.extend(other.global_facts.iter().copied());
        for (room_id, facts) in &other.room_facts {
            self.room_facts
                .entry(room_id.clone())
                .or_default()
                .extend(facts.iter().copied());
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
struct RoomSignature {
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
    latest_event: (Option<String>, Option<u64>, bool, bool),
    heroes: Vec<(String, Option<String>, Option<String>)>,
}

fn room_signature(room: &matrix_sdk::Room) -> RoomSignature {
    let info = room.clone_info();
    let latest_event = room.latest_event();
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
        latest_event: (
            latest_event.event_id().map(|id| id.to_string()),
            latest_event
                .timestamp()
                .map(|timestamp| u64::from(timestamp.get())),
            latest_event.is_unsent(),
            latest_event.is_local(),
        ),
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

struct CachedRoom {
    room: MatrixRoomListRoom,
    profiles: BTreeMap<String, MatrixUserProfile>,
    notification_mode: Option<koushi_state::RoomNotificationMode>,
    signature: RoomSignature,
    access: MatrixRoomAccessFacts,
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
    rooms: BTreeMap<String, CachedRoom>,
    spaces: BTreeMap<String, CachedSpace>,
    invites: BTreeMap<String, CachedInvite>,
    notification_context: Option<NotificationContext>,
    notification_context_loaded: bool,
    counters: RoomListProjectionCounters,
}

impl Default for RoomListProjectionState {
    fn default() -> Self {
        Self::new()
    }
}

impl RoomListProjectionState {
    pub fn new() -> Self {
        Self {
            rooms: BTreeMap::new(),
            spaces: BTreeMap::new(),
            invites: BTreeMap::new(),
            notification_context: None,
            notification_context_loaded: false,
            counters: RoomListProjectionCounters::default(),
        }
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
            let mut facts = invalidation
                .room_facts
                .get(&room_id)
                .cloned()
                .unwrap_or_default();
            if global.contains(&RoomListFact::Access) {
                facts.insert(RoomListFact::Access);
            }
            if global.contains(&RoomListFact::SpaceOrder) {
                facts.insert(RoomListFact::SpaceOrder);
            }
            if global.contains(&RoomListFact::DirectTargets) {
                facts.insert(RoomListFact::DirectTargets);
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
            let mut needs_full = full
                || facts.iter().any(|fact| {
                    matches!(
                        fact,
                        RoomListFact::Membership
                            | RoomListFact::Profiles
                            | RoomListFact::SpaceRelations
                            | RoomListFact::Receipts
                            | RoomListFact::LatestEvents
                    )
                });
            let mut needs_access = full || facts.contains(&RoomListFact::Access);
            let mut needs_mode =
                full || reloaded_notifications || facts.contains(&RoomListFact::NotificationRules);
            let mut needs_direct = facts.contains(&RoomListFact::DirectTargets);
            let mut needs_order = facts.contains(&RoomListFact::SpaceOrder);

            if cached_signature.is_none()
                || (is_space && self.rooms.contains_key(&room_id))
                || (!is_space && self.spaces.contains_key(&room_id))
            {
                needs_full = true;
                needs_access = true;
                needs_mode = true;
                needs_direct = true;
                needs_order = true;
            }
            if invalidation.observed_rooms.contains(&room_id)
                && let Some(cached_signature) = cached_signature.as_ref()
                && &room_signature(&room) != cached_signature
            {
                needs_full = true;
                needs_access = true;
                needs_mode = true;
                needs_direct = true;
                needs_order = true;
            }

            if needs_full {
                let mode = if needs_mode
                    || !is_space && !self.rooms.contains_key(&room_id)
                    || is_space && !self.spaces.contains_key(&room_id)
                {
                    notification_mode_for_room(self.notification_context.as_ref(), &room_id).await
                } else if is_space {
                    self.spaces
                        .get(&room_id)
                        .and_then(|entry| entry.notification_mode)
                } else {
                    self.rooms
                        .get(&room_id)
                        .and_then(|entry| entry.notification_mode)
                };
                let signature = room_signature(&room);
                let access = if needs_access {
                    counters.access_projections = counters.access_projections.saturating_add(1);
                    matrix_room_access_facts(&room).await
                } else if let Some(cached) = self
                    .rooms
                    .get(&room_id)
                    .map(|entry| entry.access.clone())
                    .or_else(|| self.spaces.get(&room_id).map(|entry| entry.access.clone()))
                {
                    cached
                } else {
                    counters.access_projections = counters.access_projections.saturating_add(1);
                    matrix_room_access_facts(&room).await
                };
                if is_space {
                    let (space, complete_members) =
                        project_space_full(&room, &room_id, mode, ledger, &mut counters).await;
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
                } else {
                    let (list_room, profiles) = project_room_full(
                        &room,
                        &room_id,
                        direct_targets_by_room,
                        mode,
                        ledger,
                        &mut counters,
                    )
                    .await;
                    self.spaces.remove(&room_id);
                    self.rooms.insert(
                        room_id.clone(),
                        CachedRoom {
                            room: list_room,
                            profiles,
                            notification_mode: mode,
                            signature,
                            access,
                        },
                    );
                }
            } else if is_space {
                if let Some(cached) = self.spaces.get_mut(&room_id) {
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
                    }
                    if needs_order {
                        cached.space.order = matrix_space_order(&room).await;
                    }
                    if needs_direct {
                        // Direct targets do not alter a Space row.
                    }
                }
            } else if let Some(cached) = self.rooms.get_mut(&room_id) {
                if needs_mode {
                    cached.notification_mode =
                        notification_mode_for_room(self.notification_context.as_ref(), &room_id)
                            .await;
                }
                if needs_access {
                    counters.access_projections = counters.access_projections.saturating_add(1);
                    cached.access = matrix_room_access_facts(&room).await;
                }
                if needs_direct {
                    let (is_dm, dm_user_ids, profiles) = project_room_direct_fields(
                        &room,
                        &room_id,
                        direct_targets_by_room,
                        &mut counters,
                    )
                    .await;
                    cached.room.is_dm = is_dm;
                    cached.room.dm_user_ids = dm_user_ids;
                    cached.profiles = profiles;
                }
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

        for room in invited_rooms {
            if room.state() != matrix_sdk::RoomState::Invited {
                continue;
            }
            let room_id = room.room_id().to_string();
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
        RoomListProjectionResult {
            snapshot,
            access_facts,
        }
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
    notification_mode: Option<koushi_state::RoomNotificationMode>,
    _ledger: &mut SdkUnreadTraceLedger,
    counters: &mut RoomListProjectionCounters,
) -> (MatrixRoomListSpace, bool) {
    counters.space_projections = counters.space_projections.saturating_add(1);
    let child_room_ids = matrix_space_child_room_ids(room).await;
    counters.membership_enumerations = counters.membership_enumerations.saturating_add(1);
    let member_user_ids = matrix_space_member_user_ids_no_sync(room).await;
    let complete_members = member_user_ids.is_some() && room.are_members_synced();
    let _ = notification_mode;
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
        order: matrix_space_order(room).await,
    };
    (space, complete_members)
}

async fn project_room_full(
    room: &matrix_sdk::Room,
    room_id: &str,
    direct_targets_by_room: Option<&MatrixDirectTargetsByRoom>,
    notification_mode: Option<koushi_state::RoomNotificationMode>,
    ledger: &mut SdkUnreadTraceLedger,
    counters: &mut RoomListProjectionCounters,
) -> (MatrixRoomListRoom, BTreeMap<String, MatrixUserProfile>) {
    counters.room_projections = counters.room_projections.saturating_add(1);
    let _ = notification_mode;
    let cached_display_name = room.cached_display_name();
    let display_name_placeholder = cached_display_name
        .as_ref()
        .and_then(matrix_room_name_placeholder);
    let display_name = cached_display_name
        .map(|name| name.to_string())
        .unwrap_or_else(|| room_id.to_owned());

    let is_marked_unread = room.is_marked_unread();
    let unread_messages = room.num_unread_messages();
    let (notification_count, highlight_count) = effective_room_notification_counts(room);
    let unread_count = unread_messages;

    let parent_space_ids = matrix_parent_space_ids(room).await;
    let tags = matrix_room_tags(room).await;

    let is_dm = match direct_targets_by_room {
        Some(direct_targets_by_room) => direct_targets_by_room.contains_key(room_id),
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
    let joined_members = room.joined_members_count();

    let is_encrypted = room
        .latest_encryption_state()
        .await
        .map(|state| state.is_encrypted())
        .unwrap_or(false);
    let (latest_event, conversation_activity) =
        matrix_room_latest_event_projection_counted(room, &mut counters.profile_lookups).await;
    counters.receipt_reads = counters.receipt_reads.saturating_add(1);
    let fully_read_event_id = matrix_room_fully_read_event_id(room).await;
    counters.receipt_reads = counters.receipt_reads.saturating_add(1);
    let private_read_receipt_event_id = matrix_room_private_read_receipt_event_id(room).await;
    let recency_stamp = room.recency_stamp().map(Into::into);
    if unread_count > 0 || notification_count > 0 || highlight_count > 0 || is_marked_unread {
        trace_sdk_unread_snapshot(
            ledger,
            room_id,
            SdkUnreadTrace {
                unread_messages,
                unread_count,
                notification_count,
                highlight_count,
                marked_unread: is_marked_unread,
                latest_event: &latest_event,
                fully_read_event_id: fully_read_event_id.as_deref(),
                private_read_receipt_event_id: private_read_receipt_event_id.as_deref(),
                recency_stamp_present: recency_stamp.is_some(),
                conversation_activity,
            },
        );
    } else {
        ledger.forget(room_id);
    }

    let mut list_room = matrix_room_list_room_from_counts(
        room_id.to_owned(),
        display_name,
        room.avatar_url().map(|uri| uri.to_string()),
        is_dm,
        dm_user_ids,
        tags,
        notification_count,
        highlight_count,
        unread_count,
        is_marked_unread,
        recency_stamp,
        conversation_activity,
        latest_event,
        fully_read_event_id,
        private_read_receipt_event_id,
        parent_space_ids,
        is_encrypted,
        joined_members,
    );
    list_room.display_name_placeholder = display_name_placeholder;
    (list_room, profiles)
}

async fn project_room_direct_fields(
    room: &matrix_sdk::Room,
    room_id: &str,
    direct_targets_by_room: Option<&MatrixDirectTargetsByRoom>,
    counters: &mut RoomListProjectionCounters,
) -> (bool, Vec<String>, BTreeMap<String, MatrixUserProfile>) {
    let is_dm = match direct_targets_by_room {
        Some(direct_targets_by_room) => direct_targets_by_room.contains_key(room_id),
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
