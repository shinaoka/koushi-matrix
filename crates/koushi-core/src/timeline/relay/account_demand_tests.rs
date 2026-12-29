//! #2795: a Room actor of an account whose tab is hidden keeps following sync,
//! and fetches nothing for a reader who is not there. What it held back starts
//! when the tab returns.

use std::time::Duration;

use koushi_state::ReplyQuoteState;
use matrix_sdk::{
    ruma::{event_id, room_id, user_id},
    test_utils::mocks::{MatrixMockServer, RoomMessagesResponseTemplate},
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

use super::{
    super::{
        actor::{TimelineActorControl, TimelineActorMessage},
        gap_repair::TimelineGapRepairTrigger,
        test_support::load_gap_without_network,
    },
    reply_quote_actor_tests::{RoomActor, spawn_account_room_actor},
};
use crate::account_work::AccountWorkScheduler;

const GAP_TOKEN: &str = "older-gap";
/// How long an unwanted request gets to show up. The requests this file guards
/// against leave within a few milliseconds of their trigger.
const SETTLE: Duration = Duration::from_millis(400);

/// Requests for an event, a thread or a page of history, as `path?query`.
async fn fetches(server: &MatrixMockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .expect("request recording")
        .iter()
        .map(|request| {
            format!(
                "{}?{}",
                request.url.path(),
                request.url.query().unwrap_or_default()
            )
        })
        .filter(|url| {
            ["/event/", "/relations/", "/messages", "/context/"]
                .iter()
                .any(|part| url.contains(part))
        })
        .collect()
}

fn quote_state(fixture: &RoomActor, body: &str) -> Option<ReplyQuoteState> {
    fixture
        .items
        .iter()
        .find(|item| item.body.as_deref() == Some(body))
        .and_then(|item| item.reply_quote.as_ref())
        .map(|quote| quote.state)
}

async fn send(fixture: &RoomActor, message: TimelineActorMessage) {
    assert!(fixture.actor.send(message).await, "actor mailbox");
}

/// The manager orders the refresh and its cancellation on the control lane.
async fn start_live_tail_refresh(fixture: &RoomActor) {
    fixture
        .actor
        .send_control(TimelineActorControl::StartLiveTailRefresh {
            epoch: 1,
            operation_generation: 1,
            limit: 128,
        })
        .await;
}

/// Without a room-list service a live-edge inspection waits for a checkpoint
/// that never comes. Ending demand clears it, as a room switch does.
async fn restart_gap_demand(fixture: &RoomActor) {
    send(fixture, TimelineActorMessage::EndGapRepairDemand).await;
    send(fixture, TimelineActorMessage::BeginGapRepairDemand).await;
}

#[tokio::test]
async fn a_hidden_accounts_room_fetches_nothing_until_its_tab_returns() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!hidden-account:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    let f = EventFactory::new().room(room_id).sender(alice);
    let original = event_id!("$original:example.invalid");
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .set_timeline_limited()
                .set_timeline_prev_batch(GAP_TOKEN)
                .add_timeline_event(
                    f.text_msg("before")
                        .event_id(event_id!("$before:example.invalid")),
                ),
        )
        .await;
    let room = client.get_room(room_id).expect("joined room");
    load_gap_without_network(&client, room_id).await;
    server
        .mock_room_event()
        .match_event_id()
        .ok(f.text_msg("original").event_id(original).into())
        .mount()
        .await;
    server
        .mock_room_messages()
        .ok(RoomMessagesResponseTemplate::default())
        .mount()
        .await;

    let accounts = AccountWorkScheduler::default();
    accounts.set_selected_account(Some("a"));
    let mut fixture =
        spawn_account_room_actor(&room, &client, room_id, alice, accounts.for_account("a")).await;
    restart_gap_demand(&fixture).await;

    // A→B: the tab is hidden, and the room goes on receiving events.
    accounts.set_selected_account(Some("b"));
    let before = fetches(&server).await.len();
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(
                f.text_msg("reply")
                    .event_id(event_id!("$reply:example.invalid"))
                    .reply_to(original),
            ),
        )
        .await;
    fixture
        .wait_for(|_, items| {
            items
                .iter()
                .any(|item| item.body.as_deref() == Some("reply"))
        })
        .await
        .expect("a hidden room still shows what sync brings");
    start_live_tail_refresh(&fixture).await;
    // The new live edge asked for an inspection that needs the checkpoint too.
    restart_gap_demand(&fixture).await;
    send(
        &fixture,
        TimelineActorMessage::InspectTimelineGaps {
            trigger: TimelineGapRepairTrigger::Automatic,
        },
    )
    .await;
    tokio::time::sleep(SETTLE).await;
    assert_eq!(
        quote_state(&fixture, "reply"),
        Some(ReplyQuoteState::Loading)
    );
    assert_eq!(
        fetches(&server).await[before..],
        [] as [String; 0],
        "a hidden account asks for nothing"
    );

    // B→C: another account's tab is not this one's.
    accounts.set_selected_account(Some("c"));
    tokio::time::sleep(SETTLE).await;
    assert_eq!(fetches(&server).await.len(), before);

    // →A: everything held starts, once.
    accounts.set_selected_account(Some("a"));
    fixture
        .wait_for(|_, items| {
            items.iter().any(|item| {
                item.body.as_deref() == Some("reply")
                    && item
                        .reply_quote
                        .as_ref()
                        .is_some_and(|quote| quote.state == ReplyQuoteState::Ready)
            })
        })
        .await
        .expect("the held quote lookup runs when the tab returns");
    let held = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let held = fetches(&server).await.split_off(before);
            let live_tail = held
                .iter()
                .any(|url| url.contains("/messages") && !url.contains(GAP_TOKEN));
            if live_tail && held.iter().any(|url| url.contains(GAP_TOKEN)) {
                break held;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    let held = match held {
        Ok(held) => held,
        Err(_) => panic!(
            "the held live-tail refresh and gap repair start: {:?}",
            fetches(&server).await.split_off(before)
        ),
    };
    assert_eq!(
        held.iter().filter(|url| url.contains("/event/")).count(),
        1,
        "one lookup for one quote: {held:?}"
    );
}

/// The manager cancels a refresh it no longer wants. A held one must not start
/// when the tab returns.
#[tokio::test]
async fn a_live_tail_refresh_cancelled_while_hidden_never_starts() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!hidden-live-tail:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    let room = server.sync_joined_room(&client, room_id).await;
    server
        .mock_room_messages()
        .ok(RoomMessagesResponseTemplate::default())
        .mount()
        .await;
    let accounts = AccountWorkScheduler::default();
    accounts.set_selected_account(Some("b"));
    let fixture =
        spawn_account_room_actor(&room, &client, room_id, alice, accounts.for_account("a")).await;
    let before = fetches(&server).await.len();
    start_live_tail_refresh(&fixture).await;
    // A cancellation overtakes control messages, so let the actor hold it first.
    tokio::time::sleep(SETTLE).await;
    assert!(fixture.actor.cancel_live_tail_network(1));
    accounts.set_selected_account(Some("a"));
    tokio::time::sleep(SETTLE).await;
    assert_eq!(
        fetches(&server).await[before..],
        [] as [String; 0],
        "a cancelled refresh stays cancelled"
    );
}
