//! Where a click on a person or a Matrix link in a message leads: a profile in
//! the right column, a joined room, or the join preview of Explore.

use gpui_kit::*;
use koushi_gpui_bridge::protocol::{CoreCommand, RoomCommand};
use koushi_gpui_timeline::links::{Link, parse};

use crate::{
    panels::{self, Panel},
    sidebar::dispatch,
    store::Store,
};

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
