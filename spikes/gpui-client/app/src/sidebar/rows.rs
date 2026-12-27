//! The room list as one flat list of rows, so that it can be virtualised and
//! walked with the keyboard. Pure: Core's `SidebarModel` goes in, rows come out.

use std::collections::HashSet;

use koushi_gpui_bridge::state::{
    RoomListItem, SidebarModel, SidebarSectionBound, normalize_cjk_search_text,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Invitations,
    Favourites,
    Rooms,
    People,
    LowPriority,
    NotJoined,
}

impl Section {
    pub fn id(self) -> &'static str {
        match self {
            Self::Invitations => "invitations",
            Self::Favourites => "favourites",
            Self::Rooms => "rooms",
            Self::People => "people",
            Self::LowPriority => "low-priority",
            Self::NotJoined => "not-joined",
        }
    }

    /// The catalogue id of the section's title.
    pub fn title_id(self) -> &'static str {
        match self {
            Self::Invitations => "workspace.invites",
            Self::Favourites => "workspace.favourites",
            Self::Rooms => "roomList.categoryRooms",
            Self::People => "roomList.categoryDms",
            Self::LowPriority => "workspace.lowPriority",
            Self::NotJoined => "workspace.notJoined",
        }
    }
}

/// What one line of the list is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Header(Section),
    Invite(usize),
    Room { section: Section, index: usize },
    More(Section),
    NoMatches,
}

/// A stable name for a row, so that the keyboard cursor survives the list
/// changing under it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Header(Section),
    Invite(String),
    Room(String),
    More(Section),
}

pub fn items(model: &SidebarModel, section: Section) -> &[RoomListItem] {
    match section {
        Section::Favourites => &model.sections.favourites,
        Section::Rooms => &model.sections.rooms,
        Section::People => &model.sections.people,
        Section::LowPriority => &model.sections.low_priority,
        Section::NotJoined => &model.sections.not_joined,
        Section::Invitations => &[],
    }
}

pub fn bound(model: &SidebarModel, section: Section) -> Option<SidebarSectionBound> {
    match section {
        Section::Rooms => model.section_bounds.rooms,
        Section::People => model.section_bounds.dms,
        Section::LowPriority => model.section_bounds.low_priority,
        _ => None,
    }
}

/// Whether the section ends in a row that shows the rest of it.
pub fn can_unfold(model: &SidebarModel, section: Section) -> bool {
    bound(model, section).is_some_and(|bound| bound.shows_expand_control && !bound.expanded)
}

/// Whether the section's header offers to go back to its first rooms. It is
/// there and not at the end of the list, which can be a long way down.
pub fn can_fold(model: &SidebarModel, section: Section) -> bool {
    bound(model, section).is_some_and(|bound| bound.shows_expand_control && bound.expanded)
}

pub fn is_collapsed(model: &SidebarModel, local: &HashSet<Section>, section: Section) -> bool {
    match section {
        Section::Rooms => model.rooms_collapsed,
        Section::People => model.dms_collapsed,
        Section::LowPriority => model.low_priority_collapsed,
        other => local.contains(&other),
    }
}

/// Whether `room` matches the text typed into the filter.
pub fn matches_filter(room: &RoomListItem, filter: &str) -> bool {
    let needle = normalize_cjk_search_text(filter.trim());
    needle.is_empty() || normalize_cjk_search_text(&room.display_name).contains(&needle)
}

/// Indices into `items(model, section)` of the rows to draw: Core's bound,
/// then the pinned open room; every match while a filter is typed. Favourites
/// are listed on their own, so Rooms leaves them out.
pub fn visible_indices(model: &SidebarModel, section: Section, filter: &str) -> Vec<usize> {
    let list = items(model, section);
    let hidden_by_favourites =
        |room: &RoomListItem| section == Section::Rooms && room.tags.favourite.is_some();
    if !filter.trim().is_empty() {
        return (0..list.len())
            .filter(|index| {
                matches_filter(&list[*index], filter) && !hidden_by_favourites(&list[*index])
            })
            .collect();
    }
    let mut picked: Vec<usize> = match bound(model, section) {
        Some(bound) => (0..list.len())
            .take(bound.visible_count)
            .chain(bound.pinned_row_index.filter(|index| *index < list.len()))
            .collect(),
        None => (0..list.len()).collect(),
    };
    picked.retain(|index| !hidden_by_favourites(&list[*index]));
    picked
}

/// How many rooms the section holds, ignoring the bound.
pub fn total(model: &SidebarModel, section: Section) -> usize {
    items(model, section)
        .iter()
        .filter(|room| !(section == Section::Rooms && room.tags.favourite.is_some()))
        .count()
}

pub struct Inputs<'a> {
    pub model: &'a SidebarModel,
    pub invites: usize,
    pub filter: &'a str,
    pub collapsed_locally: &'a HashSet<Section>,
}

const ORDER: [Section; 5] = [
    Section::Favourites,
    Section::Rooms,
    Section::People,
    Section::LowPriority,
    Section::NotJoined,
];

pub fn flatten(inputs: &Inputs) -> Vec<Row> {
    let Inputs {
        model,
        invites,
        filter,
        collapsed_locally,
    } = *inputs;
    let filtering = !filter.trim().is_empty();
    let mut rows = Vec::new();
    // Invitations live in the bell's main-pane view, not in the list.
    if false && invites > 0 && !filtering {
        rows.push(Row::Header(Section::Invitations));
        if !is_collapsed(model, collapsed_locally, Section::Invitations) {
            rows.extend((0..invites).map(Row::Invite));
        }
    }
    let mut any = false;
    for section in ORDER {
        let all = total(model, section);
        if all == 0 {
            continue;
        }
        let indices = visible_indices(model, section, filter);
        if filtering && indices.is_empty() {
            continue;
        }
        any = true;
        rows.push(Row::Header(section));
        if is_collapsed(model, collapsed_locally, section) {
            continue;
        }
        rows.extend(
            indices
                .into_iter()
                .map(|index| Row::Room { section, index }),
        );
        if !filtering && can_unfold(model, section) {
            rows.push(Row::More(section));
        }
    }
    if filtering && !any {
        rows.push(Row::NoMatches);
    }
    rows
}

pub fn key_of(row: &Row, model: &SidebarModel, invite_ids: &[String]) -> Option<Key> {
    match row {
        Row::Header(section) => Some(Key::Header(*section)),
        Row::Invite(index) => invite_ids.get(*index).cloned().map(Key::Invite),
        Row::Room { section, index } => items(model, *section)
            .get(*index)
            .map(|room| Key::Room(room.room_id.clone())),
        Row::More(section) => Some(Key::More(*section)),
        Row::NoMatches => None,
    }
}

/// The row the keyboard cursor moves to from `current` by `step`, over the rows
/// that can hold it. Stops at both ends.
pub fn move_cursor(keys: &[Option<Key>], current: Option<&Key>, step: isize) -> Option<Key> {
    let at = current.and_then(|key| keys.iter().position(|k| k.as_ref() == Some(key)));
    let stops: Vec<usize> = keys
        .iter()
        .enumerate()
        .filter_map(|(index, key)| key.as_ref().map(|_| index))
        .collect();
    if stops.is_empty() {
        return None;
    }
    let next = match at.and_then(|at| stops.iter().position(|stop| *stop == at)) {
        Some(position) => (position as isize + step).clamp(0, stops.len() as isize - 1) as usize,
        None if step > 0 => 0,
        None => stops.len() - 1,
    };
    keys[stops[next]].clone()
}

/// The section a key belongs to: its own for a header, else the one whose
/// header precedes it.
pub fn section_of(rows: &[Row], at: usize) -> Option<Section> {
    rows[..=at.min(rows.len().saturating_sub(1))]
        .iter()
        .rev()
        .find_map(|row| match row {
            Row::Header(section) => Some(*section),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(room: &str) -> Option<Key> {
        Some(Key::Room(room.to_owned()))
    }

    fn room(name: &str) -> RoomListItem {
        serde_json::from_value(serde_json::json!({
            "room_id": "!room:example.invalid",
            "display_name": name,
            "avatar": null,
            "tags": {},
            "unread_count": 0,
            "highlight_count": 0,
        }))
        .unwrap()
    }

    #[core::prelude::v1::test]
    fn filter_conversations_matches_either_width() {
        let full_width = room("ＡＢＣ研究室");
        let half_width = room("ABC研究室");
        assert!(matches_filter(&full_width, "abc"));
        assert!(matches_filter(&half_width, "ａｂｃ"));
        assert!(matches_filter(&room("セミナー"), "ｾﾐﾅｰ"));
    }

    #[core::prelude::v1::test]
    fn cursor_stops_at_the_ends_and_starts_at_either_end() {
        let keys = vec![Some(Key::Header(Section::Rooms)), key("a"), None, key("b")];
        assert_eq!(move_cursor(&keys, None, 1), keys[0].clone());
        assert_eq!(move_cursor(&keys, None, -1), key("b"));
        assert_eq!(move_cursor(&keys, key("a").as_ref(), 1), key("b"));
        assert_eq!(move_cursor(&keys, key("b").as_ref(), 1), key("b"));
        assert_eq!(
            move_cursor(&keys, key("a").as_ref(), -1),
            Some(Key::Header(Section::Rooms))
        );
        assert_eq!(move_cursor(&[None], None, 1), None);
    }

    #[core::prelude::v1::test]
    fn a_vanished_cursor_row_restarts() {
        let keys = vec![key("a"), key("b")];
        assert_eq!(move_cursor(&keys, key("gone").as_ref(), 1), key("a"));
    }

    #[core::prelude::v1::test]
    fn section_of_finds_the_header_above() {
        let rows = vec![
            Row::Header(Section::Rooms),
            Row::Room {
                section: Section::Rooms,
                index: 0,
            },
            Row::Header(Section::People),
            Row::Room {
                section: Section::People,
                index: 0,
            },
        ];
        assert_eq!(section_of(&rows, 1), Some(Section::Rooms));
        assert_eq!(section_of(&rows, 2), Some(Section::People));
        assert_eq!(section_of(&rows, 3), Some(Section::People));
    }
}
