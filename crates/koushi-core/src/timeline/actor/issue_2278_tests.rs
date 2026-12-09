//! #2278: the forward end of an anchored (`Focused`) key at the actor.
//!
//! The actor decides, per finished page, whether the end may be claimed. These
//! tests drive the real `PaginationFinished` path with a `Focused` key over a
//! live SDK timeline (whose forward page is always "end reached"), so the only
//! variable is whether the final tail is known and held by the projection.

use std::{sync::Arc, time::Duration};

use koushi_protocol::{
    event::{CoreEvent, PaginationDirection, PaginationState, TimelineEvent},
    failure::TimelineFailureKind,
    ids::{AccountKey, TimelineKey, TimelineKind},
};
use koushi_sdk::MatrixClientSession;
use koushi_state::SessionInfo;
use matrix_sdk::{
    event_cache::EventFocusThreadMode,
    ruma::{event_id, room_id, user_id},
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use matrix_sdk_ui::timeline::TimelineFocus;
use tokio::sync::{broadcast, mpsc};
use wiremock::{
    Mock, ResponseTemplate,
    matchers::{method, path_regex},
};

use super::super::{
    actor::{TimelineActor, TimelineActorHandle, TimelineActorMessage},
    navigation::ANCHORED_END_UNCONFIRMED_RETRY_CAP,
    relay::koushi_timeline_builder,
    test_support::{fake_rid, live_tail_test_manager},
};
use crate::{executor, link_preview::LinkPreviewContext};

struct Harness {
    actor: TimelineActorHandle,
    events: broadcast::Receiver<CoreEvent>,
    /// Keeps the mock server, client and focused-cache handles alive.
    _keep: Box<dyn std::any::Any>,
    next_request: u64,
}

impl Harness {
    /// Requests one forward page and returns every event up to and including
    /// that request's terminal pagination state.
    async fn forward_page(&mut self) -> (Vec<CoreEvent>, PaginationState) {
        self.next_request += 1;
        let request_id = fake_rid(self.next_request);
        self.actor
            .send(TimelineActorMessage::Paginate {
                request_id,
                direction: PaginationDirection::Forward,
                event_count: 20,
            })
            .await;
        let mut seen = Vec::new();
        let state = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let event = self.events.recv().await.expect("actor event stream");
                let terminal = match &event {
                    CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
                        request_id: Some(id),
                        state,
                        ..
                    }) if *id == request_id && *state != PaginationState::Paginating => {
                        Some(*state)
                    }
                    _ => None,
                };
                seen.push(event);
                if let Some(state) = terminal {
                    break state;
                }
            }
        })
        .await
        .expect("the forward page reports a terminal state");
        (seen, state)
    }
}

fn live_tail_events(events: &[CoreEvent]) -> usize {
    events
        .iter()
        .filter(|event| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::FocusedLiveTailReached { .. })
            )
        })
        .count()
}

/// An actor with a `Focused` key anchored at `$anchor` over a live timeline
/// whose synced history ends with `$anchor`, which the projection holds once
/// this returns. With `bind_cache` the actor also holds the focused cache whose
/// last event is `$anchor`: the final tail is then `$anchor` (confirmed).
/// Without it no tail is known (unconfirmed).
async fn harness(bind_cache: bool) -> Harness {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!issue-2278:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    let target = event_id!("$anchor:example.invalid");
    let factory = EventFactory::new().room(room_id).sender(alice);
    let anchor_builder = || factory.text_msg("anchor").event_id(target);
    let anchor = anchor_builder().into_event();
    Mock::given(method("GET"))
        .and(path_regex(r"/context/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "event": anchor.into_raw().json(),
            "events_before": [],
            "events_after": [],
            "state": [],
            "start": "before-anchor",
            "end": "after-anchor",
        })))
        .mount(server.server())
        .await;
    let room = server.sync_joined_room(&client, room_id).await;
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(anchor_builder().into_raw_sync()),
        )
        .await;
    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: false,
            },
        )
        .build()
        .await
        .expect("live timeline"),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: alice.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey {
        account_key: AccountKey(alice.to_string()),
        kind: TimelineKind::Focused {
            room_id: room_id.to_string(),
            event_id: target.to_string(),
        },
    };
    let mut manager = live_tail_test_manager(Default::default());
    let (action_tx, mut action_rx) = mpsc::channel(64);
    manager.action_tx = action_tx;
    let _action_drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
    manager.event_tx = broadcast::channel(1024).0;
    let mut events = manager.event_tx.subscribe();
    let actor_generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        key.clone(),
        timeline,
        session,
        fake_rid(1),
        true,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        None,
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        manager.thread_root_projection_service.clone(),
        koushi_state::TimelineThreadRootOrder::RootEvent,
        false,
        true,
        manager.timeline_actor_generations.clone(),
        actor_generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;

    // The projection holds `$anchor` once the actor published its rows.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = events.recv().await.expect("actor event stream");
            if let CoreEvent::Timeline(TimelineEvent::InitialItems { items, .. }) = &event
                && items.iter().any(|item| {
                    matches!(&item.id, koushi_protocol::event::TimelineItemId::Event { event_id }
                        if event_id == target.as_str())
                })
            {
                break;
            }
        }
    })
    .await
    .expect("the projection holds the anchor row");

    let mut keep: Vec<Box<dyn std::any::Any>> = vec![Box::new(server), Box::new(client)];
    if bind_cache {
        let (cache, handles) = keep_cache(&keep, room_id, target).await;
        actor
            .send(TimelineActorMessage::BindFocusedCache(cache))
            .await;
        keep.push(Box::new(handles));
    }
    Harness {
        actor,
        events,
        _keep: Box::new(keep),
        next_request: 10,
    }
}

async fn keep_cache(
    keep: &[Box<dyn std::any::Any>],
    room_id: &matrix_sdk::ruma::RoomId,
    target: &matrix_sdk::ruma::EventId,
) -> (
    matrix_sdk::event_cache::EventFocusedCache,
    impl std::any::Any,
) {
    let client = keep[1]
        .downcast_ref::<matrix_sdk::Client>()
        .expect("client kept");
    client
        .event_cache()
        .unwrap()
        .event_focused(
            room_id,
            target,
            EventFocusThreadMode::Automatic {
                hide_threaded_events: false,
            },
            20,
        )
        .await
        .expect("focused cache")
}

/// (a) With no confirmable final row the anchored view is not ended: each page
/// reports `Idle` for exactly `ANCHORED_END_UNCONFIRMED_RETRY_CAP` requests,
/// then the explicit terminal failure, and it stays failed. Reverting the cap
/// (the `unconfirmed_forward_ends` check in `settle_pagination_completion`)
/// makes the page after the cap `Idle` again, and the test fails.
#[tokio::test]
async fn an_unconfirmed_anchored_forward_end_is_retried_a_bounded_number_of_times_then_fails() {
    let mut harness = harness(false).await;
    for attempt in 0..ANCHORED_END_UNCONFIRMED_RETRY_CAP {
        let (events, state) = harness.forward_page().await;
        assert_eq!(
            state,
            PaginationState::Idle,
            "attempt {attempt} must stay retryable, not end the view"
        );
        assert_eq!(live_tail_events(&events), 0);
    }
    for extra in 0..2 {
        let (events, state) = harness.forward_page().await;
        assert_eq!(
            state,
            PaginationState::Failed {
                kind: TimelineFailureKind::Sdk
            },
            "past the cap (extra {extra}) the outcome is the explicit failure"
        );
        assert_eq!(live_tail_events(&events), 0);
    }
}

/// (b) + (c) A confirmed end ends the view at once (no retry, no failure) and
/// the tail is applied and reported BEFORE the completion: the live-tail event
/// precedes the `EndReached` state. Reordering `emit_focused_live_tail_if_committed`
/// after the completion, or passing `true` for the confirmation, fails here
/// (the latter fails (a)).
#[tokio::test]
async fn a_confirmed_anchored_forward_end_ends_the_view_once_with_the_tail_reported_first() {
    let mut harness = harness(true).await;
    let (events, state) = harness.forward_page().await;
    assert_eq!(state, PaginationState::EndReached);
    let tail = events
        .iter()
        .position(|event| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::FocusedLiveTailReached { tail_event_id, .. })
                    if tail_event_id == "$anchor:example.invalid"
            )
        })
        .expect("the live tail is reported before the completion");
    assert_eq!(tail + 1, events.len() - 1, "tail precedes the completion");
    assert_eq!(live_tail_events(&events), 1);

    // A repeated request after the end keeps ending, never fails, and does not
    // report the tail again.
    let (events, state) = harness.forward_page().await;
    assert_eq!(state, PaginationState::EndReached);
    assert_eq!(live_tail_events(&events), 0);
}
