//! #2216: the room-wide "Mark all as read" action clears the main timeline and
//! every thread unread this device observed for the room, and settles the
//! attention counts in the same reduce. A room list that moved past the written
//! boundary keeps its counts, exactly like the main-timeline read.

use super::*;
use crate::state::{RoomSummary, ThreadRootAttention, ThreadsListState};

const READ_ROOM: &str = "!read:example.invalid";
const OTHER_ROOM: &str = "!other:example.invalid";
const ROOT: &str = "$root:example.invalid";
const REPLY: &str = "$reply:example.invalid";

fn thread_row() -> crate::state::ThreadsListItem {
    crate::state::ThreadsListItem {
        root_preview_formulas: Vec::new(),
        latest_preview_formulas: Vec::new(),
        room_id: READ_ROOM.to_owned(),
        root_event_id: ROOT.to_owned(),
        root_sender: "@alice:example.invalid".to_owned(),
        root_sender_label: Some("Alice".to_owned()),
        root_body_preview: Some("Root".to_owned()),
        root_timestamp_ms: Some(42_000),
        latest_event_id: Some(REPLY.to_owned()),
        latest_sender: Some("@bob:example.invalid".to_owned()),
        latest_sender_label: Some("Bob".to_owned()),
        latest_body_preview: Some("Reply".to_owned()),
        latest_timestamp_ms: Some(43_000),
        reply_count: 1,
        unread_count: 3,
    }
}

fn thread_only_unread_room() -> RoomSummary {
    let mut room = test_room(READ_ROOM, None);
    room.marked_unread = false;
    room.unread_count = 0;
    room.notification_count = 0;
    room.highlight_count = 0;
    room.thread_unread_count = 3;
    room.thread_highlight_count = 1;
    room.recency_stamp = Some(43);
    room.latest_event = Some(latest_event(REPLY, 43_000));
    room
}

fn state_with_thread_unread() -> AppState {
    let mut state = ready_state();
    state.rooms = (vec![thread_only_unread_room(), test_room(OTHER_ROOM, None)]).into();
    state.thread_unread.insert(
        (READ_ROOM.to_owned(), ROOT.to_owned()),
        ThreadRootAttention {
            unread: 3,
            highlight: 1,
        },
    );
    state.thread_unread.insert(
        (
            OTHER_ROOM.to_owned(),
            "$other-root:example.invalid".to_owned(),
        ),
        ThreadRootAttention {
            unread: 2,
            highlight: 0,
        },
    );
    reduce(
        &mut state,
        AppAction::OpenThreadsList {
            request_id: 1,
            room_id: "home".to_owned(),
        },
    );
    reduce(
        &mut state,
        AppAction::ThreadsListOpened {
            request_id: 1,
            room_id: "home".to_owned(),
            items: vec![thread_row()],
            end_reached: true,
        },
    );
    state
}

#[test]
fn room_wide_read_clears_the_room_threads_and_keeps_other_rooms() {
    let mut state = state_with_thread_unread();

    let effects = reduce(
        &mut state,
        AppAction::RoomAndThreadsMarkedAsReadSucceeded {
            request_id: 7,
            room_id: READ_ROOM.to_owned(),
            boundary_event_id: Some(REPLY.to_owned()),
        },
    );

    let room = state
        .rooms
        .iter()
        .find(|room| room.room_id == READ_ROOM)
        .expect("room in the projection");
    assert_eq!(room.unread_count, 0);
    assert_eq!(room.thread_unread_count, 0);
    assert_eq!(room.thread_highlight_count, 0);
    assert_eq!(room.notification_count, 0);
    assert_eq!(room.highlight_count, 0);
    assert!(
        !state
            .thread_unread
            .contains_key(&(READ_ROOM.to_owned(), ROOT.to_owned())),
        "the observed thread unread is covered by the room-wide receipt"
    );
    assert!(
        state.thread_unread.contains_key(&(
            OTHER_ROOM.to_owned(),
            "$other-root:example.invalid".to_owned()
        )),
        "another room's thread unread is a different scope"
    );
    match &state.threads_list {
        ThreadsListState::Open { items, .. } => {
            let row = items
                .iter()
                .find(|item| item.room_id == READ_ROOM && item.root_event_id == ROOT)
                .expect("read room thread row");
            assert_eq!(row.unread_count, 0, "the Threads row clears too");
        }
        other => panic!("threads list should stay open, got {other:?}"),
    }
    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged)));
    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::RoomListChanged)));
}

#[test]
fn room_wide_read_keeps_counts_when_the_room_list_moved_past_the_boundary() {
    let mut state = state_with_thread_unread();
    let mut moved_on = thread_only_unread_room();
    moved_on.latest_event = Some(latest_event("$newer:example.invalid", 44_000));
    moved_on.recency_stamp = Some(44);
    state.rooms[0] = moved_on;

    reduce(
        &mut state,
        AppAction::RoomAndThreadsMarkedAsReadSucceeded {
            request_id: 7,
            room_id: READ_ROOM.to_owned(),
            boundary_event_id: Some(REPLY.to_owned()),
        },
    );

    let room = state
        .rooms
        .iter()
        .find(|room| room.room_id == READ_ROOM)
        .expect("room in the projection");
    assert_eq!(room.thread_unread_count, 3);
    assert!(
        state
            .thread_unread
            .contains_key(&(READ_ROOM.to_owned(), ROOT.to_owned())),
        "a thread reply after the written boundary is still unread"
    );
}
