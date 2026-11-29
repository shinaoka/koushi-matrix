//! Where a profile may write (#2157): the owner's allowed rooms, and the
//! narrowing a controller credential lays over them for one job.
//!
//! Only writes are restricted (`send_message`, thread replies, reactions,
//! edits, deletes). Reading is never restricted by this setting: an agent may
//! read every room its account has joined (epic decision 5).
//!
//! The owner's list is stored in the profile row and changed only by the owner
//! path. A narrowing is held in memory by the broker, set only by an
//! authenticated controller connection, has a mandatory expiry, and is always
//! *intersected* with the owner's list: a room the owner did not allow is never
//! allowed, whatever the narrowing names. An empty owner list means no
//! restriction, so a narrowing over it is the whole restriction.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use koushi_state::SpaceSummary;
use serde::Serialize;
use serde_json::{Value, json};

/// Entries one list may carry, so a row stays small.
pub const MAX_ENTRIES: usize = 256;
/// The longest a narrowing may last; a controller that died cannot strand one.
pub const MAX_NARROWING: Duration = Duration::from_secs(24 * 60 * 60);

/// Room ids and Space ids. A Space allows every room below it, sub-Spaces
/// included, as the account's snapshot knows them at the time of the call.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct AllowedRooms {
    pub rooms: Vec<String>,
    pub spaces: Vec<String>,
}

impl AllowedRooms {
    pub fn is_empty(&self) -> bool {
        self.rooms.is_empty() && self.spaces.is_empty()
    }

    /// Valid when every id looks like a room id (`!…`) and the list is small.
    pub fn is_valid(&self) -> bool {
        self.rooms.len() + self.spaces.len() <= MAX_ENTRIES
            && self.rooms.iter().chain(&self.spaces).all(|id| {
                id.starts_with('!') && id.len() <= 255 && !id.contains(char::is_whitespace)
            })
    }

    pub(crate) fn to_json(&self) -> Value {
        json!({"rooms": self.rooms, "spaces": self.spaces})
    }

    /// Reads a stored value. `None` for a shape that is not a list of ids, so
    /// the caller fails closed instead of reading a damaged list as "empty".
    pub(crate) fn from_json(value: &Value) -> Option<Self> {
        let ids = |key: &str| -> Option<Vec<String>> {
            match value.get(key) {
                None => Some(Vec::new()),
                Some(Value::Array(items)) => items
                    .iter()
                    .map(|item| item.as_str().map(str::to_owned))
                    .collect(),
                Some(_) => None,
            }
        };
        value.is_object().then_some(())?;
        Some(Self {
            rooms: ids("rooms")?,
            spaces: ids("spaces")?,
        })
    }

    /// Whether `room_id` is named, directly or through a Space.
    pub(crate) fn permits(&self, room_id: &str, spaces: &[SpaceSummary]) -> bool {
        if self.rooms.iter().any(|room| room == room_id) {
            return true;
        }
        let mut seen: HashSet<&str> = HashSet::new();
        let mut queue: Vec<&str> = self.spaces.iter().map(String::as_str).collect();
        while let Some(space_id) = queue.pop() {
            if !seen.insert(space_id) {
                continue;
            }
            if space_id == room_id {
                return true;
            }
            let Some(space) = spaces.iter().find(|space| space.space_id == space_id) else {
                continue;
            };
            for child in space
                .child_room_ids
                .iter()
                .chain(&space.parent_side_child_room_ids)
            {
                if child == room_id {
                    return true;
                }
                queue.push(child);
            }
        }
        false
    }
}

/// One controller narrowing of a profile.
#[derive(Clone, Debug)]
pub(crate) struct Narrowing {
    pub(crate) rooms: AllowedRooms,
    pub(crate) expires: Instant,
}

impl Narrowing {
    pub(crate) fn active(&self, now: Instant) -> bool {
        now < self.expires
    }
}

/// Why a write was refused, for the typed error.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Refusal {
    /// The owner's list does not name the room.
    Owner,
    /// A controller narrowing does not name the room.
    Narrowed,
    /// The owner surface's dispatcher did not name the room, or the delegate
    /// row has no list at all (which refuses everything).
    Delegate,
}

/// The write verdict: the owner's list (when set) and the live narrowing (when
/// any) must both name the room.
///
/// `delegate` is `Some` only for a row the owner surface created (D6/D16). It
/// is intersected with the owner's list, never merged into it, and an **empty**
/// delegate list refuses every room: for a delegate row "no list" is closed,
/// not open.
pub(crate) fn verdict(
    owner: &AllowedRooms,
    delegate: Option<&AllowedRooms>,
    narrowing: Option<&AllowedRooms>,
    room_id: &str,
    spaces: &[SpaceSummary],
) -> Result<(), Refusal> {
    if let Some(delegate) = delegate
        && !delegate.permits(room_id, spaces)
    {
        return Err(Refusal::Delegate);
    }
    if !owner.is_empty() && !owner.permits(room_id, spaces) {
        return Err(Refusal::Owner);
    }
    if let Some(narrowing) = narrowing
        && !narrowing.permits(room_id, spaces)
    {
        return Err(Refusal::Narrowed);
    }
    Ok(())
}

/// What the profile's status and the read-only IPC call show.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct AllowedRoomsView {
    /// The owner's list; both empty means no restriction by the owner.
    pub owner: AllowedRooms,
    /// The controller's narrowing while it lasts.
    pub narrowing: Option<NarrowingView>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct NarrowingView {
    pub rooms: AllowedRooms,
    /// Milliseconds left, rounded down; always above zero while shown.
    pub expires_in_ms: u64,
}

impl AllowedRoomsView {
    pub(crate) fn new(owner: &AllowedRooms, narrowing: Option<&Narrowing>, now: Instant) -> Self {
        Self {
            owner: owner.clone(),
            narrowing: narrowing.filter(|n| n.active(now)).map(|n| NarrowingView {
                rooms: n.rooms.clone(),
                expires_in_ms: u64::try_from(n.expires.saturating_duration_since(now).as_millis())
                    .unwrap_or(u64::MAX),
            }),
        }
    }

    pub(crate) fn to_json(&self) -> Value {
        json!({
            "restricted": !self.owner.is_empty() || self.narrowing.is_some(),
            "owner": self.owner,
            "narrowing": self.narrowing,
        })
    }
}

/// The typed refusal. It says which layer refused, never a bare
/// `not_permitted`.
pub(crate) fn refusal_error(refusal: Refusal) -> koushi_mcp::wire::WireError {
    use koushi_mcp::wire::{ErrorCode, WireError};
    let message = match refusal {
        Refusal::Owner => {
            "this agent profile may not write in this room: it is outside the allowed rooms the owner set; call allowed_rooms to see them"
        }
        Refusal::Narrowed => {
            "this agent profile may not write in this room right now: a job narrowed its allowed rooms; call allowed_rooms to see them"
        }
        Refusal::Delegate => {
            "this agent profile may not use this room: it is outside the rooms the dispatcher set for it; call allowed_rooms to see them"
        }
    };
    WireError::with_reason(ErrorCode::NotPermitted, "room_not_allowed", message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn space(id: &str, children: &[&str]) -> SpaceSummary {
        SpaceSummary {
            space_id: id.to_owned(),
            raw_name: None,
            display_name: id.to_owned(),
            avatar: None,
            join_rule: None,
            topic: None,
            child_room_ids: children.iter().map(|c| (*c).to_owned()).collect(),
            parent_side_child_room_ids: Vec::new(),
        }
    }

    fn rooms(rooms: &[&str], spaces: &[&str]) -> AllowedRooms {
        AllowedRooms {
            rooms: rooms.iter().map(|r| (*r).to_owned()).collect(),
            spaces: spaces.iter().map(|r| (*r).to_owned()).collect(),
        }
    }

    #[test]
    fn a_space_allows_its_rooms_and_sub_spaces_and_nothing_else() {
        let spaces = [space("!top", &["!a", "!sub"]), space("!sub", &["!b"])];
        let allowed = rooms(&[], &["!top"]);
        for room in ["!a", "!sub", "!b", "!top"] {
            assert!(allowed.permits(room, &spaces), "{room}");
        }
        assert!(!allowed.permits("!elsewhere", &spaces));
    }

    #[test]
    fn the_narrowing_never_widens_the_owners_list() {
        let owner = rooms(&["!one", "!two"], &[]);
        let narrowing = rooms(&["!two", "!three"], &[]);
        assert_eq!(verdict(&owner, None, Some(&narrowing), "!two", &[]), Ok(()));
        assert_eq!(
            verdict(&owner, None, Some(&narrowing), "!one", &[]),
            Err(Refusal::Narrowed)
        );
        // Named by the narrowing only: the owner's list still refuses.
        assert_eq!(
            verdict(&owner, None, Some(&narrowing), "!three", &[]),
            Err(Refusal::Owner)
        );
    }

    #[test]
    fn a_delegate_list_is_intersected_and_an_empty_one_refuses_everything() {
        let owner = rooms(&["!one", "!two"], &[]);
        let delegate = rooms(&["!two", "!three"], &[]);
        assert_eq!(verdict(&owner, Some(&delegate), None, "!two", &[]), Ok(()));
        assert_eq!(
            verdict(&owner, Some(&delegate), None, "!one", &[]),
            Err(Refusal::Delegate)
        );
        // Named by the delegate only: the owner's list still refuses.
        assert_eq!(
            verdict(&owner, Some(&delegate), None, "!three", &[]),
            Err(Refusal::Owner)
        );
        // The review's case: owner list empty, delegate list non-empty.
        let none = AllowedRooms::default();
        assert_eq!(verdict(&none, Some(&delegate), None, "!two", &[]), Ok(()));
        assert_eq!(
            verdict(&none, Some(&delegate), None, "!elsewhere", &[]),
            Err(Refusal::Delegate)
        );
        // A delegate row with no list is closed.
        assert_eq!(
            verdict(&none, Some(&none), None, "!two", &[]),
            Err(Refusal::Delegate)
        );
    }

    #[test]
    fn an_empty_owner_list_is_no_restriction() {
        assert_eq!(
            verdict(&AllowedRooms::default(), None, None, "!any", &[]),
            Ok(())
        );
    }

    #[test]
    fn a_damaged_stored_list_is_not_read_as_empty() {
        assert!(AllowedRooms::from_json(&json!({"rooms": "!a"})).is_none());
        assert!(AllowedRooms::from_json(&json!({"rooms": [1]})).is_none());
        assert!(AllowedRooms::from_json(&json!("x")).is_none());
        assert_eq!(
            AllowedRooms::from_json(&json!({"rooms": ["!a"]})),
            Some(rooms(&["!a"], &[]))
        );
    }
}
