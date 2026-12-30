//! Where a click on a person or a Matrix link in a message leads: a profile in
//! the right column, a joined room, or the join preview of Explore.

use gpui_kit::*;
use koushi_gpui_bridge::protocol::{CoreCommand, RoomCommand};

use crate::{
    panels::{self, Panel},
    sidebar::dispatch,
    store::Store,
};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Link {
    User(String),
    /// An event link goes to its room, as in the shipped client.
    Room {
        id_or_alias: String,
        via: Vec<String>,
    },
}

fn decode(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let byte = segment.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(byte, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `sigil` then a name, a colon and a server.
fn well_formed(entity: &str) -> bool {
    let mut chars = entity.chars();
    matches!(chars.next(), Some('@' | '#' | '!'))
        && entity[1..]
            .split_once(':')
            .is_some_and(|(local, server)| !local.is_empty() && !server.is_empty())
        && !entity.contains(char::is_whitespace)
}

/// Servers to try from one link; a link names three as a rule.
const MAX_VIA: usize = 5;

fn via_servers(query: &str) -> Vec<String> {
    query
        .split('&')
        .filter_map(|pair| pair.strip_prefix("via="))
        .filter_map(decode)
        .map(|server| server.trim().to_owned())
        .filter(|server| !server.is_empty())
        .fold(Vec::new(), |mut servers, server| {
            if servers.len() < MAX_VIA && !servers.contains(&server) {
                servers.push(server);
            }
            servers
        })
}

fn link(entity: String, event: Option<String>, query: &str) -> Option<Link> {
    if !well_formed(&entity) {
        return None;
    }
    if entity.starts_with('@') {
        // A user link has no room, so more than the user is not one.
        return event.is_none().then_some(Link::User(entity));
    }
    if event
        .as_deref()
        .is_some_and(|e| !e.starts_with('$') || e.len() < 2)
    {
        return None;
    }
    let mut via = via_servers(query);
    if via.is_empty()
        && let Some((_, server)) = entity.split_once(':')
    {
        via.push(server.to_owned());
    }
    Some(Link::Room {
        id_or_alias: entity,
        via,
    })
}

/// A `matrix.to` link or a `matrix:` URI to a person, room or event.
pub(crate) fn parse(url: &str) -> Option<Link> {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("matrix:") {
        let rest = &url["matrix:".len()..];
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let path = path.split('#').next().unwrap_or_default();
        let segments: Vec<String> = path
            .split('/')
            .filter(|s| !s.is_empty())
            .map(decode)
            .collect::<Option<_>>()?;
        let sigil = match segments.first()?.as_str() {
            "u" => '@',
            "r" => '#',
            "roomid" => '!',
            _ => return None,
        };
        let entity = format!("{sigil}{}", segments.get(1)?);
        let event = match segments.get(2..) {
            None | Some([]) => None,
            Some([marker, id]) if marker == "e" => Some(format!("${id}")),
            Some(_) => return None,
        };
        return link(entity, event, query);
    }
    let rest = ["https://", "http://"]
        .iter()
        .find_map(|scheme| lower.starts_with(scheme).then(|| &url[scheme.len()..]))?;
    let (host, fragment) = rest.split_once('#')?;
    let host = host.trim_end_matches('/').to_ascii_lowercase();
    if host != "matrix.to" && host != "www.matrix.to" {
        return None;
    }
    let fragment = fragment.strip_prefix('/')?;
    let (path, query) = fragment.split_once('?').unwrap_or((fragment, ""));
    let segments: Vec<String> = path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(decode)
        .collect::<Option<_>>()?;
    let mut segments = segments.into_iter();
    let entity = segments.next()?;
    let event = segments.next();
    if segments.next().is_some() {
        return None;
    }
    link(entity, event, query)
}

/// The profile of `user_id` as a member of `room_id`.
pub(crate) fn open_profile(room_id: &str, user_id: &str, cx: &mut App) {
    panels::open(
        Panel::Member {
            room_id: room_id.to_owned(),
            user_id: user_id.to_owned(),
        },
        cx,
    );
}

/// Opens a room by id or alias: selects it if already joined, otherwise opens
/// its join preview in Explore.
pub(crate) fn open_room(
    id_or_alias: String,
    via: Vec<String>,
    store: &Entity<Store>,
    cx: &mut App,
) {
    let state = store.read(cx).state().clone();
    if state.rooms.iter().any(|room| room.room_id == id_or_alias) {
        store.read(cx).bridge().select_room(id_or_alias);
        return;
    }
    let store = store.clone();
    panels::with_app(cx, move |app, window, cx| {
        app.show_explore(false, window, cx);
        dispatch(&store, cx, "preview the room", |request_id| {
            CoreCommand::Room(RoomCommand::PreviewJoinTarget {
                request_id,
                room_id_or_alias: id_or_alias,
                via_servers: via,
            })
        });
    });
}

/// Acts on a Matrix link; false when `url` is an ordinary one, which the
/// caller opens in the browser.
pub(crate) fn open(url: &str, store: &Entity<Store>, cx: &mut App) -> bool {
    let Some(link) = parse(url) else {
        return false;
    };
    let state = store.read(cx).state().clone();
    match link {
        Link::User(user_id) => {
            // The profile belongs to a room: the open one.
            let Some(room_id) = state.navigation.active_room_id.as_deref() else {
                return false;
            };
            open_profile(room_id, &user_id, cx);
        }
        Link::Room { id_or_alias, via } => {
            open_room(id_or_alias, via, store, cx);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn room(id: &str, via: &[&str]) -> Option<Link> {
        Some(Link::Room {
            id_or_alias: id.into(),
            via: via.iter().map(|s| s.to_string()).collect(),
        })
    }

    #[test]
    fn matrix_to_links() {
        assert_eq!(
            parse("https://matrix.to/#/@member:example.invalid"),
            Some(Link::User("@member:example.invalid".into()))
        );
        assert_eq!(
            parse("https://matrix.to/#/%23room%3Aexample.invalid?via=a.invalid&via=b.invalid"),
            room("#room:example.invalid", &["a.invalid", "b.invalid"])
        );
        assert_eq!(
            parse("https://matrix.to/#/!id:example.invalid/$event"),
            room("!id:example.invalid", &["example.invalid"])
        );
        assert_eq!(parse("https://matrix.to/#/@m:example.invalid/$e"), None);
        assert_eq!(parse("https://matrix.to/#/!id:example.invalid/event"), None);
        assert_eq!(parse("https://example.invalid/#/@m:example.invalid"), None);
        assert_eq!(parse("https://matrix.to/"), None);
        assert_eq!(parse("https://matrix.to/#/nothing"), None);
    }

    #[test]
    fn matrix_uris() {
        assert_eq!(
            parse("matrix:u/member:example.invalid"),
            Some(Link::User("@member:example.invalid".into()))
        );
        assert_eq!(
            parse("matrix:r/room:example.invalid?via=a.invalid"),
            room("#room:example.invalid", &["a.invalid"])
        );
        assert_eq!(
            parse("matrix:roomid/id:example.invalid/e/event"),
            room("!id:example.invalid", &["example.invalid"])
        );
        let many: String = (0..50).map(|n| format!("&via=s{n}.invalid&via=")).collect();
        let Some(Link::Room { via, .. }) = parse(&format!(
            "matrix:r/room:example.invalid?via=s0.invalid{many}"
        )) else {
            panic!("a room link");
        };
        assert_eq!(via.len(), MAX_VIA);
        assert_eq!(via[..2], ["s0.invalid", "s1.invalid"]);
        assert_eq!(parse("matrix:x/a:b"), None);
        assert_eq!(parse("matrix:u/a:b/e/c"), None);
    }
}
