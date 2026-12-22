//! #2367: every Recent row source publishes its sender label through one
//! Rust-owned policy, so the same event keeps its resolved name across
//! resolver rows, canonical windows, window release and latest-event rows.

use super::super::tests::unread_diagnostic_room;
use super::incremental_tests::{apply_update, open_activity_state, recent_rows};
use super::*;
use koushi_sdk::MatrixTimelineItem;
use koushi_state::{RoomLatestEventSummary, RoomLiveSignals, UserProfile};

const PEER: &str = "@peer:example.invalid";
const EVENT: &str = "$peer-message:example.invalid";
const MARKER: &str = "$fully-read:example.invalid";

fn dm_room_id(index: usize) -> String {
    format!("!sender-label-{index}:example.invalid")
}

fn peer_avatar() -> AvatarImage {
    AvatarImage {
        mxc_uri: "mxc://example.invalid/peer-avatar".to_owned(),
        thumbnail: Default::default(),
    }
}

fn member(display_name: Option<&str>) -> UserProfile {
    UserProfile {
        user_id: PEER.to_owned(),
        display_name: display_name.map(ToOwned::to_owned),
        display_label: display_name.unwrap_or_default().to_owned(),
        original_display_label: display_name.unwrap_or_default().to_owned(),
        mention_search_terms: Vec::new(),
        avatar: Some(peer_avatar()),
    }
}

fn set_room_member_name(state: &mut AppState, room_id: &str, display_name: Option<&str>) {
    state
        .profile
        .room_users
        .entry(room_id.to_owned())
        .or_default()
        .insert(PEER.to_owned(), member(display_name));
}

/// Open Activity over `rooms` DM rooms, each with a matching fully-read
/// marker, and no profile for the peer yet.
fn state_with_dm_rooms(rooms: usize) -> AppState {
    let mut state = open_activity_state(
        (0..rooms)
            .map(|index| {
                let mut room = unread_diagnostic_room(&dm_room_id(index));
                room.is_dm = true;
                room.dm_user_ids = vec![PEER.to_owned()];
                room
            })
            .collect(),
    );
    for index in 0..rooms {
        state.live_signals.rooms.insert(
            dm_room_id(index),
            RoomLiveSignals {
                fully_read_event_id: Some(MARKER.to_owned()),
                ..Default::default()
            },
        );
    }
    state
}

fn event_id_in(index: usize) -> String {
    if index == 0 {
        EVENT.to_owned()
    } else {
        format!("$peer-message-{index}:example.invalid")
    }
}

/// Feed the peer's event through the production resolver converter and
/// `ingest_resolution_rows`, exactly as a background history resolution does.
fn ingest_resolver_row(projection: &mut ActivityProjection, state: &AppState, index: usize) {
    projection.record_resolution_request_markers(&[ActivityResolutionRequest {
        room_id: dm_room_id(index),
        fully_read_event_id: Some(MARKER.to_owned()),
        own_user_id: "@synthetic:example.invalid".to_owned(),
    }]);
    let row = crate::activity_resolution::activity_row(&MatrixTimelineItem {
        room_id: dm_room_id(index),
        event_id: event_id_in(index),
        sender: PEER.to_owned(),
        timestamp_ms: 5_000 + index as u64,
        body: "synthetic body".to_owned(),
        formatted_body: None,
        formatted_mentions: None,
        thread_root: None,
    });
    projection.ingest_resolution_rows(vec![row], state);
}

/// The canonical row the timeline actor derives for the same event, carrying
/// the SDK sender-profile hint (or none).
fn canonical_row(index: usize, hint: Option<&str>) -> ActivityRow {
    let mut row = ActivityRow::event(
        dm_room_id(index),
        event_id_in(index),
        Some(PEER.to_owned()),
        String::new(),
        hint.map(ToOwned::to_owned),
        Some("synthetic body".to_owned()),
        5_000 + index as u64,
        false,
        false,
    );
    row.sender_avatar = Some(peer_avatar());
    row
}

fn row_for(state: &AppState, event_id: &str) -> ActivityRow {
    recent_rows(state)
        .into_iter()
        .find(|row| row.event_id.as_deref() == Some(event_id))
        .unwrap_or_else(|| panic!("Recent has a row for {event_id}"))
}

fn label_of(state: &AppState, event_id: &str) -> Option<String> {
    row_for(state, event_id).sender_label
}

/// Test 1 — the issue's recipe: a resolver row and the canonical row for the
/// same event must agree on sender identity and label.
#[test]
fn resolver_and_canonical_rows_for_one_event_publish_the_same_sender_label() {
    let mut state = state_with_dm_rooms(1);
    set_room_member_name(&mut state, &dm_room_id(0), Some("Synthetic Peer"));
    let mut projection = ActivityProjection::default();

    ingest_resolver_row(&mut projection, &state, 0);
    assert!(apply_update(&mut projection, &mut state));
    let resolver = row_for(&state, EVENT);
    assert_eq!(
        resolver.sender_avatar.as_ref(),
        Some(&peer_avatar()),
        "the room-scoped member avatar is already present"
    );

    projection.reconcile_canonical_window(
        dm_room_id(0),
        vec![canonical_row(0, Some("Synthetic Peer"))],
        Vec::new(),
        Vec::new(),
    );
    apply_update(&mut projection, &mut state);
    let canonical = row_for(&state, EVENT);

    assert_eq!(resolver.sender_id, canonical.sender_id);
    assert_eq!(resolver.sender_label, canonical.sender_label);
    assert_eq!(canonical.sender_label.as_deref(), Some("Synthetic Peer"));
}

/// Test 2 — the same event keeps its resolved name before the room is opened,
/// after canonical reconciliation, and after the window is released while the
/// resolver copy remains.
#[test]
fn an_event_keeps_its_sender_name_across_open_reconcile_and_release() {
    let mut state = state_with_dm_rooms(1);
    set_room_member_name(&mut state, &dm_room_id(0), Some("Synthetic Peer"));
    let mut projection = ActivityProjection::default();

    ingest_resolver_row(&mut projection, &state, 0);
    assert!(apply_update(&mut projection, &mut state));
    assert_eq!(
        label_of(&state, EVENT).as_deref(),
        Some("Synthetic Peer"),
        "before opening the room"
    );

    projection.reconcile_canonical_window(
        dm_room_id(0),
        vec![canonical_row(0, Some("Synthetic Peer"))],
        Vec::new(),
        Vec::new(),
    );
    apply_update(&mut projection, &mut state);
    assert_eq!(
        label_of(&state, EVENT).as_deref(),
        Some("Synthetic Peer"),
        "after canonical reconciliation"
    );

    projection.release_canonical_window(&dm_room_id(0));
    apply_update(&mut projection, &mut state);
    assert_eq!(
        label_of(&state, EVENT).as_deref(),
        Some("Synthetic Peer"),
        "after the canonical window is released"
    );
}

/// Test 2b — a genuine SDK hint the canonical window supplied stays with the
/// event after the window is released, even when no profile cache knows the
/// name, instead of the resolver copy reverting to the raw id.
#[test]
fn a_canonical_sender_hint_survives_window_release() {
    let mut state = state_with_dm_rooms(1);
    let mut projection = ActivityProjection::default();

    ingest_resolver_row(&mut projection, &state, 0);
    projection.reconcile_canonical_window(
        dm_room_id(0),
        vec![canonical_row(0, Some("Synthetic Peer"))],
        Vec::new(),
        Vec::new(),
    );
    assert!(apply_update(&mut projection, &mut state));
    assert_eq!(label_of(&state, EVENT).as_deref(), Some("Synthetic Peer"));

    projection.release_canonical_window(&dm_room_id(0));
    apply_update(&mut projection, &mut state);
    assert_eq!(
        label_of(&state, EVENT).as_deref(),
        Some("Synthetic Peer"),
        "the released window's SDK hint stays with the resolver copy"
    );
}

/// Test 3 — a latest-event-only row (no resolver or canonical copy). The
/// local latest-event producer puts the sender id in its name field; that
/// placeholder must not outrank the room member's real name.
#[test]
fn a_latest_event_only_row_publishes_the_resolved_sender_name() {
    let mut state = state_with_dm_rooms(2);
    set_room_member_name(&mut state, &dm_room_id(0), Some("Synthetic Peer"));
    let latest = |event_id: &str, sender_label: Option<&str>| RoomLatestEventSummary {
        preview_formulas: Vec::new(),
        event_id: event_id.to_owned(),
        relation_type: None,
        relation_event_id: None,
        thread_root_event_id: None,
        sender_id: Some(PEER.to_owned()),
        sender_label: sender_label.map(ToOwned::to_owned),
        sender_avatar: None,
        preview: Some("synthetic preview".to_owned()),
        message_text: None,
        timestamp_ms: 4_000,
        is_redacted: false,
    };
    // Local echo summary: the sender id stands in the label field.
    state.rooms[0].latest_event = Some(latest("$local-latest:example.invalid", Some(PEER)));
    // Remote summary: the SDK room member name is a genuine hint.
    state.rooms[1].latest_event = Some(latest(
        "$remote-latest:example.invalid",
        Some("Remote Member Name"),
    ));
    let mut projection = ActivityProjection::default();

    assert!(apply_update(&mut projection, &mut state));
    assert_eq!(
        label_of(&state, "$local-latest:example.invalid").as_deref(),
        Some("Synthetic Peer")
    );
    assert_eq!(
        label_of(&state, "$remote-latest:example.invalid").as_deref(),
        Some("Remote Member Name"),
        "a genuine SDK hint is preserved"
    );
}

/// Test 4 — while Activity stays open, a room member name arriving after the
/// row, then a local alias being set and cleared, relabel the published row
/// without touching its avatar.
#[test]
fn late_member_name_and_alias_round_trip_relabel_an_open_row() {
    let mut state = state_with_dm_rooms(1);
    set_room_member_name(&mut state, &dm_room_id(0), None);
    let mut projection = ActivityProjection::default();
    ingest_resolver_row(&mut projection, &state, 0);
    assert!(apply_update(&mut projection, &mut state));
    assert_eq!(label_of(&state, EVENT).as_deref(), Some("peer"));
    let avatar = row_for(&state, EVENT).sender_avatar;
    assert_eq!(avatar.as_ref(), Some(&peer_avatar()));

    set_room_member_name(&mut state, &dm_room_id(0), Some("Synthetic Peer"));
    assert!(
        apply_update(&mut projection, &mut state),
        "a room member name arriving after the row must reach it"
    );
    assert_eq!(label_of(&state, EVENT).as_deref(), Some("Synthetic Peer"));
    assert_eq!(row_for(&state, EVENT).sender_avatar, avatar);

    state
        .profile
        .local_aliases
        .insert(PEER.to_owned(), "Local Alias".to_owned());
    assert!(apply_update(&mut projection, &mut state), "alias set");
    assert_eq!(label_of(&state, EVENT).as_deref(), Some("Local Alias"));
    assert_eq!(row_for(&state, EVENT).sender_avatar, avatar);

    state.profile.local_aliases.remove(PEER);
    assert!(apply_update(&mut projection, &mut state), "alias cleared");
    assert_eq!(label_of(&state, EVENT).as_deref(), Some("Synthetic Peer"));
    assert_eq!(row_for(&state, EVENT).sender_avatar, avatar);
}

/// Test 5 — one sender with different room-scoped names in two rooms keeps
/// both names through an alias set/clear round trip.
#[test]
fn room_scoped_names_for_one_sender_survive_an_alias_round_trip() {
    let mut state = state_with_dm_rooms(2);
    set_room_member_name(&mut state, &dm_room_id(0), Some("Peer in Room A"));
    set_room_member_name(&mut state, &dm_room_id(1), Some("Peer in Room B"));
    let mut projection = ActivityProjection::default();
    projection.reconcile_canonical_window(
        dm_room_id(0),
        vec![canonical_row(0, Some("Peer in Room A"))],
        Vec::new(),
        Vec::new(),
    );
    ingest_resolver_row(&mut projection, &state, 1);
    assert!(apply_update(&mut projection, &mut state));
    let room_a = event_id_in(0);
    let room_b = event_id_in(1);
    assert_eq!(label_of(&state, &room_a).as_deref(), Some("Peer in Room A"));
    assert_eq!(label_of(&state, &room_b).as_deref(), Some("Peer in Room B"));

    state
        .profile
        .local_aliases
        .insert(PEER.to_owned(), "Local Alias".to_owned());
    assert!(apply_update(&mut projection, &mut state), "alias set");
    assert_eq!(label_of(&state, &room_a).as_deref(), Some("Local Alias"));
    assert_eq!(label_of(&state, &room_b).as_deref(), Some("Local Alias"));

    state.profile.local_aliases.remove(PEER);
    assert!(apply_update(&mut projection, &mut state), "alias cleared");
    assert_eq!(label_of(&state, &room_a).as_deref(), Some("Peer in Room A"));
    assert_eq!(label_of(&state, &room_b).as_deref(), Some("Peer in Room B"));
}

/// Test 6 — with no name known anywhere, the row uses the established
/// timeline fallback (the Matrix account name), never the raw id.
#[test]
fn an_unknown_sender_falls_back_to_the_matrix_account_name() {
    let mut state = state_with_dm_rooms(1);
    let mut projection = ActivityProjection::default();
    ingest_resolver_row(&mut projection, &state, 0);
    assert!(apply_update(&mut projection, &mut state));
    let row = row_for(&state, EVENT);
    assert_eq!(row.sender_id.as_deref(), Some(PEER));
    assert_eq!(row.sender_label.as_deref(), Some("peer"));
}

/// Test 7 — label currency joins the incremental gate without costing a
/// rebuild for unrelated actions: an unrelated action or an unrelated user's
/// profile change emits nothing and rebuilds nothing, while the sender's own
/// name change emits exactly once.
#[test]
fn sender_label_currency_emits_once_and_unrelated_actions_rebuild_nothing() {
    let mut state = state_with_dm_rooms(1);
    set_room_member_name(&mut state, &dm_room_id(0), Some("Synthetic Peer"));
    let mut projection = ActivityProjection::default();
    ingest_resolver_row(&mut projection, &state, 0);
    assert!(apply_update(&mut projection, &mut state));
    let rebuilds = projection.stream_rebuilds();

    koushi_state::reduce(
        &mut state,
        AppAction::ActivityTabSelected {
            tab: ActivityTab::Unread,
        },
    );
    state.profile.local_aliases.insert(
        "@unrelated:example.invalid".to_owned(),
        "Unrelated Alias".to_owned(),
    );
    for _ in 0..5 {
        assert!(
            projection.update_action_for_open_state(&state).is_none(),
            "an unrelated action must not emit Activity rows"
        );
    }
    assert_eq!(
        projection.stream_rebuilds(),
        rebuilds,
        "an unrelated action must not rebuild the streams"
    );

    set_room_member_name(&mut state, &dm_room_id(0), Some("Renamed Peer"));
    assert!(
        apply_update(&mut projection, &mut state),
        "the sender's own name change must emit"
    );
    assert_eq!(label_of(&state, EVENT).as_deref(), Some("Renamed Peer"));
    assert!(
        !apply_update(&mut projection, &mut state),
        "an unchanged snapshot after the rename must not emit again"
    );
}
