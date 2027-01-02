//! #2367: a profile/alias change relabels already-published timeline rows per
//! room, through the same Rust label policy as the initial projection, so a
//! genuine per-room SDK name is never replaced by one account-wide string.

use super::{derive_display_label_updates_for_user_ids, timeline_projection_own_user_id};
use koushi_protocol::event::{
    CoreEvent, ReactionGroup, ReactionSender, ThreadSummaryDto, TimelineEvent, TimelineItem,
};
use koushi_protocol::ids::{AccountKey, TimelineGeneration, TimelineKey};
use koushi_protocol::state_update::VersionedAppStateSnapshot;
use koushi_state::{AppState, ReplyQuote, ReplyQuoteState, SessionInfo, SessionState, UserProfile};
use std::collections::BTreeSet;

const PEER: &str = "@peer:example.invalid";
const ROOM_A: &str = "!room-a:example.invalid";
const ROOM_B: &str = "!room-b:example.invalid";
const OWN: &str = "@me:example.invalid";

/// Minimal visible row. Every other field has a serde default.
fn timeline_item_fixture(event_id: &str) -> TimelineItem {
    serde_json::from_value(serde_json::json!({
        "id": { "Event": { "event_id": event_id } },
        "sender": "@alice:example.invalid",
        "body": "visible body",
        "timestamp_ms": 1,
        "in_reply_to_event_id": null,
    }))
    .expect("timeline item fixture")
}

fn ready_state() -> AppState {
    AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: OWN.to_owned(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: Default::default(),
        }),
        ..AppState::default()
    }
}

/// A peer message whose SDK sender profile supplied `hint`, with the peer's
/// own reaction on it carrying the same hint.
fn peer_item(event_id: &str, hint: &str) -> TimelineItem {
    let mut item = timeline_item_fixture(event_id);
    item.sender = Some(PEER.to_owned());
    item.sender_label = Some(hint.to_owned());
    item.reactions.push(ReactionGroup {
        key: "👍".to_owned(),
        count: 1,
        reacted_by_me: false,
        my_reaction_event_id: None,
        sender_preview: vec![ReactionSender {
            user_id: PEER.to_owned(),
            display_label: Some(hint.to_owned()),
        }],
    });
    item
}

fn initial_items(room_id: &str, items: Vec<TimelineItem>) -> CoreEvent {
    CoreEvent::Timeline(TimelineEvent::InitialItems {
        request_id: None,
        cause_request_id: None,
        key: TimelineKey::room(AccountKey(OWN.to_owned()), room_id),
        actor_generation: 0,
        generation: TimelineGeneration(0),
        items,
    })
}

/// What the runtime emits for `ProfileChanged { user_ids: [PEER] }`.
fn profile_change(state: &AppState) -> CoreEvent {
    CoreEvent::Timeline(TimelineEvent::DisplayLabelsUpdated {
        labels: derive_display_label_updates_for_user_ids(
            &state.profile,
            timeline_projection_own_user_id(state),
            [PEER],
        ),
    })
}

async fn received_labels(
    connection: &mut crate::CoreConnection,
) -> BTreeSet<(Option<String>, String)> {
    let event = connection.recv_event().await.expect("projected event");
    let CoreEvent::Timeline(TimelineEvent::DisplayLabelsUpdated { labels }) = event else {
        panic!("expected DisplayLabelsUpdated");
    };
    labels
        .into_iter()
        .inspect(|label| assert_eq!(label.user_id, PEER))
        .map(|label| (label.room_id, label.display_label))
        .collect()
}

fn scoped(entries: &[(&str, &str)]) -> BTreeSet<(Option<String>, String)> {
    entries
        .iter()
        .map(|(room_id, label)| (Some((*room_id).to_owned()), (*label).to_owned()))
        .collect()
}

/// Test 5 (timeline path) — the owner's two-room alias set/clear regression:
/// the patch the consumer receives restores both genuine room names.
#[tokio::test]
async fn alias_round_trip_patch_restores_each_rooms_genuine_sender_name() {
    let (mut connection, control) = crate::CoreConnection::new_for_testing(16);
    let mut state = ready_state();
    let publish = |state: &AppState, generation: u64| {
        control.send_snapshot(VersionedAppStateSnapshot {
            generation,
            state: state.clone(),
        });
    };
    publish(&state, 1);

    control.send_event(initial_items(
        ROOM_A,
        vec![peer_item("$a", "Peer in Room A")],
    ));
    control.send_event(initial_items(
        ROOM_B,
        vec![peer_item("$b", "Peer in Room B")],
    ));
    for expected in ["Peer in Room A", "Peer in Room B"] {
        let CoreEvent::Timeline(TimelineEvent::InitialItems { items, .. }) =
            connection.recv_event().await.expect("initial items")
        else {
            panic!("expected InitialItems");
        };
        assert_eq!(items[0].sender_label.as_deref(), Some(expected));
        assert_eq!(
            items[0].reactions[0].sender_preview[0]
                .display_label
                .as_deref(),
            Some(expected)
        );
    }

    state
        .profile
        .local_aliases
        .insert(PEER.to_owned(), "Local Alias".to_owned());
    publish(&state, 2);
    control.send_event(profile_change(&state));
    assert_eq!(
        received_labels(&mut connection).await,
        scoped(&[(ROOM_A, "Local Alias"), (ROOM_B, "Local Alias")]),
        "alias set"
    );

    state.profile.local_aliases.remove(PEER);
    publish(&state, 3);
    control.send_event(profile_change(&state));
    assert_eq!(
        received_labels(&mut connection).await,
        scoped(&[(ROOM_A, "Peer in Room A"), (ROOM_B, "Peer in Room B")]),
        "alias cleared: each room gets its own genuine name back"
    );
}

/// A sender with no genuine hint but a room member name: the patch carries
/// the room member name, exactly as the initial projection resolves it, and a
/// sender never shown to this consumer still gets the account-wide entry.
#[tokio::test]
async fn profile_patch_uses_the_room_member_name_like_the_initial_projection() {
    let (mut connection, control) = crate::CoreConnection::new_for_testing(16);
    let mut state = ready_state();
    state.profile.room_users.insert(
        ROOM_A.to_owned(),
        [(
            PEER.to_owned(),
            UserProfile {
                user_id: PEER.to_owned(),
                display_name: Some("Room A Member".to_owned()),
                display_label: "Room A Member".to_owned(),
                original_display_label: "Room A Member".to_owned(),
                mention_search_terms: Vec::new(),
                avatar: None,
            },
        )]
        .into(),
    );
    control.send_snapshot(VersionedAppStateSnapshot {
        generation: 1,
        state: state.clone(),
    });

    // Message, reply quote and thread summary all name the peer without a
    // hint; the pending-send style id-as-hint is not a name either.
    let mut item = timeline_item_fixture("$a");
    item.sender = Some(PEER.to_owned());
    item.sender_label = Some(PEER.to_owned());
    item.reply_quote = Some(ReplyQuote {
        event_id: "$quoted:example.invalid".to_owned(),
        sender: Some(PEER.to_owned()),
        sender_label: None,
        body_preview: Some("quoted".to_owned()),
        formatted: None,
        mentioned_user_ids: Vec::new(),
        media: None,
        permalink: None,
        can_open: true,
        state: ReplyQuoteState::Ready,
    });
    item.thread_summary = Some(ThreadSummaryDto {
        latest_preview_formulas: Vec::new(),
        reply_count: 1,
        latest_event_id: Some("$reply:example.invalid".to_owned()),
        latest_sender: Some(PEER.to_owned()),
        latest_sender_label: None,
        latest_body_preview: Some("reply".to_owned()),
        latest_timestamp_ms: Some(2),
        unread_count: 0,
    });
    control.send_event(initial_items(ROOM_A, vec![item]));
    let CoreEvent::Timeline(TimelineEvent::InitialItems { items, .. }) =
        connection.recv_event().await.expect("initial items")
    else {
        panic!("expected InitialItems");
    };
    let item = &items[0];
    assert_eq!(item.sender_label.as_deref(), Some("Room A Member"));
    assert_eq!(
        item.reply_quote
            .as_ref()
            .and_then(|quote| quote.sender_label.as_deref()),
        Some("Room A Member")
    );
    assert_eq!(
        item.thread_summary
            .as_ref()
            .and_then(|summary| summary.latest_sender_label.as_deref()),
        Some("Room A Member")
    );

    state
        .profile
        .local_aliases
        .insert(PEER.to_owned(), "Local Alias".to_owned());
    state.profile.local_aliases.remove(PEER);
    control.send_snapshot(VersionedAppStateSnapshot {
        generation: 2,
        state: state.clone(),
    });
    control.send_event(profile_change(&state));
    assert_eq!(
        received_labels(&mut connection).await,
        scoped(&[(ROOM_A, "Room A Member")])
    );

    // A user this consumer has never been shown keeps the account-wide entry.
    control.send_event(CoreEvent::Timeline(TimelineEvent::DisplayLabelsUpdated {
        labels: derive_display_label_updates_for_user_ids(
            &state.profile,
            Some(OWN),
            ["@stranger:example.invalid"],
        ),
    }));
    let CoreEvent::Timeline(TimelineEvent::DisplayLabelsUpdated { labels }) =
        connection.recv_event().await.expect("patch")
    else {
        panic!("expected DisplayLabelsUpdated");
    };
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].room_id, None);
    assert_eq!(labels[0].display_label, "stranger");
}

fn room_member(
    room_id: &str,
    display_name: &str,
) -> (String, koushi_state::SharedMap<String, UserProfile>) {
    (
        room_id.to_owned(),
        [(
            PEER.to_owned(),
            UserProfile {
                user_id: PEER.to_owned(),
                display_name: Some(display_name.to_owned()),
                display_label: display_name.to_owned(),
                original_display_label: display_name.to_owned(),
                mention_search_terms: Vec::new(),
                avatar: None,
            },
        )]
        .into(),
    )
}

/// A row whose every sender position (message, reply quote, thread summary,
/// reaction) carries the sender's own id as its "hint" records the sender with
/// no hint. Across a published alias set and a separate clear, the patch for
/// that room still resolves through the room member name, never the account
/// name, and the initial projection of each position agrees with it.
#[tokio::test]
async fn id_equal_hints_in_every_position_keep_the_room_member_name_across_alias_round_trip() {
    let (mut connection, control) = crate::CoreConnection::new_for_testing(16);
    let mut state = ready_state();
    state
        .profile
        .room_users
        .extend([room_member(ROOM_A, "Room A Member")]);
    let publish = |state: &AppState, generation: u64| {
        control.send_snapshot(VersionedAppStateSnapshot {
            generation,
            state: state.clone(),
        });
    };
    publish(&state, 1);

    let mut item = peer_item("$a", PEER);
    item.reply_quote = Some(ReplyQuote {
        event_id: "$quoted:example.invalid".to_owned(),
        sender: Some(PEER.to_owned()),
        sender_label: Some(PEER.to_owned()),
        body_preview: Some("quoted".to_owned()),
        formatted: None,
        mentioned_user_ids: Vec::new(),
        media: None,
        permalink: None,
        can_open: true,
        state: ReplyQuoteState::Ready,
    });
    item.thread_summary = Some(ThreadSummaryDto {
        latest_preview_formulas: Vec::new(),
        reply_count: 1,
        latest_event_id: Some("$reply:example.invalid".to_owned()),
        latest_sender: Some(PEER.to_owned()),
        latest_sender_label: Some(PEER.to_owned()),
        latest_body_preview: Some("reply".to_owned()),
        latest_timestamp_ms: Some(2),
        unread_count: 0,
    });
    control.send_event(initial_items(ROOM_A, vec![item]));
    let CoreEvent::Timeline(TimelineEvent::InitialItems { items, .. }) =
        connection.recv_event().await.expect("initial items")
    else {
        panic!("expected InitialItems");
    };
    let item = &items[0];
    assert_eq!(item.sender_label.as_deref(), Some("Room A Member"));
    assert_eq!(
        item.reply_quote
            .as_ref()
            .and_then(|quote| quote.sender_label.as_deref()),
        Some("Room A Member"),
        "reply quote with an id-equal hint"
    );
    assert_eq!(
        item.thread_summary
            .as_ref()
            .and_then(|summary| summary.latest_sender_label.as_deref()),
        Some("Room A Member"),
        "thread summary with an id-equal hint"
    );
    assert_eq!(
        item.reactions[0].sender_preview[0].display_label.as_deref(),
        Some("Room A Member")
    );

    state
        .profile
        .local_aliases
        .insert(PEER.to_owned(), "Local Alias".to_owned());
    publish(&state, 2);
    control.send_event(profile_change(&state));
    assert_eq!(
        received_labels(&mut connection).await,
        scoped(&[(ROOM_A, "Local Alias")]),
        "alias set"
    );

    state.profile.local_aliases.remove(PEER);
    publish(&state, 3);
    control.send_event(profile_change(&state));
    assert_eq!(
        received_labels(&mut connection).await,
        scoped(&[(ROOM_A, "Room A Member")]),
        "alias cleared: the room member name comes back, not the account name"
    );
}
