//! #2701 item 1: automatic gap repair must not walk stored history that no
//! one asked for.
//!
//! These tests drive the real room actor over a persisted linked chunk and an
//! in-process mock homeserver. The history an automatic pass brings in is
//! measured where it is retained: the SDK room event cache.

use std::{sync::Arc, time::Duration};

use koushi_protocol::{
    command::InitialBackfillPolicy,
    event::{CoreEvent, PaginationDirection, TimelineEvent, TimelineViewportObservation},
    ids::{AccountKey, TimelineKey},
};
use koushi_sdk::{MatrixClientSession, MatrixCommittedRoomTimelineCheckpoint};
use koushi_state::{AppAction, SessionInfo};
use matrix_sdk::{
    Client, Room,
    linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update},
    ruma::{OwnedEventId, RoomId, UserId, event_id, room_id, user_id},
    test_utils::mocks::{MatrixMockServer, RoomMessagesResponseTemplate},
};
use matrix_sdk_base::event_cache::Gap;
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use tokio::sync::{broadcast, mpsc};

use super::super::{
    actor::TimelineActorMessage,
    gap_repair::TimelineGapRepairTrigger,
    manager::TimelineManagerActor,
    test_support::{fake_rid, live_tail_test_manager},
};

const GAP_TOKEN: &str = "stored-gap-token";
const EVENTS_PER_CHUNK: usize = 25;
const OBSERVATION_ROUNDS: usize = 8;

struct Fixture {
    server: MatrixMockServer,
    client: Client,
    room: Room,
    manager: TimelineManagerActor,
    key: TimelineKey,
    actions: mpsc::Receiver<Vec<AppAction>>,
    events: broadcast::Receiver<CoreEvent>,
    _manager_rx: mpsc::Receiver<super::super::manager::TimelineMessage>,
    repairs_started: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Residency {
    events: usize,
    history_requests: usize,
}

fn stored_event_id(chunk: usize, index: usize) -> OwnedEventId {
    OwnedEventId::try_from(format!("$stored-{chunk}-{index}:example.invalid"))
        .expect("synthetic event id")
}

/// Persist `[older] [gap] [item chunk] * chunks`, oldest first.
async fn seed_gap_behind_chunks(client: &Client, room_id: &RoomId, sender: &UserId, chunks: usize) {
    let factory = EventFactory::new().room(room_id).sender(sender);
    let mut updates = vec![
        Update::NewItemsChunk {
            previous: None,
            new: ChunkIdentifier::new(0),
            next: None,
        },
        Update::PushItems {
            at: Position::new(ChunkIdentifier::new(0), 0),
            items: vec![
                factory
                    .text_msg("older")
                    .event_id(event_id!("$older:example.invalid"))
                    .into_event(),
            ],
        },
        Update::NewGapChunk {
            previous: Some(ChunkIdentifier::new(0)),
            new: ChunkIdentifier::new(1),
            next: None,
            gap: Gap {
                token: GAP_TOKEN.to_owned(),
            },
        },
    ];
    for chunk in 0..chunks {
        let identifier = ChunkIdentifier::new(chunk as u64 + 2);
        updates.push(Update::NewItemsChunk {
            previous: Some(ChunkIdentifier::new(chunk as u64 + 1)),
            new: identifier,
            next: None,
        });
        updates.push(Update::PushItems {
            at: Position::new(identifier, 0),
            items: (0..EVENTS_PER_CHUNK)
                .map(|index| {
                    factory
                        .text_msg(format!("stored {chunk}/{index} {}", "x".repeat(200)))
                        .event_id(stored_event_id(chunk, index))
                        .into_event()
                })
                .collect(),
        });
    }
    client
        .event_cache_store()
        .lock()
        .await
        .expect("cache store")
        .as_clean()
        .expect("clean cache store")
        .handle_linked_chunk_updates(LinkedChunkId::Room(room_id), updates)
        .await
        .expect("seed stored history");
}

async fn mock_gap_page(server: &MatrixMockServer, room_id: &RoomId, sender: &UserId) {
    let factory = EventFactory::new().room(room_id).sender(sender);
    server
        .mock_room_messages()
        .match_from(GAP_TOKEN)
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            factory
                .text_msg("missing")
                .event_id(event_id!("$missing:example.invalid")),
            factory
                .text_msg("older")
                .event_id(event_id!("$older:example.invalid")),
        ]))
        .mount()
        .await;
}

impl Fixture {
    async fn new(room_id: &RoomId, stored_chunks: Option<usize>) -> Self {
        let server = MatrixMockServer::new().await;
        let client = server.client_builder().build().await;
        let alice = user_id!("@alice:example.invalid");
        if let Some(chunks) = stored_chunks {
            seed_gap_behind_chunks(&client, room_id, alice, chunks).await;
            mock_gap_page(&server, room_id, alice).await;
        }
        let room = server.sync_joined_room(&client, room_id).await;
        let session = Arc::new(MatrixClientSession::from_client_for_testing(
            client.clone(),
            SessionInfo {
                homeserver: "https://example.invalid".into(),
                user_id: alice.to_string(),
                device_id: "SYNTHETIC".into(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            },
        ));
        let (action_tx, actions) = mpsc::channel(4096);
        let (event_tx, events) = broadcast::channel(4096);
        let (manager_tx, manager_rx) = mpsc::channel(256);
        let mut manager = live_tail_test_manager(Default::default());
        manager.session = Some(session);
        manager.action_tx = action_tx;
        manager.event_tx = event_tx;
        manager.msg_tx = manager_tx;
        manager.test_session_available = false;
        Self {
            server,
            client,
            room,
            manager,
            key: TimelineKey::room(AccountKey(alice.to_string()), room_id.to_string()),
            actions,
            events,
            _manager_rx: manager_rx,
            repairs_started: 0,
        }
    }

    /// Open the room and give it the reader's foreground demand.
    async fn select(&mut self) {
        self.manager
            .handle_subscribe(
                fake_rid(27_010),
                self.key.clone(),
                false,
                true,
                InitialBackfillPolicy::Disabled,
            )
            .await;
        self.send(TimelineActorMessage::BeginGapRepairDemand).await;
        // The startup live-edge inspection stays queued until the room
        // subscription checkpoint arrives. The harness has no room-list
        // service, so deliver the one an unchanged room produces and let the
        // queued selection run.
        self.send(TimelineActorMessage::UpdateSubscriptionGeneration(1))
            .await;
        self.send(TimelineActorMessage::RoomSubscriptionCheckpoint(
            MatrixCommittedRoomTimelineCheckpoint::for_testing(
                self.room.room_id().to_owned(),
                1,
                1,
                None,
            ),
        ))
        .await;
        self.wait_for_release().await;
    }

    async fn send(&self, message: TimelineActorMessage) {
        assert!(
            self.manager
                .timelines
                .get(&self.key)
                .expect("room actor")
                .send(message)
                .await
        );
    }

    /// Queue one inspection and wait until the repair scheduler is idle again.
    async fn inspect_until_released(&mut self, trigger: TimelineGapRepairTrigger) {
        while self.events.try_recv().is_ok() {}
        self.send(TimelineActorMessage::InspectTimelineGaps { trigger })
            .await;
        self.wait_for_release().await;
    }

    async fn wait_for_release(&mut self) {
        tokio::time::timeout(Duration::from_secs(60), async {
            while !matches!(
                self.events.recv().await.expect("actor event stream"),
                CoreEvent::Timeline(TimelineEvent::GapRepairReleased { .. })
            ) {}
        })
        .await
        .expect("the gap repair scheduler must become idle");
    }

    async fn residency(&mut self) -> Residency {
        while let Ok(actions) = self.actions.try_recv() {
            self.repairs_started += actions
                .iter()
                .filter(|action| matches!(action, AppAction::TimelineGapRepairStarted { .. }))
                .count();
        }
        let events = self.resident_events().await;
        let history_requests = self
            .server
            .received_requests()
            .await
            .expect("recorded requests")
            .iter()
            .filter(|request| request.url.path().ends_with("/messages"))
            .count();
        Residency {
            events: events.len(),
            history_requests,
        }
    }

    async fn resident_events(&self) -> Vec<matrix_sdk_base::event_cache::Event> {
        let (cache, _drop_handles) = self
            .client
            .event_cache()
            .expect("event cache")
            .room(self.room.room_id())
            .await
            .expect("room event cache");
        cache.events().await.expect("resident events")
    }

    async fn is_resident(&self, event_id: &str) -> bool {
        self.resident_events()
            .await
            .iter()
            .any(|event| event.event_id().is_some_and(|id| id.as_str() == event_id))
    }

    async fn is_known(&self, event_id: &str) -> bool {
        let (cache, _drop_handles) = self
            .client
            .event_cache()
            .expect("event cache")
            .room(self.room.room_id())
            .await
            .expect("room event cache");
        let event_id = OwnedEventId::try_from(event_id).expect("synthetic event id");
        let event = cache.find_event(&event_id).await.expect("readable store");
        event.is_some()
    }

    async fn stored_events(&self) -> usize {
        self.client
            .event_cache_store()
            .lock()
            .await
            .expect("cache store")
            .as_clean()
            .expect("clean cache store")
            .load_all_chunks(LinkedChunkId::Room(self.room.room_id()))
            .await
            .expect("stored chunks")
            .iter()
            .map(|chunk| match &chunk.content {
                matrix_sdk::linked_chunk::ChunkContent::Items(items) => items.len(),
                matrix_sdk::linked_chunk::ChunkContent::Gap(_) => 0,
            })
            .sum()
    }

    /// The reader does nothing: sync relays, live-tail snapshots, automatic
    /// inspections and an unchanged viewport keep arriving.
    async fn observe_without_user_demand(&mut self, newest: &OwnedEventId) -> Residency {
        self.inspect_until_released(TimelineGapRepairTrigger::LiveTailSnapshot)
            .await;
        let factory = EventFactory::new()
            .room(self.room.room_id())
            .sender(user_id!("@bob:example.invalid"));
        for round in 0..OBSERVATION_ROUNDS {
            self.send(TimelineActorMessage::ObserveViewport {
                observation: TimelineViewportObservation {
                    first_visible_event_id: Some(newest.to_string()),
                    last_visible_event_id: Some(newest.to_string()),
                    at_bottom: true,
                    ..Default::default()
                },
            })
            .await;
            while self.events.try_recv().is_ok() {}
            // A reaction relays a diff without moving the live edge.
            self.server
                .sync_room(
                    &self.client,
                    JoinedRoomBuilder::new(self.room.room_id()).add_timeline_event(
                        factory
                            .reaction(newest, format!("r{round}"))
                            .into_raw_sync(),
                    ),
                )
                .await;
            self.wait_for_release().await;
            self.inspect_until_released(TimelineGapRepairTrigger::LiveTailSnapshot)
                .await;
            self.inspect_until_released(TimelineGapRepairTrigger::Automatic)
                .await;
        }
        self.residency().await
    }
}

/// More stored chunks above the gap than the 32-batch no-progress ceiling.
#[tokio::test]
async fn selecting_a_room_does_not_walk_40_stored_chunks_to_an_offscreen_gap() {
    assert_offscreen_gap_is_not_walked(40).await;
}

/// Four times the depth leaves the same resident history.
#[tokio::test]
async fn selecting_a_room_does_not_walk_160_stored_chunks_to_an_offscreen_gap() {
    assert_offscreen_gap_is_not_walked(160).await;
}

async fn assert_offscreen_gap_is_not_walked(chunks: usize) {
    let mut fixture = Fixture::new(room_id!("!deep-gap:example.invalid"), Some(chunks)).await;
    fixture.select().await;
    let opened = fixture.residency().await;
    let stored = fixture.stored_events().await;
    let newest = stored_event_id(chunks - 1, EVENTS_PER_CHUNK - 1);

    let settled = fixture.observe_without_user_demand(&newest).await;

    assert_eq!(opened.events, EVENTS_PER_CHUNK, "one chunk at open");
    assert_eq!(
        settled.events,
        EVENTS_PER_CHUNK + OBSERVATION_ROUNDS,
        "only the synced reactions may join the resident history"
    );
    assert_eq!(settled.history_requests, 0);
    assert_eq!(fixture.repairs_started, 0);
    assert_eq!(fixture.stored_events().await, stored + OBSERVATION_ROUNDS);

    // An explicit retry still reaches the gap, one stored chunk per batch.
    fixture
        .inspect_until_released(TimelineGapRepairTrigger::Manual)
        .await;
    assert!(fixture.is_known("$missing:example.invalid").await);
    let loaded = opened.events + OBSERVATION_ROUNDS + (chunks - 1) * EVENTS_PER_CHUNK;
    if loaded <= 1_536 {
        assert!(fixture.is_resident("$missing:example.invalid").await);
    } else {
        // The way there is above the limit of #2713, and is unloaded again.
        tokio::time::timeout(Duration::from_secs(10), async {
            while fixture.resident_events().await.len() > 1_536 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the history is trimmed");
        let resident = fixture.resident_events().await.len();
        assert!(
            (1_024..1_024 + EVENTS_PER_CHUNK).contains(&resident),
            "{resident} events are resident"
        );
        assert!(!fixture.is_resident("$missing:example.invalid").await);
    }
    assert_eq!(
        fixture.stored_events().await,
        stored + OBSERVATION_ROUNDS + 1
    );
}

#[tokio::test]
async fn a_deferred_automatic_repair_is_not_restarted_by_repeated_observations() {
    let mut fixture = Fixture::new(room_id!("!edge-gap:example.invalid"), Some(1)).await;
    fixture.select().await;
    let opened = fixture.residency().await;
    let newest = stored_event_id(0, EVENTS_PER_CHUNK - 1);

    // The gap touches the oldest loaded row, but its own chunk is not loaded.
    let settled = fixture.observe_without_user_demand(&newest).await;

    assert_eq!(settled.history_requests, 0);
    assert_eq!(settled.events, opened.events + OBSERVATION_ROUNDS);
    assert_eq!(
        fixture.repairs_started, 1,
        "one Deferred(0) answer stands until the topology or the demand changes"
    );

    // Scrolling back is user demand and still fills the gap.
    fixture
        .send(TimelineActorMessage::Paginate {
            request_id: fake_rid(27_011),
            direction: PaginationDirection::Backward,
            event_count: 100,
        })
        .await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !fixture.is_resident("$missing:example.invalid").await {
            fixture.events.recv().await.expect("actor event stream");
        }
    })
    .await
    .expect("scroll-back must fill the gap");
}

#[tokio::test]
async fn automatic_progress_is_bounded_for_one_offscreen_demand() {
    const PAGES: usize = 12;
    let room_id = room_id!("!endless-gap:example.invalid");
    let mut fixture = Fixture::new(room_id, None).await;
    let alice = user_id!("@alice:example.invalid");
    let factory = EventFactory::new().room(room_id).sender(alice);
    for page in 0..PAGES {
        fixture
            .server
            .mock_room_messages()
            .match_from(&format!("page-{page}"))
            .ok(RoomMessagesResponseTemplate::default()
                .events(
                    (0..3)
                        .map(|index| {
                            factory
                                .text_msg("page")
                                .event_id(stored_event_id(page, index))
                        })
                        .collect::<Vec<_>>(),
                )
                .end_token(format!("page-{}", page + 1)))
            .mount()
            .await;
    }
    // A limited sync leaves a gap above twenty rows, and one earlier
    // scroll-back page leaves the next gap loaded. The reader sits on the
    // newest row.
    let newest = OwnedEventId::try_from("$live-19:example.invalid").expect("event id");
    let mut sync = JoinedRoomBuilder::new(room_id)
        .set_timeline_limited()
        .set_timeline_prev_batch("page-0");
    for index in 0..20 {
        let id = OwnedEventId::try_from(format!("$live-{index}:example.invalid"))
            .expect("synthetic event id");
        sync = sync.add_timeline_event(factory.text_msg("live").event_id(&id).into_raw_sync());
    }
    fixture.server.sync_room(&fixture.client, sync).await;
    let (cache, _drop_handles) = fixture
        .client
        .event_cache()
        .expect("event cache")
        .room(room_id)
        .await
        .expect("room event cache");
    cache
        .pagination()
        .run_backwards_once(3)
        .await
        .expect("one scroll-back page");
    let unselected = fixture.residency().await;
    fixture.select().await;

    let settled = fixture.observe_without_user_demand(&newest).await;

    assert_eq!(
        settled.history_requests - unselected.history_requests,
        4,
        "progress must not renew the automatic allowance"
    );
    assert_eq!(fixture.repairs_started, 4);
}
