//! When a summary may read the history, how much, and that it asks only once.
//!
//! Room 0 is encrypted, so its summary cannot rely on the SDK's latest event.

use super::*;
use futures_util::StreamExt;
use matrix_sdk::{
    event_cache::RedecryptorReport,
    latest_events::LatestEventValue,
    ruma::{
        device_id,
        events::{AnySyncTimelineEvent, room::message::RoomMessageEventContent},
        serde::Raw,
    },
};
use matrix_sdk_base::{
    crypto::types::events::room::encrypted::EncryptedToDeviceEvent,
    event_cache::store::read_attribution::PersistedReadOperation,
};
use matrix_sdk_test::SyncResponseBuilder;
use std::sync::Arc;
use tokio::sync::Barrier;

/// The stored chunks that one question about the newest event may read.
const WALK: u64 = 2;

fn newest_seeded() -> u64 {
    CHUNKS * EVENTS_PER_CHUNK - 1
}

impl Fixture {
    async fn project_everything(&mut self) -> MatrixRoomListSnapshot {
        self.project(&RoomListProjectionInvalidation::full_rebuild())
            .await
    }

    /// Repeating requests must not ask the history again.
    async fn assert_settled(&mut self) {
        let before = self.projection_reads();
        for _ in 0..3 {
            self.project_everything().await;
            self.project_observed().await;
        }
        assert_eq!(self.projection_reads(), before, "asked again");
    }

    async fn activity(&mut self, index: usize) -> Option<u64> {
        let snapshot = self
            .project(&RoomListProjectionInvalidation::default())
            .await;
        let id = room_id(index);
        snapshot
            .rooms
            .iter()
            .find(|room| room.room_id == id.as_str())?
            .conversation_activity
            .map(|activity| activity.timestamp_ms)
    }

    async fn preview(&mut self, index: usize) -> Option<String> {
        let snapshot = self
            .project(&RoomListProjectionInvalidation::default())
            .await;
        let id = room_id(index);
        let room = snapshot
            .rooms
            .into_iter()
            .find(|room| room.room_id == id.as_str())?;
        room.latest_event?.preview
    }

    async fn wait_for_stored(&self, index: usize, activity: Option<u64>) {
        let id = room_id(index);
        eventually("the event cache stores the sync", || async {
            self.stored_activity(&id).await == activity
        })
        .await;
    }
}

impl Fixture {
    fn latest(&self, index: usize) -> LatestEventValue {
        self.client
            .get_room(&room_id(index))
            .unwrap()
            .latest_event()
    }

    /// Put the SDK's latest event in a state that its own task reaches only
    /// for a moment, or by another way than a sync.
    async fn set_latest(&self, index: usize, value: LatestEventValue) {
        let room = self.client.get_room(&room_id(index)).unwrap();
        room.update_room_info(|mut info| {
            info.set_latest_event(value);
            (info, Default::default())
        })
        .await;
    }

    /// The newest seeded message leaves the history, and no sync tells.
    async fn withdraw_newest_seeded(&self, index: usize) {
        let at = Position::new(
            ChunkIdentifier::new(CHUNKS - 1),
            EVENTS_PER_CHUNK as usize - 1,
        );
        update_history(
            &self.client,
            &room_id(index),
            vec![Update::RemoveItem { at }],
        )
        .await;
    }
}

fn seeded_ms(index: usize, event: u64) -> Option<u64> {
    Some(1_000 * index as u64 + event + 1)
}

/// An encrypted room asks its history within one walk, an unencrypted one
/// has the answer in the SDK's latest event.
fn walk_of(index: usize) -> u64 {
    if is_encrypted(index) { WALK } else { 0 }
}

#[test]
fn a_redaction_in_missed_syncs_is_followed() {
    run(async {
        let mut fixture = Fixture::new(2).await;
        for index in 0..2 {
            let id = room_id(index);
            let stale = fixture.latest(index);
            fixture
                .sync([JoinedRoomBuilder::new(&id).add_timeline_event(
                    factory(&id)
                        .redaction(&*seeded_event_id(index, newest_seeded()))
                        .event_id(
                            OwnedEventId::try_from(format!("$lost{index}:example.invalid"))
                                .unwrap(),
                        ),
                )])
                .await;
            let remaining = seeded_event_id(index, newest_seeded() - 1);
            fixture.wait_for_latest(index, &remaining).await;
            fixture
                .wait_for_stored(index, seeded_ms(index, newest_seeded() - 1))
                .await;
            let moved = fixture.latest(index);

            // The observer missed the sync, and the SDK's task is late.
            fixture.set_latest(index, stale).await;
            fixture.updates = fixture.client.subscribe_to_all_room_updates();
            let mut batch = PendingRoomUpdates::new();
            batch.mark_lagged();
            fixture.project(&batch.invalidation).await;

            let before = fixture.projection_reads();
            fixture.set_latest(index, moved).await;
            fixture.project_observed().await;
            assert!(fixture.projection_reads() - before <= walk_of(index));
            assert_eq!(
                fixture.activity(index).await,
                seeded_ms(index, newest_seeded() - 1)
            );
            fixture.assert_settled().await;
        }
        fixture.assert_matches_reference().await;
    });
}

/// A refresh of the live tail and a back-pagination change the history, and
/// the observer hears of it only through the SDK's latest event.
#[test]
fn a_change_of_the_history_without_a_sync_is_followed() {
    run(async {
        let mut fixture = Fixture::new(2).await;
        for index in 0..2 {
            let before = fixture.projection_reads();
            fixture.withdraw_newest_seeded(index).await;
            let remaining = seeded_event(index, newest_seeded() - 1);
            fixture
                .set_latest(index, LatestEventValue::Remote(remaining))
                .await;
            fixture.project_observed().await;
            assert!(fixture.projection_reads() - before <= walk_of(index));
            assert_eq!(
                fixture.activity(index).await,
                seeded_ms(index, newest_seeded() - 1)
            );

            // The timeline decides, not the timestamp.
            let before = fixture.projection_reads();
            let added = factory(&room_id(index))
                .text_msg("added")
                .event_id(OwnedEventId::try_from(format!("$added{index}:example.invalid")).unwrap())
                .server_ts(timestamp(1))
                .into_event();
            let at = Position::new(
                ChunkIdentifier::new(CHUNKS - 1),
                EVENTS_PER_CHUNK as usize - 1,
            );
            let push = Update::PushItems {
                at,
                items: vec![added.clone()],
            };
            update_history(&fixture.client, &room_id(index), vec![push]).await;
            fixture
                .set_latest(index, LatestEventValue::Remote(added))
                .await;
            fixture.project_observed().await;
            assert!(fixture.projection_reads() - before <= walk_of(index));
            assert_eq!(fixture.activity(index).await, Some(1));
            fixture.assert_settled().await;
        }
        fixture.assert_matches_reference().await;
    });
}

/// Several messages leave the history at once, and no sync tells.
#[test]
fn a_latest_event_that_passes_several_messages_forgets_them_all() {
    run(async {
        let mut fixture = Fixture::new(4).await;
        for index in 0..4 {
            let id = room_id(index);
            let message = |name: &str, time: u64| {
                let event_id = format!("${name}{index}:example.invalid");
                factory(&id)
                    .text_msg(name)
                    .event_id(OwnedEventId::try_from(event_id).unwrap())
                    .server_ts(timestamp(time))
            };
            fixture
                .sync([JoinedRoomBuilder::new(&id)
                    .add_timeline_event(message("one", LATER_MS))
                    .add_timeline_event(message("two", LATER_MS + 1))])
                .await;
            fixture.project_updates().await;
            let two = OwnedEventId::try_from(format!("$two{index}:example.invalid")).unwrap();
            fixture.wait_for_latest(index, &two).await;
            fixture.wait_for_stored(index, Some(LATER_MS + 1)).await;
            fixture.project_observed().await;
            assert_eq!(fixture.activity(index).await, Some(LATER_MS + 1));
            fixture.evict().await;

            update_history(&fixture.client, &id, vec![Update::Clear]).await;
            let before = fixture.projection_reads();
            let (latest, expected) = if index < 2 {
                seed_history(&fixture.client, index).await;
                let remaining = seeded_event(index, newest_seeded());
                (
                    LatestEventValue::Remote(remaining),
                    seeded_ms(index, newest_seeded()),
                )
            } else {
                update_history(&fixture.client, &id, history_behind_a_gap()).await;
                (LatestEventValue::None, None)
            };
            fixture.set_latest(index, latest).await;
            fixture.project_observed().await;
            assert!(fixture.projection_reads() - before <= WALK);
            assert_eq!(fixture.activity(index).await, expected);
            fixture.assert_settled().await;
        }
        fixture.assert_matches_reference().await;
    });
}

/// Nothing is stored after this gap.
fn history_behind_a_gap() -> Vec<Update<Event, Gap>> {
    let gap = Update::NewGapChunk {
        previous: None,
        new: ChunkIdentifier::new(0),
        next: None,
        gap: Gap {
            token: "before".to_owned(),
        },
    };
    vec![Update::Clear, gap]
}

/// More chunks without a conversation event than one walk reads.
fn history_beyond_a_walk(index: usize, newest: Option<Event>) -> Vec<Update<Event, Gap>> {
    let mut updates = vec![Update::Clear];
    for chunk in 0..=WALK {
        let new = ChunkIdentifier::new(chunk);
        let event_id = format!("$reaction{index}-{chunk}:example.invalid");
        let reaction = factory(&room_id(index))
            .reaction(event_id!("$target:example.invalid"), "+1")
            .event_id(OwnedEventId::try_from(event_id).unwrap())
            .server_ts(timestamp(1))
            .into_event();
        let newest = newest.clone().filter(|_| chunk == WALK);
        updates.push(Update::NewItemsChunk {
            previous: chunk.checked_sub(1).map(ChunkIdentifier::new),
            new,
            next: None,
        });
        updates.push(Update::PushItems {
            at: Position::new(new, 0),
            items: std::iter::once(reaction).chain(newest).collect(),
        });
    }
    updates
}

/// The SDK says nothing about an event that it cannot read. When the history
/// goes away with the message after it, a walk that finds no event is enough to
/// forget it.
#[test]
fn an_unreadable_event_leaves_with_the_history_that_held_it() {
    run(async {
        let mut fixture = Fixture::new(4).await;
        for (index, behind_gap) in [(0, true), (2, false)] {
            let id = room_id(index);
            let unreadable: Raw<AnySyncTimelineEvent> = Raw::from_json_string(
                serde_json::json!({
                    "type": "m.room.encrypted",
                    "event_id": format!("$unreadable{index}:example.invalid"),
                    "sender": "@writer:example.invalid",
                    "origin_server_ts": LATER_MS,
                    "content": {
                        "algorithm": "m.megolm.v1.aes-sha2",
                        "ciphertext": "synthetic",
                        "session_id": "synthetic",
                    },
                })
                .to_string(),
            )
            .unwrap();
            let message =
                OwnedEventId::try_from(format!("$message{index}:example.invalid")).unwrap();
            fixture
                .sync([JoinedRoomBuilder::new(&id)
                    .add_timeline_event(unreadable)
                    .add_timeline_event(
                        factory(&id)
                            .text_msg("message")
                            .event_id(&message)
                            .server_ts(timestamp(LATER_MS + 1)),
                    )])
                .await;
            fixture.project_updates().await;
            fixture.wait_for_latest(index, &message).await;
            fixture.wait_for_stored(index, Some(LATER_MS + 1)).await;
            fixture.project_observed().await;
            assert_eq!(fixture.activity(index).await, Some(LATER_MS + 1));
            fixture.evict().await;

            let history = if behind_gap {
                history_behind_a_gap()
            } else {
                history_beyond_a_walk(index, None)
            };
            update_history(&fixture.client, &id, history).await;
            let before = fixture.projection_reads();
            fixture.set_latest(index, LatestEventValue::None).await;
            fixture.project_observed().await;
            assert!(fixture.projection_reads() - before <= WALK);
            assert_eq!(fixture.activity(index).await, None, "gap: {behind_gap}");
            fixture.assert_settled().await;
        }
        let memory = fixture.state.memory();
        assert_eq!(memory.activity_behind_gap, 1, "{memory:?}");
        assert_eq!(memory.activity_beyond_limit, 1, "{memory:?}");
        fixture.assert_matches_reference().await;
    });
}

#[test]
fn a_latest_event_that_was_redacted_in_place_is_no_activity() {
    use matrix_sdk::ruma::events::room::message::RedactedRoomMessageEventContent;
    run(async {
        let mut fixture = Fixture::new(2).await;
        for index in 0..2 {
            let id = room_id(index);
            let redacted = factory(&id)
                .redacted(
                    user_id!("@writer:example.invalid"),
                    RedactedRoomMessageEventContent::new(),
                )
                .event_id(seeded_event_id(index, newest_seeded()))
                .server_ts(timestamp(seeded_ms(index, newest_seeded()).unwrap()))
                .into_event();
            let at = Position::new(
                ChunkIdentifier::new(CHUNKS - 1),
                EVENTS_PER_CHUNK as usize - 1,
            );
            let replace = Update::ReplaceItem {
                at,
                item: redacted.clone(),
            };
            update_history(&fixture.client, &id, vec![replace]).await;
            let before = fixture.projection_reads();
            fixture
                .set_latest(index, LatestEventValue::Remote(redacted))
                .await;
            fixture.project_observed().await;
            assert!(fixture.projection_reads() - before <= WALK);
            let remaining = seeded_ms(index, newest_seeded() - 1);
            assert_eq!(fixture.activity(index).await, remaining);
            fixture.assert_settled().await;

            let latest = seeded_event(index, newest_seeded() - 1);
            fixture
                .set_latest(index, LatestEventValue::Remote(latest))
                .await;
            fixture.project_observed().await;
            assert_eq!(fixture.activity(index).await, remaining);
        }
        fixture.assert_matches_reference().await;
    });
}

/// The SDK goes back to a sticker, from the message after it or from another
/// sticker after that message.
#[test]
fn a_message_withdrawn_after_an_older_sticker_is_forgotten() {
    run(async {
        let mut fixture = Fixture::new(4).await;
        for index in 0..4 {
            let id = room_id(index);
            let sticker = |name: &str, time: u64| {
                let event_id = format!("${name}{index}:example.invalid");
                factory(&id)
                    .sticker(
                        "synthetic",
                        Default::default(),
                        mxc_uri!("mxc://example.invalid/sticker").to_owned(),
                    )
                    .event_id(OwnedEventId::try_from(event_id).unwrap())
                    .server_ts(timestamp(time))
                    .into_event()
            };
            let older = sticker("older", LATER_MS);
            let message = factory(&id)
                .text_msg("withdrawn")
                .event_id(OwnedEventId::try_from(format!("$gone{index}:example.invalid")).unwrap())
                .server_ts(timestamp(LATER_MS + 1))
                .into_event();
            let mut events = vec![older.clone(), message];
            if index >= 2 {
                events.push(sticker("newer", LATER_MS + 2));
            }
            let history = |events: Vec<Event>| {
                let new = ChunkIdentifier::new(0);
                vec![
                    Update::Clear,
                    Update::NewItemsChunk {
                        previous: None,
                        new,
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(new, 0),
                        items: events,
                    },
                ]
            };
            let newest = events.last().unwrap().clone();
            update_history(&fixture.client, &id, history(events)).await;
            fixture
                .set_latest(index, LatestEventValue::Remote(newest))
                .await;
            fixture.state = RoomListProjectionState::new(present_latest_event_text);
            fixture.project_everything().await;
            assert_eq!(fixture.activity(index).await, Some(LATER_MS + 1));

            update_history(&fixture.client, &id, history(vec![older.clone()])).await;
            let before = fixture.projection_reads();
            fixture
                .set_latest(index, LatestEventValue::Remote(older))
                .await;
            fixture.project_observed().await;
            assert!(fixture.projection_reads() - before <= WALK);
            assert_eq!(fixture.activity(index).await, None);
            fixture.assert_settled().await;
        }
        fixture.assert_matches_reference().await;
    });
}

#[test]
fn a_stale_latest_event_at_startup_is_replaced() {
    run(async {
        let mut fixture = Fixture::new(2).await;
        for index in 0..2 {
            fixture.withdraw_newest_seeded(index).await;
        }
        // The stored room infos still have the withdrawn messages.
        fixture.state = RoomListProjectionState::new(present_latest_event_text);
        fixture.project_everything().await;
        let before = fixture.projection_reads();
        for index in 0..2 {
            let remaining = seeded_event(index, newest_seeded() - 1);
            fixture
                .set_latest(index, LatestEventValue::Remote(remaining))
                .await;
        }
        fixture.project_observed().await;
        for index in 0..2 {
            assert_eq!(
                fixture.activity(index).await,
                seeded_ms(index, newest_seeded() - 1)
            );
        }
        assert_eq!(fixture.projection_reads(), before);
        fixture.assert_settled().await;
        fixture.assert_matches_reference().await;
    });
}

/// A sticker is a latest event and no conversation, so the summary never
/// remembers it. A new one still says nothing about the message before it.
#[test]
fn a_new_latest_event_that_is_no_conversation_needs_no_history() {
    run(async {
        let mut fixture = Fixture::new(2).await;
        let before = fixture.projection_reads();
        for index in 0..2 {
            let id = room_id(index);
            let known = fixture.activity(index).await;
            let sticker =
                OwnedEventId::try_from(format!("$sticker{index}:example.invalid")).unwrap();
            let event = factory(&id)
                .sticker(
                    "synthetic",
                    Default::default(),
                    mxc_uri!("mxc://example.invalid/sticker").to_owned(),
                )
                .event_id(&sticker)
                .server_ts(timestamp(LATER_MS));
            fixture
                .sync([JoinedRoomBuilder::new(&id).add_timeline_event(event)])
                .await;
            fixture.project_updates().await;
            fixture.wait_for_latest(index, &sticker).await;
            fixture.project_observed().await;
            assert_eq!(fixture.activity(index).await, known);
        }
        assert_eq!(fixture.projection_reads(), before);
    });
}

/// An edit whose message is not stored shows nothing. The message can come
/// without a change of the SDK's latest event.
#[test]
fn an_edit_finds_its_message_when_it_comes_later() {
    run(async {
        let mut fixture = Fixture::new(2).await;
        let index = 1;
        let id = room_id(index);
        let original = event_id!("$original:example.invalid");
        let edit = factory(&id)
            .text_msg("* edited")
            .edit(
                original,
                RoomMessageEventContent::text_plain("edited").into(),
            )
            .event_id(event_id!("$edit:example.invalid"))
            .server_ts(timestamp(LATER_MS + 1))
            .into_event();
        fixture
            .set_latest(index, LatestEventValue::Remote(edit))
            .await;
        fixture.project_observed().await;
        assert_eq!(fixture.preview(index).await, None);

        let items = vec![
            factory(&id)
                .text_msg("first text")
                .event_id(original)
                .server_ts(timestamp(LATER_MS))
                .into_event(),
        ];
        let at = Position::new(ChunkIdentifier::new(CHUNKS - 1), EVENTS_PER_CHUNK as usize);
        update_history(&fixture.client, &id, vec![Update::PushItems { at, items }]).await;
        let mut invalidation = RoomListProjectionInvalidation::default();
        invalidation.invalidate_room(id.as_str(), koushi_sdk::RoomListFact::LatestEvents);
        fixture.project(&invalidation).await;
        assert_eq!(fixture.preview(index).await.as_deref(), Some("edited"));
        fixture.assert_settled().await;
    });
}

/// The store counts the events that an inspection of the gaps decodes, and
/// nothing counts them again.
#[test]
fn an_inspection_of_gaps_counts_each_decoded_event_once() {
    run(async {
        use koushi_diagnostics::{HistoryMetric, HistoryOrigin, history_metric_value};
        let fixture = Fixture::new(1).await;
        let id = room_id(0);
        fixture
            .sync([JoinedRoomBuilder::new(&id)
                .set_timeline_limited()
                .set_timeline_prev_batch("before")
                .add_timeline_event(
                    factory(&id)
                        .text_msg("after the gap")
                        .event_id(event_id!("$behind:example.invalid"))
                        .server_ts(timestamp(LATER_MS)),
                )])
            .await;
        fixture.wait_for_stored(0, Some(LATER_MS)).await;
        let inspection = fixture
            .session
            .inspect_room_timeline_gaps(id.as_str())
            .await
            .unwrap();
        assert!(inspection.diagnostics.event_bodies_decoded > 0);

        // Other tests may add to the ledger of the process between two reads.
        let value = |metric| history_metric_value(HistoryOrigin::GapRepair, metric);
        let rows_before = value(HistoryMetric::SqliteRows);
        let bodies = value(HistoryMetric::DecodedBodies);
        let rows_after = value(HistoryMetric::SqliteRows);
        assert!(rows_before > 0);
        assert!(
            (rows_before..=rows_after).contains(&bodies),
            "{bodies} bodies in {rows_before} to {rows_after} rows"
        );
    });
}

#[test]
fn a_redacted_newest_message_is_looked_up_within_the_walk() {
    run(async {
        let mut fixture = Fixture::new(1).await;
        let id = room_id(0);
        // The third redaction crosses a chunk, the last one leaves the walk.
        for redacted in (1..=newest_seeded()).rev() {
            let before = fixture.projection_reads();
            let redaction = factory(&id)
                .redaction(&*seeded_event_id(0, redacted))
                .event_id(
                    OwnedEventId::try_from(format!("$redacts{redacted}:example.invalid")).unwrap(),
                );
            fixture
                .sync([JoinedRoomBuilder::new(&id).add_timeline_event(redaction)])
                .await;
            fixture.project_updates().await;
            fixture.wait_for_stored(0, Some(redacted)).await;
            fixture
                .wait_for_latest(0, &seeded_event_id(0, redacted - 1))
                .await;
            fixture.project_observed().await;
            let reads = fixture.projection_reads() - before;
            println!("RECOVERY2918 redaction reads={reads}");
            // One walk for the sync. If it ends without an answer, the SDK's new
            // latest event, which comes later, allows one more. Nothing after
            // that asks again.
            assert!((1..=2 * WALK).contains(&reads), "{reads} reads");
            fixture.assert_settled().await;
            assert_eq!(fixture.activity(0).await, Some(redacted));
        }
    });
}

#[test]
fn redacting_a_message_that_syncs_brought_needs_no_history() {
    run(async {
        let mut fixture = Fixture::new(1).await;
        let id = room_id(0);
        let message = |name: &str, time: u64| {
            factory(&id)
                .text_msg(name)
                .event_id(OwnedEventId::try_from(format!("${name}:example.invalid")).unwrap())
                .server_ts(timestamp(time))
        };
        fixture
            .sync([JoinedRoomBuilder::new(&id)
                .add_timeline_event(message("one", LATER_MS))
                .add_timeline_event(message("two", LATER_MS + 1))])
            .await;
        let before = fixture.projection_reads();
        fixture.project_updates().await;
        fixture
            .wait_for_latest(0, event_id!("$two:example.invalid"))
            .await;
        fixture.project_observed().await;
        assert_eq!(fixture.activity(0).await, Some(LATER_MS + 1));

        fixture
            .sync([JoinedRoomBuilder::new(&id).add_timeline_event(
                factory(&id)
                    .redaction(event_id!("$two:example.invalid"))
                    .event_id(event_id!("$redaction:example.invalid")),
            )])
            .await;
        fixture.project_updates().await;
        fixture
            .wait_for_latest(0, event_id!("$one:example.invalid"))
            .await;
        fixture.project_observed().await;
        assert_eq!(fixture.activity(0).await, Some(LATER_MS));
        assert_eq!(fixture.preview(0).await.as_deref(), Some("one"));
        assert_eq!(fixture.projection_reads(), before);
        fixture.assert_matches_reference().await;
    });
}

#[test]
fn an_edit_changes_the_preview_and_nothing_else() {
    run(async {
        let mut fixture = Fixture::new(2).await;
        for index in 0..2 {
            let id = room_id(index);
            let before = fixture.projection_reads();
            let activity = fixture.activity(index).await;
            for edit in ["first edit", "second edit"] {
                let edit_id =
                    OwnedEventId::try_from(format!("${}{index}:example.invalid", &edit[..5]))
                        .unwrap();
                let event = factory(&id)
                    .text_msg(format!("* {edit}"))
                    .edit(
                        seeded_event_id(index, newest_seeded()),
                        RoomMessageEventContent::text_plain(edit).into(),
                    )
                    .event_id(&edit_id)
                    .server_ts(timestamp(LATER_MS));
                fixture
                    .sync([JoinedRoomBuilder::new(&id).add_timeline_event(event)])
                    .await;
                fixture.project_updates().await;
                fixture.wait_for_latest(index, &edit_id).await;
                fixture.project_observed().await;
                assert_eq!(fixture.preview(index).await.as_deref(), Some(edit));
            }
            assert_eq!(
                fixture.activity(index).await,
                activity,
                "an edit is no new conversation"
            );
            assert_eq!(fixture.projection_reads(), before);
        }
        fixture.assert_matches_reference().await;
    });
}

#[test]
fn a_message_with_an_older_timestamp_and_a_thread_reply_follow_the_timeline() {
    run(async {
        let mut fixture = Fixture::new(4).await;
        let before = fixture.projection_reads();
        let (late, threaded) = (room_id(2), room_id(3));
        let root = seeded_event_id(3, 0);
        fixture
            .sync([
                JoinedRoomBuilder::new(&late).add_timeline_event(
                    factory(&late)
                        .text_msg("late")
                        .event_id(event_id!("$late:example.invalid"))
                        .server_ts(timestamp(1)),
                ),
                JoinedRoomBuilder::new(&threaded).add_timeline_event(
                    factory(&threaded)
                        .text_msg("reply")
                        .in_thread(&root, &root)
                        .event_id(event_id!("$reply:example.invalid"))
                        .server_ts(timestamp(LATER_MS)),
                ),
            ])
            .await;
        fixture.project_updates().await;
        fixture
            .wait_for_latest(2, event_id!("$late:example.invalid"))
            .await;
        fixture
            .wait_for_latest(3, event_id!("$reply:example.invalid"))
            .await;
        fixture.project_observed().await;
        assert_eq!(fixture.projection_reads(), before);
        assert_eq!(fixture.activity(2).await, Some(1));
        assert_eq!(fixture.activity(3).await, Some(LATER_MS));
        fixture.assert_matches_reference().await;
    });
}

/// The states of a message of our own, in the order the send queue gives them.
/// They are set here, because the SDK does not always reach the last one
/// (the ordering fix of #2903 that the pin lacks).
#[test]
fn a_local_echo_and_its_remote_echo_need_no_history() {
    use matrix_sdk::{latest_events::LocalLatestEventValue, store::SerializableEventContent};
    run(async {
        let mut fixture = Fixture::new(1).await;
        let id = room_id(0);
        let sent = event_id!("$sent:example.invalid");
        let room = fixture.client.get_room(&id).unwrap();
        let known = fixture.activity(0).await;
        let before = fixture.projection_reads();

        let value = LocalLatestEventValue {
            timestamp: timestamp(LATER_MS),
            content: SerializableEventContent::new(
                &RoomMessageEventContent::text_plain("mine").into(),
            )
            .unwrap(),
        };
        let is_sending = LatestEventValue::LocalIsSending(value.clone());
        let has_been_sent = LatestEventValue::LocalHasBeenSent {
            event_id: sent.to_owned(),
            value: value.clone(),
        };
        for (echo, activity, preview) in [
            (is_sending.clone(), Some(LATER_MS), None),
            (LatestEventValue::LocalCannotBeSent(value), known, None),
            (is_sending, Some(LATER_MS), None),
            (has_been_sent, Some(LATER_MS), Some("mine")),
        ] {
            room.update_room_info(|mut info| {
                info.set_latest_event(echo);
                (info, Default::default())
            })
            .await;
            fixture.project_observed().await;
            assert_eq!(fixture.activity(0).await, activity);
            assert_eq!(fixture.preview(0).await.as_deref(), preview);
        }

        let own = fixture.client.user_id().unwrap().to_owned();
        fixture
            .sync([JoinedRoomBuilder::new(&id).add_timeline_event(
                EventFactory::new()
                    .room(&id)
                    .sender(&own)
                    .text_msg("mine")
                    .event_id(sent)
                    .server_ts(timestamp(LATER_MS + 1)),
            )])
            .await;
        fixture.project_updates().await;
        eventually("the remote echo replaces the local one", || async {
            room.latest_event().timestamp() == Some(timestamp(LATER_MS + 1))
        })
        .await;
        fixture.project_observed().await;
        assert_eq!(fixture.activity(0).await, Some(LATER_MS + 1));
        assert_eq!(fixture.projection_reads(), before);
        fixture.assert_matches_reference().await;
    });
}

#[test]
fn a_gap_is_met_once_and_keeps_what_was_known() {
    run(async {
        let mut fixture = Fixture::new(1).await;
        let id = room_id(0);
        let known = fixture.activity(0).await;
        let before = fixture.projection_reads();
        fixture
            .sync([JoinedRoomBuilder::new(&id)
                .set_timeline_limited()
                .set_timeline_prev_batch("before")
                .add_timeline_event(
                    factory(&id)
                        .reaction(seeded_event_id(0, 0), "+1")
                        .event_id(event_id!("$reaction:example.invalid")),
                )])
            .await;
        fixture.project_updates().await;
        fixture.wait_for_stored(0, None).await;
        fixture.project_observed().await;
        assert_eq!(fixture.activity(0).await, known);
        assert_eq!(fixture.projection_reads(), before, "syncs told of the gap");

        // A new session meets the gap in the store, once.
        fixture.state = RoomListProjectionState::new(present_latest_event_text);
        fixture.project_everything().await;
        let reads = fixture.projection_reads() - before;
        assert!((1..=WALK).contains(&reads), "{reads} reads");
        assert_eq!(fixture.state.memory().activity_behind_gap, 1);
        fixture.assert_settled().await;
        assert_eq!(
            fixture.activity(0).await,
            known,
            "the SDK's latest event is still a bound"
        );
    });
}

#[test]
fn an_empty_room_is_proven_empty_once_and_follows_its_first_message() {
    run(async {
        let mut fixture = Fixture::new(1).await;
        // Not seeded.
        let id = room_id(8);
        let own = fixture.client.user_id().unwrap().to_owned();
        let f = EventFactory::new().room(&id).sender(&own);
        fixture
            .sync([JoinedRoomBuilder::new(&id)
                .add_state_event(f.member(&own))
                .add_state_event(f.room_encryption())])
            .await;
        fixture.project_updates().await;
        fixture.project_observed().await;
        assert_eq!(fixture.state.memory().activity_proven_empty, 1);
        fixture.assert_settled().await;

        let before = fixture.projection_reads();
        fixture
            .sync([JoinedRoomBuilder::new(&id).add_timeline_event(
                factory(&id)
                    .text_msg("first")
                    .event_id(event_id!("$first:example.invalid"))
                    .server_ts(timestamp(LATER_MS)),
            )])
            .await;
        fixture.project_updates().await;
        fixture
            .wait_for_latest(8, event_id!("$first:example.invalid"))
            .await;
        fixture.project_observed().await;
        assert_eq!(fixture.projection_reads(), before);
        assert_eq!(fixture.activity(8).await, Some(LATER_MS));
        assert_eq!(fixture.state.memory().activity_proven_empty, 0);
        fixture.assert_matches_reference().await;
    });
}

#[test]
fn a_store_error_is_no_answer_and_is_asked_again() {
    run(async {
        let mut fixture = Fixture::new(1).await;
        let id = room_id(0);
        let known = fixture.activity(0).await;
        // A chunk list without an end is an error of the store.
        update_history(
            &fixture.client,
            &id,
            vec![Update::NewItemsChunk {
                previous: Some(ChunkIdentifier::new(CHUNKS - 1)),
                new: ChunkIdentifier::new(CHUNKS),
                next: Some(ChunkIdentifier::new(0)),
            }],
        )
        .await;
        fixture.state = RoomListProjectionState::new(present_latest_event_text);
        fixture.project_everything().await;
        let memory = fixture.state.memory();
        assert_eq!(memory.activity_unknown, 1, "{memory:?}");
        assert_eq!(
            fixture.activity(0).await,
            known,
            "the latest event still orders the room"
        );
        let before = fixture.projection_reads();
        fixture
            .project(&RoomListProjectionInvalidation::default())
            .await;
        assert_eq!(fixture.projection_reads(), before, "nothing changed yet");

        update_history(&fixture.client, &id, vec![Update::Clear]).await;
        seed_history(&fixture.client, 0).await;
        fixture.sync([own_receipt(&fixture.client, 0)]).await;
        fixture.project_updates().await;
        assert_eq!(fixture.state.memory().activity_known, 1);
        fixture.assert_settled().await;
    });
}

/// The SDK's latest event is already up to date here. See
/// [`a_redaction_in_missed_syncs_is_followed`] for one that is not.
#[test]
fn missed_syncs_cost_one_bounded_question_per_room() {
    run(async {
        const ROOMS: usize = 6;
        let mut fixture = Fixture::new(ROOMS).await;
        let id = room_id(4);
        fixture
            .sync([JoinedRoomBuilder::new(&id).add_timeline_event(
                factory(&id)
                    .text_msg("missed")
                    .event_id(event_id!("$missed:example.invalid"))
                    .server_ts(timestamp(LATER_MS)),
            )])
            .await;
        fixture
            .wait_for_latest(4, event_id!("$missed:example.invalid"))
            .await;
        // The observer never sees this sync, only that it missed some.
        fixture.updates = fixture.client.subscribe_to_all_room_updates();
        let mut batch = PendingRoomUpdates::new();
        batch.mark_lagged();

        let before = fixture.projection_reads();
        fixture.project(&batch.invalidation).await;
        let reads = fixture.projection_reads() - before;
        println!("RECOVERY2918 lag rooms={ROOMS} reads={reads}");
        assert!(reads <= WALK * ROOMS as u64, "{reads} reads");
        assert_eq!(fixture.activity(4).await, Some(LATER_MS));
        fixture.assert_settled().await;
        fixture.assert_matches_reference().await;
    });
}

#[test]
fn a_reset_of_the_history_during_a_projection_recovers() {
    run(async {
        let mut fixture = Fixture::new(4).await;
        let client = fixture.client.clone();
        let (cleared, _) = tokio::join!(
            async { client.event_cache().unwrap().clear_all_rooms().await },
            fixture.project_everything(),
        );
        cleared.unwrap();
        fixture.project_observed().await;

        for index in 0..4 {
            let id = room_id(index);
            let after = OwnedEventId::try_from(format!("$after{index}:example.invalid")).unwrap();
            fixture
                .sync([JoinedRoomBuilder::new(&id).add_timeline_event(
                    factory(&id)
                        .text_msg("after")
                        .event_id(&after)
                        .server_ts(timestamp(LATER_MS + index as u64)),
                )])
                .await;
            fixture.project_updates().await;
            fixture.wait_for_latest(index, &after).await;
            fixture
                .wait_for_stored(index, Some(LATER_MS + index as u64))
                .await;
        }
        fixture.project_observed().await;
        fixture.assert_settled().await;
        fixture.assert_matches_reference().await;
    });
}

/// A room list of Bob, whose room 0 has one readable message, and an event of
/// Alice that Bob can read only with the room key beside it.
async fn with_an_event_before_its_key(
    event_type: &str,
    content: serde_json::Value,
) -> (
    Fixture,
    Raw<AnySyncTimelineEvent>,
    Raw<EncryptedToDeviceEvent>,
) {
    let id = room_id(0);
    let server = MatrixMockServer::new().await;
    server.mock_crypto_endpoints_preset().await;
    let alice_id = user_id!("@alice:example.invalid");
    let bob_id = user_id!("@bob:example.invalid");
    let alice = server
        .client_builder_for_crypto_end_to_end(alice_id, device_id!("ALICE"))
        .build()
        .await;
    let stores = [store_directory(), store_directory()];
    let bob = server
        .client_builder_for_crypto_end_to_end(bob_id, device_id!("BOB"))
        .on_builder(|builder| {
            builder.sqlite_store_with_cache_path(stores[0].path(), stores[1].path(), None)
        })
        .build()
        .await;
    bob.event_cache()
        .unwrap()
        .set_unload_unretained_room_history(true)
        .await
        .unwrap();
    server.exchange_e2ee_identities(&alice, &bob).await;
    let f = EventFactory::new().room(&id).sender(alice_id);
    let room = JoinedRoomBuilder::new(&id)
        .add_state_event(f.create(alice_id, matrix_sdk::ruma::RoomVersionId::V10))
        .add_state_event(f.room_encryption())
        .add_state_event(f.member(alice_id))
        .add_state_event(f.member(bob_id))
        .add_timeline_event(
            f.text_msg("readable")
                .event_id(event_id!("$readable:example.invalid"))
                .server_ts(timestamp(1)),
        );
    for client in [&alice, &bob] {
        server
            .mock_sync()
            .ok_and_run(client, |builder: &mut SyncResponseBuilder| {
                builder.add_joined_room(room.clone());
            })
            .await;
    }
    server
        .mock_get_members()
        .ok(vec![
            f.member(alice_id).into_raw(),
            f.member(bob_id).into_raw(),
        ])
        .mount()
        .await;
    // A first message, which Bob does not get, shares the room key.
    let room_key = {
        let (_event, mock) = server
            .mock_room_send()
            .ok_with_capture(event_id!("$first:example.invalid"), alice_id);
        let (_guard, room_key) = server.mock_capture_put_to_device(alice_id).await;
        let _mock = mock.mock_once().mount_as_scoped().await;
        let room = alice.get_room(&id).unwrap();
        room.send(RoomMessageEventContent::text_plain("first"))
            .await
            .unwrap();
        room_key.await
    };
    // The SDK sends reactions in clear, unlike other clients.
    let encrypted = alice
        .olm_machine_for_testing()
        .await
        .as_ref()
        .unwrap()
        .encrypt_room_event_raw(
            &id,
            event_type,
            &Raw::from_json_string(content.to_string()).unwrap(),
        )
        .await
        .unwrap();
    let mut content: serde_json::Value = encrypted.content.deserialize_as_unchecked().unwrap();
    // Some clients leave the relation in the ciphertext only.
    content.as_object_mut().unwrap().remove("m.relates_to");
    let event = Raw::from_json_string(
        serde_json::json!({
            "type": "m.room.encrypted",
            "event_id": "$late:example.invalid",
            "sender": alice_id,
            "origin_server_ts": LATER_MS,
            "content": content,
        })
        .to_string(),
    )
    .unwrap();

    let mut fixture = Fixture::around(server, bob, stores);
    fixture.project_everything().await;
    fixture
        .wait_for_latest(0, event_id!("$readable:example.invalid"))
        .await;
    fixture.project_observed().await;
    assert_eq!(fixture.activity(0).await, Some(1));
    (fixture, event, room_key)
}

impl Fixture {
    /// The room key comes, and the SDK decrypts the event with it.
    async fn receive_key(&self, room_key: Raw<EncryptedToDeviceEvent>) {
        let mut reports = Box::pin(
            self.client
                .event_cache()
                .unwrap()
                .subscribe_to_decryption_reports(),
        );
        self.server
            .mock_sync()
            .ok_and_run(&self.client, |builder: &mut SyncResponseBuilder| {
                builder.add_to_device_event(room_key.deserialize_as().unwrap());
            })
            .await;
        tokio::time::timeout(Duration::from_secs(20), async {
            while !matches!(
                reports.next().await,
                Some(Ok(RedecryptorReport::ResolvedUtds { .. }))
            ) {}
        })
        .await
        .expect("the SDK decrypts the event late");
    }
}

/// An encrypted sticker looks like a message until it can be read, and it is
/// no conversation activity afterwards.
#[test]
fn a_late_decryption_of_the_newest_event_is_looked_up_once() {
    run(async {
        let content = serde_json::json!({
            "body": "sticker",
            "info": {},
            "url": "mxc://example.invalid/sticker",
        });
        let (mut fixture, event, room_key) =
            with_an_event_before_its_key("m.sticker", content).await;
        let before = fixture.projection_reads();
        fixture
            .sync([JoinedRoomBuilder::new(&room_id(0)).add_timeline_event(event)])
            .await;
        fixture.project_updates().await;
        assert_eq!(
            fixture.activity(0).await,
            Some(LATER_MS),
            "counts as a message"
        );
        assert_eq!(fixture.projection_reads(), before);

        fixture.receive_key(room_key).await;
        assert_eq!(fixture.activity(0).await, Some(1));
        let reads = fixture.projection_reads() - before;
        println!("RECOVERY2918 late decryption reads={reads}");
        // None when the SDK still holds what it loaded to decrypt the event.
        assert!(reads <= WALK, "{reads} reads");
        fixture.assert_settled().await;
    });
}

/// The history says that a late event is no conversation also where it ends
/// without naming another one.
#[test]
fn a_late_reaction_is_forgotten_where_the_history_ends() {
    run(async {
        for behind_gap in [true, false] {
            let content = serde_json::json!({
                "m.relates_to": {
                    "rel_type": "m.annotation",
                    "event_id": "$readable:example.invalid",
                    "key": "+1",
                },
            });
            let (mut fixture, event, room_key) =
                with_an_event_before_its_key("m.reaction", content).await;
            let id = room_id(0);
            let mut room = JoinedRoomBuilder::new(&id).add_timeline_event(event);
            if behind_gap {
                room = room
                    .set_timeline_limited()
                    .set_timeline_prev_batch("before");
            }
            fixture.sync([room]).await;
            fixture.project_updates().await;
            assert_eq!(
                fixture.activity(0).await,
                Some(LATER_MS),
                "counts as a message"
            );
            fixture.receive_key(room_key).await;
            if !behind_gap {
                let reaction = {
                    let event_cache = fixture.client.event_cache().unwrap();
                    let (cache, _drop_handles) = event_cache.room(&id).await.unwrap();
                    cache
                        .find_event(event_id!("$late:example.invalid"))
                        .await
                        .unwrap()
                        .unwrap()
                };
                fixture.evict().await;
                let history = history_beyond_a_walk(0, Some(reaction));
                update_history(&fixture.client, &id, history).await;
            }

            let before = fixture.projection_reads();
            // The SDK's latest event is still a bound.
            assert_eq!(fixture.activity(0).await, Some(1), "gap: {behind_gap}");
            let reads = fixture.projection_reads() - before;
            assert!(reads <= WALK, "{reads} reads");
            let memory = fixture.state.memory();
            assert_eq!(memory.activity_behind_gap, u64::from(behind_gap));
            assert_eq!(memory.activity_beyond_limit, u64::from(!behind_gap));
            fixture.assert_settled().await;
            fixture.assert_matches_reference().await;
        }
    });
}

/// The same changes with and without a room list. Nothing may be read for the
/// list under another name.
#[test]
fn a_room_list_adds_no_reads_under_any_origin() {
    run(async {
        /// The SDK indexes a sync on its own task, which no update announces.
        async fn reads_at_rest(fixture: &Fixture) -> Vec<(PersistedReadOrigin, u64)> {
            let mut reads = fixture.all_reads();
            loop {
                tokio::time::sleep(Duration::from_millis(200)).await;
                let later = fixture.all_reads();
                if later == reads {
                    return reads;
                }
                reads = later;
            }
        }

        async fn reads_of_ordinary_changes(project: bool) -> Vec<(PersistedReadOrigin, u64)> {
            let mut fixture = Fixture::new(10).await;
            let before = reads_at_rest(&fixture).await;
            for index in 0..10 {
                let id = room_id(index);
                let message =
                    OwnedEventId::try_from(format!("$new{index}:example.invalid")).unwrap();
                fixture.sync([own_receipt(&fixture.client, index)]).await;
                if project {
                    fixture.project_updates().await;
                }
                fixture
                    .sync([JoinedRoomBuilder::new(&id)
                        .add_state_event(factory(&id).room_name("Renamed"))
                        .add_timeline_event(
                            factory(&id)
                                .text_msg("new")
                                .event_id(&message)
                                .server_ts(timestamp(LATER_MS)),
                        )])
                    .await;
                fixture.wait_for_latest(index, &message).await;
                if project {
                    fixture.project_updates().await;
                    fixture.project_observed().await;
                }
            }
            reads_at_rest(&fixture)
                .await
                .into_iter()
                .zip(before)
                .map(|((origin, after), (_, before))| (origin, after - before))
                .collect()
        }

        let (with, without) = tokio::join!(
            reads_of_ordinary_changes(true),
            reads_of_ordinary_changes(false)
        );
        println!("RECOVERY2918 with list {with:?}");
        println!("RECOVERY2918 without   {without:?}");
        for ((origin, with), (_, without)) in with.into_iter().zip(without) {
            // These follow a message on tasks of their own, and find it in memory
            // when they run before its room is unloaded again.
            let per_message = match origin {
                PersistedReadOrigin::LatestEvent => 1,
                PersistedReadOrigin::LiveIndexing => 3,
                _ => {
                    assert_eq!(with, without, "{origin:?}");
                    continue;
                }
            };
            for reads in [with, without] {
                assert!(reads <= 10 * per_message, "{origin:?}: {reads}");
            }
        }
    });
}

/// Reads that overlap in time count for the task that asked, and nothing is
/// left over.
#[test]
fn overlapping_readers_count_for_themselves() {
    run(async {
        use koushi_diagnostics::HistoryOrigin;
        let mut fixture = Fixture::new(1).await;
        let id = room_id(0);
        let (cache, _drop_handles) = fixture
            .client
            .event_cache()
            .unwrap()
            .room(&id)
            .await
            .unwrap();
        let before = fixture.reads();
        let barrier = Arc::new(Barrier::new(4));
        let readers = [
            (HistoryOrigin::Crawler, 3),
            (HistoryOrigin::Hydration, 5),
            (HistoryOrigin::Receipts, 7),
        ]
        .map(|(origin, count)| {
            let (cache, barrier) = (cache.clone(), barrier.clone());
            tokio::spawn(koushi_sdk::attribute_history_reads(origin, async move {
                for event in 0..count {
                    barrier_once(event, &barrier).await;
                    cache.find_event(&seeded_event_id(0, 0)).await.unwrap();
                }
            }))
        });
        fixture.state = RoomListProjectionState::new(present_latest_event_text);
        barrier.wait().await;
        fixture.project_everything().await;
        for reader in readers {
            reader.await.unwrap();
        }

        let after = fixture.reads();
        let read =
            |origin, operation| after.calls(origin, operation) - before.calls(origin, operation);
        use PersistedReadOperation as Op;
        use PersistedReadOrigin as Origin;
        assert_eq!(read(Origin::Crawler, Op::Event), 3);
        assert_eq!(read(Origin::Hydration, Op::Event), 5);
        assert_eq!(read(Origin::Receipts, Op::Event), 7);
        assert_eq!(read(Origin::RoomProjection, Op::TailChunk), 1);
        let total = |origin| after.total_calls(origin) - before.total_calls(origin);
        assert_eq!(total(Origin::RoomProjection), 1);
        assert_eq!(total(Origin::Unknown), 0);
        assert_eq!(
            Origin::ALL.into_iter().map(total).sum::<u64>(),
            3 + 5 + 7 + 1
        );
    });
}

/// The readers start together with the projection.
async fn barrier_once(event: u64, barrier: &Barrier) {
    if event == 0 {
        barrier.wait().await;
    }
}

#[test]
fn summaries_hold_rooms_and_not_their_history() {
    run(async {
        const ROOMS: usize = 20;
        let mut fixture = Fixture::new(ROOMS).await;
        let event_cache = fixture.client.event_cache().unwrap().clone();
        let small = fixture.state.memory();
        assert_eq!(small.rooms, ROOMS as u64);

        // Give every room fifty more events of the same size.
        for index in 0..ROOMS {
            let id = room_id(index);
            let mut room = JoinedRoomBuilder::new(&id);
            for event in 0..50 {
                room = room.add_timeline_event(
                    factory(&id)
                        .text_msg(format!("seeded {}", event % 10))
                        .event_id(
                            OwnedEventId::try_from(format!(
                                "$more{index:02}-{event:02}:example.invalid"
                            ))
                            .unwrap(),
                        )
                        .server_ts(timestamp(LATER_MS + event)),
                );
            }
            fixture.sync([room]).await;
        }
        let newest = |index: usize| {
            OwnedEventId::try_from(format!("$more{index:02}-49:example.invalid")).unwrap()
        };
        fixture.project_updates().await;
        for index in 0..ROOMS {
            fixture.wait_for_latest(index, &newest(index)).await;
        }
        fixture.project_observed().await;
        let large = fixture.state.memory();
        println!(
            "RECOVERY2918 summaries rooms={} bytes={} bytes_after_50_more_events={}",
            small.rooms, small.retained_bytes, large.retained_bytes
        );
        // A few remembered event IDs, and no event.
        assert!(large.retained_bytes <= small.retained_bytes + 512 * ROOMS as u64);

        // Keep one timeline open; the summaries neither need nor hold it.
        let id = room_id(0);
        let (cache, drop_handles) = event_cache.room(&id).await.unwrap();
        event_cache
            .set_room_history_retained(&id, true)
            .await
            .unwrap();
        let (_, subscriber) = cache.subscribe().await.unwrap();
        let open = event_cache.memory_diagnostics().await;
        fixture.project_everything().await;
        let after = event_cache.memory_diagnostics().await;
        println!("RECOVERY2918 one timeline open {open:?}");
        assert_eq!(open, after, "a projection opens and loads no timeline");

        drop((subscriber, drop_handles, cache));
        event_cache
            .set_room_history_retained(&id, false)
            .await
            .unwrap();
        fixture.evict().await;
        let evicted = event_cache.memory_diagnostics().await;
        println!("RECOVERY2918 evicted {evicted:?}");
        assert_eq!(evicted.rooms, evicted.zero_subscriber_rooms);
        assert_eq!(fixture.state.memory(), large, "summaries outlive timelines");
        fixture.assert_matches_reference().await;

        // Logout and account replacement leave no room behind.
        let result = fixture
            .state
            .project(
                Vec::new(),
                Vec::new(),
                None,
                &RoomListProjectionInvalidation::default(),
                &mut fixture.ledger,
            )
            .await;
        assert!(result.snapshot.rooms.is_empty());
        assert_eq!(fixture.state.memory(), Default::default());
    });
}

/// The summary keeps what the list shows, not the message it comes from: the
/// spoilers are hidden before the text is cut, or a cut spoiler would show.
#[test]
fn a_summary_keeps_no_hidden_text_and_no_long_message() {
    const SECRET: &str = "hidden";
    run(async {
        let mut fixture = Fixture::new(2).await;
        let before = fixture.state.memory().retained_bytes;
        // The spoiler starts before the limit of the kept text and ends after.
        let (lead, secret) = ("a".repeat(4_000), format!("{SECRET} ").repeat(5_000));
        let plain = format!("{lead}||{secret}|| end");
        let html = format!("{lead}<span data-mx-spoiler>{secret}</span> end");
        let contents = [
            RoomMessageEventContent::text_plain(plain),
            RoomMessageEventContent::text_html(format!("{lead}{secret} end"), html),
        ];
        for (index, content) in contents.into_iter().enumerate() {
            let id = room_id(index);
            let event_id = OwnedEventId::try_from(format!("$long{index}:example.invalid")).unwrap();
            let event = factory(&id)
                .event(content)
                .event_id(&event_id)
                .server_ts(timestamp(LATER_MS));
            fixture
                .sync([JoinedRoomBuilder::new(&id).add_timeline_event(event)])
                .await;
            fixture.project_updates().await;
            fixture.wait_for_latest(index, &event_id).await;
            let snapshot = fixture.project_observed().await;
            let room = snapshot
                .rooms
                .iter()
                .find(|room| room.room_id == id.as_str())
                .unwrap();
            let latest = room.latest_event.as_ref().unwrap();
            for text in [&latest.preview, &latest.message_text] {
                let text = text.as_deref().unwrap();
                assert!(text.starts_with(&lead));
                assert!(!text.contains(SECRET), "a hidden text is kept");
                assert!(text.ends_with("█ end"));
            }
        }
        let grown = fixture.state.memory().retained_bytes - before;
        assert!(grown < 2 * 2 * 5_000, "{grown} bytes for two messages");
        fixture.assert_matches_reference().await;
    });
}
