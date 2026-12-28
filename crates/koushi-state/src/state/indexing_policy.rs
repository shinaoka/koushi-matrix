//! Local message-indexing policy per room, DM, and Space (#2780).
//!
//! Preferences are stored per account in [`crate::RoomPreference`] keyed by
//! room/Space id. Rust resolves the effective policy from the joined Space
//! graph already projected into [`AppState::spaces`] and
//! [`crate::RoomSummary::parent_space_ids`]. Explicit room/DM choices win;
//! otherwise any disabled ancestor Space stops the room, even through another
//! Space. Traversal is cycle-safe and deduplicates overlapping paths.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use super::AppState;

/// A stored local indexing choice for a room, DM, or Space.
///
/// `Allow` is meaningful for rooms/DMs (an explicit opt-in that overrides a
/// disabled ancestor Space). For a Space only `Disable` is stored; clearing the
/// Space override removes the field (`None`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LocalIndexingOverride {
    Allow,
    Disable,
}

/// Where an effective indexing policy came from.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LocalIndexingSource {
    AccountDefault,
    Room,
    Space { space_id: String },
}

/// Effective local indexing policy for one room/DM, plus its source.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EffectiveIndexingPolicy {
    pub enabled: bool,
    pub source: LocalIndexingSource,
    /// True when the room inherits a disabled Space rule.
    pub inherited_from_space: bool,
}

impl EffectiveIndexingPolicy {
    pub fn inherited_space_id(&self) -> Option<&str> {
        match &self.source {
            LocalIndexingSource::Space { space_id } => Some(space_id.as_str()),
            _ => None,
        }
    }
}

/// Stored override for one room/DM/Space id, if any.
pub fn indexing_override_for(state: &AppState, id: &str) -> Option<LocalIndexingOverride> {
    state
        .room_preferences
        .rooms
        .get(id)
        .and_then(|preference| preference.local_indexing)
}

/// Effective indexing policy for a room or DM.
pub fn effective_room_indexing_policy(state: &AppState, room_id: &str) -> EffectiveIndexingPolicy {
    match indexing_override_for(state, room_id) {
        Some(LocalIndexingOverride::Disable) => disabled_by_room(),
        Some(LocalIndexingOverride::Allow) => enabled_by_room(),
        None => {
            let disabled_spaces = disabled_space_ids(state);
            if disabled_spaces.is_empty() {
                return account_default();
            }
            let parents = parent_map(state);
            match disabled_ancestor_space(room_id, &parents, &disabled_spaces) {
                Some(space_id) => EffectiveIndexingPolicy {
                    enabled: false,
                    source: LocalIndexingSource::Space { space_id },
                    inherited_from_space: true,
                },
                None => account_default(),
            }
        }
    }
}

/// Effective policy for a Space's own settings surface: whether this Space
/// has a stored override and whether an ancestor Space disables it.
pub fn effective_space_indexing_policy(
    state: &AppState,
    space_id: &str,
) -> EffectiveIndexingPolicy {
    let own = indexing_override_for(state, space_id);
    if own == Some(LocalIndexingOverride::Disable) {
        return disabled_by_room();
    }
    let disabled_spaces = disabled_space_ids(state);
    if disabled_spaces.is_empty() {
        return account_default();
    }
    let parents = parent_map(state);
    match disabled_ancestor_space(space_id, &parents, &disabled_spaces) {
        Some(ancestor) => EffectiveIndexingPolicy {
            enabled: false,
            source: LocalIndexingSource::Space { space_id: ancestor },
            inherited_from_space: true,
        },
        None => account_default(),
    }
}

/// All known joined rooms whose effective policy is disabled.
pub fn disabled_indexing_rooms(state: &AppState) -> BTreeSet<String> {
    disabled_rooms_with(state, &|id| indexing_override_for(state, id))
}

/// Rooms disabled now or after any prefix of `pending`, the override changes
/// that are admitted but not in the state yet.
///
/// A policy sent while a change waits uses this union, so a room is never
/// indexed in between because one of the two sides had not caught up.
pub fn disabled_indexing_rooms_while_pending<'a>(
    state: &AppState,
    pending: impl IntoIterator<Item = (&'a str, Option<LocalIndexingOverride>)>,
) -> BTreeSet<String> {
    let mut disabled = disabled_indexing_rooms(state);
    let mut changes = HashMap::new();
    for (id, preference) in pending {
        changes.insert(id, preference);
        disabled.extend(disabled_rooms_with(state, &|id| {
            changes
                .get(id)
                .copied()
                .unwrap_or_else(|| indexing_override_for(state, id))
        }));
    }
    disabled
}

fn disabled_rooms_with(
    state: &AppState,
    override_for: &dyn Fn(&str) -> Option<LocalIndexingOverride>,
) -> BTreeSet<String> {
    let disabled_spaces = disabled_space_ids_with(state, override_for);
    let parents = if disabled_spaces.is_empty() {
        HashMap::new()
    } else {
        parent_map(state)
    };
    state
        .rooms
        .iter()
        .filter(|room| match override_for(&room.room_id) {
            Some(LocalIndexingOverride::Disable) => true,
            Some(LocalIndexingOverride::Allow) => false,
            None => disabled_ancestor_space(&room.room_id, &parents, &disabled_spaces).is_some(),
        })
        .map(|room| room.room_id.clone())
        .collect()
}

fn account_default() -> EffectiveIndexingPolicy {
    EffectiveIndexingPolicy {
        enabled: true,
        source: LocalIndexingSource::AccountDefault,
        inherited_from_space: false,
    }
}

fn disabled_by_room() -> EffectiveIndexingPolicy {
    EffectiveIndexingPolicy {
        enabled: false,
        source: LocalIndexingSource::Room,
        inherited_from_space: false,
    }
}

fn enabled_by_room() -> EffectiveIndexingPolicy {
    EffectiveIndexingPolicy {
        enabled: true,
        source: LocalIndexingSource::Room,
        inherited_from_space: false,
    }
}

/// Joined Spaces with a stored disable override.
fn disabled_space_ids(state: &AppState) -> HashSet<&str> {
    disabled_space_ids_with(state, &|id| indexing_override_for(state, id))
}

fn disabled_space_ids_with<'a>(
    state: &'a AppState,
    override_for: &dyn Fn(&str) -> Option<LocalIndexingOverride>,
) -> HashSet<&'a str> {
    state
        .spaces
        .iter()
        .filter(|space| override_for(&space.space_id) == Some(LocalIndexingOverride::Disable))
        .map(|space| space.space_id.as_str())
        .collect()
}

/// Build child → parent Space edges once from both sides of the projection.
fn parent_map(state: &AppState) -> HashMap<&str, BTreeSet<&str>> {
    let mut parents: HashMap<&str, BTreeSet<&str>> = HashMap::new();
    for space in &state.spaces {
        for child in space
            .child_room_ids
            .iter()
            .chain(space.parent_side_child_room_ids.iter())
        {
            parents
                .entry(child.as_str())
                .or_default()
                .insert(space.space_id.as_str());
        }
    }
    for room in state.rooms.iter() {
        for parent in &room.parent_space_ids {
            parents
                .entry(room.room_id.as_str())
                .or_default()
                .insert(parent.as_str());
        }
    }
    parents
}

/// Find a disabled ancestor Space using the joined Space graph.
fn disabled_ancestor_space(
    room_id: &str,
    parents: &HashMap<&str, BTreeSet<&str>>,
    disabled_spaces: &HashSet<&str>,
) -> Option<String> {
    let mut visited: HashSet<&str> = HashSet::new();
    let mut queue: VecDeque<&str> = VecDeque::new();
    let mut disabled: BTreeSet<String> = BTreeSet::new();
    if let Some(initial) = parents.get(room_id) {
        for parent in initial {
            if visited.insert(parent) {
                queue.push_back(parent);
            }
        }
    }
    while let Some(space_id) = queue.pop_front() {
        if disabled_spaces.contains(space_id) {
            disabled.insert(space_id.to_owned());
        }
        if let Some(next) = parents.get(space_id) {
            for parent in next {
                if visited.insert(parent) {
                    queue.push_back(parent);
                }
            }
        }
    }
    disabled.into_iter().next()
}
