use std::{collections::BTreeMap, fmt};

use serde::{Deserialize, Serialize};

use super::SharedMap;
use super::profile::{
    AvatarImage, AvatarThumbnailState, ProfileState, UserProfile, matrix_account_name,
};

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct LiveSignalsState {
    pub rooms: SharedMap<String, RoomLiveSignals>,
    pub presence: SharedMap<String, PresenceKind>,
}

impl fmt::Debug for LiveSignalsState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveSignalsState")
            .field("room_count", &self.rooms.len())
            .field("presence_count", &self.presence.len())
            .finish()
    }
}

/// Receipt-summary scope. Each timeline publishes only the scope its own
/// timeline key owns: the Room timeline the main scope, a permalink/context
/// timeline its focused scope, and a Thread timeline its root's thread scope.
/// The SDK resolves each timeline's receipt thread independently, so the scopes
/// are stored separately and never merged.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ReceiptScope {
    /// The unthreaded room timeline scope (`RoomLiveSignals.receipts_by_event`).
    #[default]
    Main,
    /// One permalink/context timeline scope keyed by its target event ID.
    Focused { event_id: String },
    /// One thread timeline scope keyed by its root event ID.
    Thread { root_event_id: String },
}

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoomLiveSignals {
    /// Main scope: receipt summaries published by the Room timeline.
    pub receipts_by_event: BTreeMap<String, LiveEventReceiptSummary>,
    /// Focused scopes, keyed by the permalink/context timeline's target event.
    #[serde(default)]
    pub focused_receipts_by_event: BTreeMap<String, BTreeMap<String, LiveEventReceiptSummary>>,
    /// Thread scopes, keyed by thread root event ID.
    #[serde(default)]
    pub thread_receipts_by_event: BTreeMap<String, BTreeMap<String, LiveEventReceiptSummary>>,
    pub fully_read_event_id: Option<String>,
    pub typing_user_ids: Vec<String>,
    #[serde(default)]
    pub typing_users: Vec<LiveTypingUser>,
}

impl RoomLiveSignals {
    /// Read the receipt map for `scope` without creating it.
    pub fn receipts_for_scope(
        &self,
        scope: &ReceiptScope,
    ) -> Option<&BTreeMap<String, LiveEventReceiptSummary>> {
        match scope {
            ReceiptScope::Main => Some(&self.receipts_by_event),
            ReceiptScope::Focused { event_id } => self.focused_receipts_by_event.get(event_id),
            ReceiptScope::Thread { root_event_id } => {
                self.thread_receipts_by_event.get(root_event_id)
            }
        }
    }

    /// Mutable receipt map for `scope`, creating the focused/thread entry when
    /// the scope has not been observed yet.
    pub fn receipts_for_scope_mut(
        &mut self,
        scope: &ReceiptScope,
    ) -> &mut BTreeMap<String, LiveEventReceiptSummary> {
        match scope {
            ReceiptScope::Main => &mut self.receipts_by_event,
            ReceiptScope::Focused { event_id } => self
                .focused_receipts_by_event
                .entry(event_id.clone())
                .or_default(),
            ReceiptScope::Thread { root_event_id } => self
                .thread_receipts_by_event
                .entry(root_event_id.clone())
                .or_default(),
        }
    }

    /// Every receipt summary in every scope, for read-only projection refreshes.
    pub fn receipt_summaries(&self) -> impl Iterator<Item = &LiveEventReceiptSummary> {
        self.receipts_by_event
            .values()
            .chain(
                self.focused_receipts_by_event
                    .values()
                    .flat_map(BTreeMap::values),
            )
            .chain(
                self.thread_receipts_by_event
                    .values()
                    .flat_map(BTreeMap::values),
            )
    }

    /// Every receipt summary in every scope, for display/avatar refreshes.
    pub fn receipt_summaries_mut(&mut self) -> impl Iterator<Item = &mut LiveEventReceiptSummary> {
        self.receipts_by_event
            .values_mut()
            .chain(
                self.focused_receipts_by_event
                    .values_mut()
                    .flat_map(BTreeMap::values_mut),
            )
            .chain(
                self.thread_receipts_by_event
                    .values_mut()
                    .flat_map(BTreeMap::values_mut),
            )
    }

    /// Number of event entries across every scope (redacted diagnostics only).
    pub fn receipt_event_count(&self) -> usize {
        self.receipts_by_event.len()
            + self
                .focused_receipts_by_event
                .values()
                .map(BTreeMap::len)
                .sum::<usize>()
            + self
                .thread_receipts_by_event
                .values()
                .map(BTreeMap::len)
                .sum::<usize>()
    }
}

impl fmt::Debug for RoomLiveSignals {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RoomLiveSignals")
            .field("receipt_event_count", &self.receipt_event_count())
            .field("focused_scope_count", &self.focused_receipts_by_event.len())
            .field("thread_scope_count", &self.thread_receipts_by_event.len())
            .field(
                "fully_read_event_present",
                &self.fully_read_event_id.is_some(),
            )
            .field("typing_user_count", &self.typing_user_ids.len())
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct LiveTypingUser {
    pub user_id: String,
    pub display_label: Option<String>,
}

impl fmt::Debug for LiveTypingUser {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveTypingUser")
            .field("user_id", &"UserId(..)")
            .field("has_display_label", &self.display_label.is_some())
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct LiveReadReceipt {
    pub user_id: String,
    pub display_name: Option<String>,
    #[serde(default)]
    pub original_display_label: String,
    pub avatar: Option<AvatarImage>,
    pub timestamp_ms: Option<u64>,
}

impl fmt::Debug for LiveReadReceipt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveReadReceipt")
            .field("user_id", &"UserId(..)")
            .field("has_display_name", &self.display_name.is_some())
            .field(
                "has_original_display_label",
                &(!self.original_display_label.is_empty()),
            )
            .field("has_avatar", &self.avatar.is_some())
            .field("timestamp_present", &self.timestamp_ms.is_some())
            .finish()
    }
}

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct LiveEventReceiptSummary {
    pub readers: Vec<LiveReadReceipt>,
    pub total_count: u64,
    pub overflow_count: u64,
}

impl fmt::Debug for LiveEventReceiptSummary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveEventReceiptSummary")
            .field("reader_count", &self.readers.len())
            .field("total_count", &self.total_count)
            .field("overflow_count", &self.overflow_count)
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct LiveEventReceipts {
    pub event_id: String,
    pub receipts: Vec<LiveReadReceipt>,
}

/// Bounded live publication input. The total is computed by Core while the
/// reader index is authoritative; only the compact rows cross the reducer
/// action boundary.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LiveEventReceiptSummaryUpdate {
    pub event_id: String,
    pub readers: Vec<LiveReadReceipt>,
    pub total_count: u64,
}

impl fmt::Debug for LiveEventReceipts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveEventReceipts")
            .field("event_id", &"EventId(..)")
            .field("receipt_count", &self.receipts.len())
            .finish()
    }
}

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct LiveRoomSignalUpdate {
    pub receipts_by_event: Vec<LiveEventReceipts>,
    pub fully_read_event_id: Option<String>,
    pub typing_user_ids: Vec<String>,
}

impl fmt::Debug for LiveRoomSignalUpdate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveRoomSignalUpdate")
            .field("receipt_event_count", &self.receipts_by_event.len())
            .field(
                "receipt_count",
                &self
                    .receipts_by_event
                    .iter()
                    .map(|entry| entry.receipts.len())
                    .sum::<usize>(),
            )
            .field(
                "fully_read_event_present",
                &self.fully_read_event_id.is_some(),
            )
            .field("typing_user_count", &self.typing_user_ids.len())
            .finish()
    }
}

impl LiveEventReceiptSummaryUpdate {
    pub fn into_summary_with_profiles(
        self,
        profiles: &ProfileState,
        relevant_room_profiles: Option<&SharedMap<String, UserProfile>>,
        own_user_id: Option<&str>,
    ) -> LiveEventReceiptSummary {
        let mut summary =
            normalize_receipts(self.readers, profiles, relevant_room_profiles, own_user_id);
        summary.total_count = self.total_count;
        summary.overflow_count = self
            .total_count
            .saturating_sub(COMPACT_RECEIPT_READER_LIMIT as u64);
        summary
    }
}

impl LiveRoomSignalUpdate {
    /// Signals for a room whose profiles this caller does not hold.
    pub fn into_room_signals(self) -> RoomLiveSignals {
        self.into_room_signals_with_room_profiles(&ProfileState::default(), "", None, None)
    }

    pub fn into_room_signals_with_profiles(
        self,
        profiles: &ProfileState,
        room_id: &str,
        own_user_id: Option<&str>,
    ) -> RoomLiveSignals {
        self.into_room_signals_with_room_profiles(profiles, room_id, None, own_user_id)
    }

    /// `room_id` is the room these signals belong to: it is what the typing
    /// labels are resolved in, so a typer the timeline names is named here too
    /// (#2345).
    pub fn into_room_signals_with_room_profiles(
        self,
        profiles: &ProfileState,
        room_id: &str,
        relevant_room_profiles: Option<&SharedMap<String, UserProfile>>,
        own_user_id: Option<&str>,
    ) -> RoomLiveSignals {
        let receipts_by_event = self
            .receipts_by_event
            .into_iter()
            .map(|entry| {
                let receipts = normalize_receipts(
                    entry.receipts,
                    profiles,
                    relevant_room_profiles,
                    own_user_id,
                );
                (entry.event_id, receipts)
            })
            .collect();

        let typing_user_ids = sorted_unique(self.typing_user_ids);
        let typing_users = typing_user_ids
            .iter()
            .map(|user_id| LiveTypingUser {
                user_id: user_id.clone(),
                display_label: resolve_live_typing_label(profiles, room_id, user_id, own_user_id),
            })
            .collect();
        RoomLiveSignals {
            receipts_by_event,
            focused_receipts_by_event: BTreeMap::new(),
            thread_receipts_by_event: BTreeMap::new(),
            fully_read_event_id: self.fully_read_event_id,
            typing_user_ids,
            typing_users,
        }
    }
}

/// Resolve a receipt/Seen label using the same precedence as the display
/// projection. Core diagnostics call this function so source counts describe
/// the actual resolver rather than a second approximation of it.
pub fn resolve_live_receipt_profile(
    receipt: &LiveReadReceipt,
    profiles: &ProfileState,
    relevant_room_profiles: Option<&SharedMap<String, UserProfile>>,
    own_user_id: Option<&str>,
) -> super::profile::ProfileResolution {
    let own_profile = own_user_id
        .filter(|user_id| *user_id == receipt.user_id)
        .map(|_| &profiles.own);
    let relevant_room_profile =
        relevant_room_profiles.and_then(|room_profiles| room_profiles.get(&receipt.user_id));
    let user_profile = profiles.users.get(&receipt.user_id);
    let account_name = matrix_account_name(&receipt.user_id);
    let receipt_display_name = receipt
        .display_name
        .as_deref()
        .filter(|label| label.trim() != "Unknown user")
        // An account-name label is the #2347 fallback, not an observation of a
        // name: treat it as absent so a display name observed later still wins.
        .filter(|label| Some(label.trim()) != account_name);

    super::profile::resolve_people_label(super::profile::ProfileResolutionInput {
        user_id: Some(receipt.user_id.as_str()),
        local_alias: profiles
            .local_aliases
            .get(&receipt.user_id)
            .map(String::as_str),
        relevant_room_label: relevant_room_profile
            .and_then(|profile| profile.display_name.as_deref()),
        space_room_label: None,
        payload_label: receipt_display_name,
        cached_label: user_profile.and_then(|profile| profile.display_name.as_deref()),
        local_homeserver_label: own_profile.and_then(|profile| profile.display_name.as_deref()),
    })
}

/// The typing-line label of one typer in `room_id` (#2345): the room's member
/// name, then the account name, as the timeline labels the same person.
pub fn resolve_live_typing_label(
    profiles: &ProfileState,
    room_id: &str,
    user_id: &str,
    own_user_id: Option<&str>,
) -> Option<String> {
    super::profile::resolve_timeline_user_display_label_in_room(
        profiles,
        room_id,
        user_id,
        None,
        own_user_id,
    )
}

pub fn refresh_live_typing_user_display_projection(
    live_signals: &mut LiveSignalsState,
    profiles: &ProfileState,
    own_user_id: Option<&str>,
) -> bool {
    let mut rooms_to_update = Vec::new();
    for (room_id, room) in live_signals.rooms.iter() {
        let needs_update = room.typing_users.iter().any(|typing_user| {
            resolve_live_typing_label(profiles, room_id, &typing_user.user_id, own_user_id)
                != typing_user.display_label
        });
        if needs_update {
            rooms_to_update.push(room_id.clone());
        }
    }
    let mut changed = false;
    for room_id in rooms_to_update {
        let Some(room) = live_signals.rooms.get_mut(&room_id) else {
            continue;
        };
        for typing_user in &mut room.typing_users {
            let display_label =
                resolve_live_typing_label(profiles, &room_id, &typing_user.user_id, own_user_id);
            if typing_user.display_label != display_label {
                typing_user.display_label = display_label;
                changed = true;
            }
        }
    }
    refresh_live_receipt_display_projection(live_signals, profiles, own_user_id) || changed
}

pub fn refresh_live_receipt_display_projection(
    live_signals: &mut LiveSignalsState,
    profiles: &ProfileState,
    own_user_id: Option<&str>,
) -> bool {
    let mut rooms_to_update = Vec::new();
    for (room_id, room) in live_signals.rooms.iter() {
        let relevant_room_profiles = profiles.room_users.get(room_id);
        let needs_update = room.receipt_summaries().any(|summary| {
            summary.readers.iter().any(|receipt| {
                let enriched = enrich_live_receipt(
                    receipt.clone(),
                    profiles,
                    relevant_room_profiles,
                    own_user_id,
                );
                receipt.display_name != enriched.display_name
                    || receipt.original_display_label != enriched.original_display_label
                    || receipt.avatar != enriched.avatar
            })
        });
        if needs_update {
            rooms_to_update.push(room_id.clone());
        }
    }
    let mut changed = false;
    for room_id in rooms_to_update {
        let Some(room) = live_signals.rooms.get_mut(&room_id) else {
            continue;
        };
        let relevant_room_profiles = profiles.room_users.get(&room_id);
        for summary in room.receipt_summaries_mut() {
            for receipt in &mut summary.readers {
                let enriched = enrich_live_receipt(
                    receipt.clone(),
                    profiles,
                    relevant_room_profiles,
                    own_user_id,
                );
                if receipt.display_name != enriched.display_name
                    || receipt.original_display_label != enriched.original_display_label
                    || receipt.avatar != enriched.avatar
                {
                    *receipt = enriched;
                    changed = true;
                }
            }
        }
    }
    changed
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PresenceKind {
    Online,
    Away,
    Offline,
}

const COMPACT_RECEIPT_READER_LIMIT: usize = 3;

fn normalize_receipts(
    receipts: Vec<LiveReadReceipt>,
    profiles: &ProfileState,
    relevant_room_profiles: Option<&SharedMap<String, UserProfile>>,
    own_user_id: Option<&str>,
) -> LiveEventReceiptSummary {
    let mut by_user = BTreeMap::new();
    for receipt in receipts {
        // Exclude the current user's own receipts before building the readers
        // list — own reads (including reads on other devices) must not appear
        // in the displayed readers or affect the counts.
        if own_user_id.is_some_and(|own| own == receipt.user_id) {
            continue;
        }
        by_user
            .entry(receipt.user_id.clone())
            .and_modify(|existing: &mut LiveReadReceipt| {
                if receipt_is_newer(&receipt, existing) {
                    *existing = receipt.clone();
                }
            })
            .or_insert(receipt);
    }
    let mut readers = by_user.into_values().collect::<Vec<_>>();
    readers.sort_by(|left, right| {
        right
            .timestamp_ms
            .unwrap_or_default()
            .cmp(&left.timestamp_ms.unwrap_or_default())
            .then_with(|| left.user_id.cmp(&right.user_id))
    });

    let total_count = readers.len() as u64;
    let overflow_count = total_count.saturating_sub(COMPACT_RECEIPT_READER_LIMIT as u64);
    readers.truncate(COMPACT_RECEIPT_READER_LIMIT);
    let readers = readers
        .into_iter()
        .map(|receipt| enrich_live_receipt(receipt, profiles, relevant_room_profiles, own_user_id))
        .collect();

    LiveEventReceiptSummary {
        readers,
        total_count,
        overflow_count,
    }
}

fn receipt_is_newer(candidate: &LiveReadReceipt, existing: &LiveReadReceipt) -> bool {
    candidate.timestamp_ms.unwrap_or_default() >= existing.timestamp_ms.unwrap_or_default()
}

/// Resolve one receipt against borrowed current profile state, without sorting a list.
///
/// ```
/// use koushi_state::{LiveReadReceipt, ProfileState, enrich_live_receipt};
/// let receipt = LiveReadReceipt {
///     user_id: "@reader:example.org".into(), display_name: Some("Reader".into()),
///     original_display_label: String::new(), avatar: None, timestamp_ms: None,
/// };
/// let mut profiles = ProfileState::default();
/// profiles.local_aliases.insert(receipt.user_id.clone(), "Alias".into());
/// assert_eq!(enrich_live_receipt(receipt, &profiles, None, None).display_name.as_deref(), Some("Alias"));
/// ```
pub fn enrich_live_receipt(
    mut receipt: LiveReadReceipt,
    profiles: &ProfileState,
    relevant_room_profiles: Option<&SharedMap<String, UserProfile>>,
    own_user_id: Option<&str>,
) -> LiveReadReceipt {
    let own_profile = own_user_id
        .filter(|user_id| *user_id == receipt.user_id)
        .map(|_| &profiles.own);
    let relevant_room_profile =
        relevant_room_profiles.and_then(|room_profiles| room_profiles.get(&receipt.user_id));
    let user_profile = profiles.users.get(&receipt.user_id);
    let account_name = matrix_account_name(&receipt.user_id);

    let receipt_display_name = receipt
        .display_name
        .clone()
        .filter(|label| label.trim() != "Unknown user")
        // An account-name label is the #2347 fallback, not an observation of a
        // name: treat it as absent so a display name observed later still wins.
        .filter(|label| Some(label.trim()) != account_name);
    let receipt_original_display_label =
        (!receipt.original_display_label.trim().eq("Unknown user")
            && Some(receipt.original_display_label.trim()) != account_name)
            .then(|| receipt.original_display_label.clone());
    let original_source = receipt_original_display_label
        .as_deref()
        .filter(|label| !label.trim().is_empty())
        .or(receipt_display_name.as_deref())
        .or_else(|| relevant_room_profile.and_then(|profile| profile.display_name.as_deref()))
        .or_else(|| user_profile.and_then(|profile| profile.display_name.as_deref()))
        .or_else(|| own_profile.and_then(|profile| profile.display_name.as_deref()));
    let display_label =
        resolve_live_receipt_profile(&receipt, profiles, relevant_room_profiles, own_user_id).label;
    let original_display_label = original_source
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            user_profile
                .and_then(|profile| profile.display_name.as_deref())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned)
        })
        .or_else(|| {
            own_profile
                .and_then(|profile| profile.display_name.as_deref())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned)
        })
        .or_else(|| account_name.map(ToOwned::to_owned))
        .unwrap_or_else(|| "Unknown user".to_owned());
    receipt.display_name = Some(display_label);
    receipt.original_display_label = original_display_label;
    let profile_avatar = relevant_room_profile
        .and_then(|profile| profile.avatar.as_ref())
        .or_else(|| own_profile.and_then(|profile| profile.avatar.as_ref()))
        .or_else(|| user_profile.and_then(|profile| profile.avatar.as_ref()));
    if let (Some(receipt_avatar), Some(profile_avatar)) = (&receipt.avatar, profile_avatar) {
        if receipt_avatar.mxc_uri == profile_avatar.mxc_uri
            && receipt_avatar.thumbnail == AvatarThumbnailState::NotRequested
        {
            receipt.avatar = Some(profile_avatar.clone());
        }
    } else if receipt.avatar.is_none() {
        receipt.avatar = profile_avatar.cloned();
    }
    receipt
}

fn sorted_unique(mut values: Vec<String>) -> Vec<String> {
    values.sort();
    values.dedup();
    values
}
