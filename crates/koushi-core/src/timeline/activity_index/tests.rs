use std::collections::{BTreeMap, BTreeSet, HashMap};

use koushi_protocol::event::{TimelineDiff, TimelineFormattedBody, TimelineItem, TimelineItemId};
use koushi_protocol::ids::{AccountKey, TimelineKey, TimelineKind};
use koushi_state::{ActivityRow, AppAction};

use super::{
    ActivityIndexWork, CANONICAL_ACTIVITY_WINDOW_MAX_ROWS, CanonicalActivityDelta,
    CanonicalActivityIndex,
};
use crate::timeline::batch_delta::BatchDelta;
use crate::timeline::preview_projection::{PreviewProjectionCache, PreviewWork};
use crate::timeline::test_support::timeline_item;

const WINDOW: usize = CANONICAL_ACTIVITY_WINDOW_MAX_ROWS;

fn room_key() -> TimelineKey {
    TimelineKey::room(
        AccountKey("@me:example.test".to_owned()),
        "!room:example.test".to_owned(),
    )
}

fn event_id(at: usize) -> String {
    format!("$event-{at:05}:example.test")
}

/// Every message mentions a user, so a preview that is built again is a parse
/// that is counted.
fn message(at: usize, body: &str) -> TimelineItem {
    let mut item = timeline_item(&event_id(at), Some(body), "@alice:example.test", false);
    item.timestamp_ms = Some(at as u64);
    item.formatted = Some(TimelineFormattedBody {
        html: format!("<a href=\"https://matrix.to/#/@bob:example.test\">Bob</a>: {body}"),
        plain_text: format!("Bob: {body}"),
        code_blocks: Vec::new(),
    });
    item.mentioned_user_ids = vec!["@bob:example.test".to_owned()];
    item
}

fn redacted(at: usize) -> TimelineItem {
    let mut item = timeline_item(&event_id(at), None, "@alice:example.test", false);
    item.timestamp_ms = Some(at as u64);
    item.is_redacted = true;
    item
}

/// What the runtime holds after it applied every published delta.
#[derive(Debug, Default, Eq, PartialEq)]
struct Consumer {
    rows: BTreeMap<String, String>,
    hidden: BTreeSet<String>,
    redacted: BTreeSet<String>,
}

fn row_parts(row: ActivityRow) -> (String, String) {
    (
        row.event_id.expect("event row"),
        row.preview.expect("eligible row has a preview"),
    )
}

impl Consumer {
    fn of(index: &CanonicalActivityIndex) -> Self {
        let AppAction::CanonicalActivityWindowReconciled {
            rows,
            redacted_event_ids,
            hidden_event_ids,
            ..
        } = index.window_action()
        else {
            panic!("the window is published as a replacement");
        };
        Self {
            rows: rows.into_iter().map(row_parts).collect(),
            hidden: hidden_event_ids.into_iter().collect(),
            redacted: redacted_event_ids.into_iter().collect(),
        }
    }

    fn apply(&mut self, delta: CanonicalActivityDelta) {
        for event_id in &delta.removed_event_ids {
            assert!(self.rows.remove(event_id).is_some(), "removed a held row");
        }
        self.rows.extend(delta.rows.into_iter().map(row_parts));
        for event_id in &delta.unhidden_event_ids {
            assert!(self.hidden.remove(event_id), "unhid a held id");
        }
        self.hidden.extend(delta.hidden_event_ids);
        self.redacted.extend(delta.redacted_event_ids);
        assert!(self.rows.len() <= WINDOW && self.hidden.len() <= WINDOW);
    }
}

/// One Room actor's use of the index: commit a batch, then follow it.
struct Room {
    items: Vec<TimelineItem>,
    index: CanonicalActivityIndex,
    cache: PreviewProjectionCache,
    consumer: Consumer,
}

impl Room {
    fn new(items: Vec<TimelineItem>) -> Self {
        let mut cache = PreviewProjectionCache::default();
        let mut index = CanonicalActivityIndex::from_items(&room_key(), &items, &mut cache)
            .expect("a room feeds Activity");
        let consumer = Consumer::of(&index);
        index.take_work();
        cache.take_work();
        Self {
            items,
            index,
            cache,
            consumer,
        }
    }

    fn commit(&mut self, diffs: &[TimelineDiff]) -> (ActivityIndexWork, PreviewWork) {
        let delta = BatchDelta::new(self.items.len(), diffs);
        let replaced = delta.copy_replaced(&self.items);
        for diff in diffs {
            match diff.clone() {
                TimelineDiff::PushFront { item } => self.items.insert(0, item),
                TimelineDiff::PushBack { item } => self.items.push(item),
                TimelineDiff::Insert { index, item } => self.items.insert(index, item),
                TimelineDiff::Set { index, item } => self.items[index] = item,
                TimelineDiff::Remove { index } => {
                    self.items.remove(index);
                }
                TimelineDiff::Truncate { length } => self.items.truncate(length),
                TimelineDiff::Clear => self.items.clear(),
                TimelineDiff::Reset { items } => self.items = items,
            }
        }
        let ranks = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(rank, item)| match &item.id {
                TimelineItemId::Event { event_id } => Some((event_id.clone(), rank as u64)),
                _ => None,
            })
            .collect::<HashMap<_, _>>();
        let change = self.index.apply_batch(
            &replaced,
            delta.added(),
            &self.items,
            &ranks,
            &mut self.cache,
        );
        self.consumer.apply(change);
        (self.index.take_work(), self.cache.take_work())
    }

    /// The window a full rebuild from the same timeline publishes.
    fn rebuilt(&self) -> Consumer {
        let mut cache = PreviewProjectionCache::default();
        let index = CanonicalActivityIndex::from_items(&room_key(), &self.items, &mut cache)
            .expect("a room feeds Activity");
        Consumer::of(&index)
    }

    fn assert_matches_rebuild(&self) {
        let rebuilt = self.rebuilt();
        assert_eq!(self.consumer.rows, rebuilt.rows);
        assert_eq!(self.consumer.hidden, rebuilt.hidden);
        // Tombstones outlive the row they were made for.
        assert!(self.consumer.redacted.is_superset(&rebuilt.redacted));
    }
}

fn messages(count: usize) -> Vec<TimelineItem> {
    (0..count).map(|at| message(at, "hello")).collect()
}

#[test]
fn only_a_room_timeline_feeds_activity() {
    let key = TimelineKey {
        account_key: AccountKey("@me:example.test".to_owned()),
        kind: TimelineKind::Thread {
            room_id: "!room:example.test".to_owned(),
            root_event_id: event_id(0),
        },
    };
    let mut cache = PreviewProjectionCache::default();
    assert!(CanonicalActivityIndex::from_items(&key, &messages(3), &mut cache).is_none());
}

/// Each change costs the same in a room of 200 rows and in one of 3,000: the
/// rows the batch names, and the one that is promoted.
#[test]
fn the_work_of_a_batch_does_not_follow_the_window() {
    for size in [200usize, 3_000] {
        let newest = size - 1;
        let mut room = Room::new(messages(size));
        let one_digest = room.cache.activity_preview(&room.items[newest]);
        assert_eq!(one_digest.preview.as_deref(), Some("@Bob: hello"));
        let one_digest = room.cache.take_work().digest_bytes;
        assert!(one_digest > 0);
        let idle = PreviewWork::default();
        let visited = |rows_visited, rows_emitted| ActivityIndexWork {
            rows_visited,
            rows_emitted,
        };

        // Metadata of a shown row: nothing is sent, nothing is formatted.
        let mut reacted = message(newest, "hello");
        reacted.is_edited = true;
        let (rows, preview) = room.commit(&[TimelineDiff::Set {
            index: newest,
            item: reacted,
        }]);
        assert_eq!(rows, visited(2, 0));
        assert_eq!(
            preview,
            PreviewWork {
                lookups: 1,
                digest_bytes: one_digest,
                ..idle
            }
        );

        // A row below the window: not even its preview is looked up.
        let (rows, preview) = room.commit(&[TimelineDiff::Set {
            index: 0,
            item: message(0, "edited"),
        }]);
        assert_eq!((rows, preview), (visited(2, 0), idle));

        // An edit of a shown row.
        let (rows, preview) = room.commit(&[TimelineDiff::Set {
            index: newest,
            item: message(newest, "again"),
        }]);
        assert_eq!(rows, visited(2, 1));
        assert_eq!((preview.lookups, preview.mention_parses), (1, 1));
        assert_eq!(room.consumer.rows[&event_id(newest)], "@Bob: again");

        // A new message pushes the oldest shown row out.
        let (rows, preview) = room.commit(&[TimelineDiff::PushBack {
            item: message(size, "new"),
        }]);
        assert_eq!(rows, visited(1, 1));
        assert_eq!((preview.lookups, preview.mention_parses), (1, 1));
        assert!(!room.consumer.rows.contains_key(&event_id(size - WINDOW)));

        // Its removal brings that row back, from the reserve.
        let (rows, preview) = room.commit(&[TimelineDiff::Remove { index: size }]);
        assert_eq!(rows, visited(2, 1));
        assert_eq!((preview.lookups, preview.mention_parses), (1, 0));
        assert!(room.consumer.rows.contains_key(&event_id(size - WINDOW)));

        // A redaction promotes a row that was never formatted.
        let (rows, preview) = room.commit(&[TimelineDiff::Set {
            index: newest,
            item: redacted(newest),
        }]);
        assert_eq!(rows, visited(3, 1));
        assert_eq!((preview.lookups, preview.mention_parses), (1, 1));
        assert!(room.consumer.redacted.contains(&event_id(newest)));
        assert!(
            room.consumer
                .rows
                .contains_key(&event_id(size - WINDOW - 1))
        );

        // So does hiding one, and showing it again gives the place back.
        let mut hidden = message(newest - 1, "hello");
        hidden.is_hidden = true;
        let (rows, _) = room.commit(&[TimelineDiff::Set {
            index: newest - 1,
            item: hidden,
        }]);
        assert_eq!(rows, visited(3, 1));
        assert!(room.consumer.hidden.contains(&event_id(newest - 1)));
        assert_eq!(room.consumer.rows.len(), WINDOW);
        let (rows, _) = room.commit(&[TimelineDiff::Set {
            index: newest - 1,
            item: message(newest - 1, "hello"),
        }]);
        assert_eq!(rows, visited(2, 1));
        assert!(room.consumer.hidden.is_empty());

        // History that scrolls in stays in the reserve.
        let mut older = message(0, "older");
        older.id = TimelineItemId::Event {
            event_id: "$older:example.test".to_owned(),
        };
        let (rows, preview) = room.commit(&[TimelineDiff::PushFront { item: older }]);
        assert_eq!((rows, preview), (visited(1, 0), idle));
        room.assert_matches_rebuild();
    }
}

#[test]
fn a_window_smaller_than_the_bound_has_nothing_to_promote() {
    let mut room = Room::new(messages(4));
    let (rows, _) = room.commit(&[TimelineDiff::Set {
        index: 1,
        item: redacted(1),
    }]);
    assert_eq!((rows.rows_visited, rows.rows_emitted), (2, 0));
    assert_eq!(room.consumer.rows.len(), 3);
    room.assert_matches_rebuild();
}

/// The published window can be sent again without reading the timeline.
#[test]
fn a_replay_publishes_the_window_without_work() {
    let mut room = Room::new(messages(500));
    assert_eq!(Consumer::of(&room.index), room.consumer);
    assert_eq!(room.index.take_work(), ActivityIndexWork::default());
    assert_eq!(room.cache.take_work(), PreviewWork::default());
}

/// Only the window is formatted when a room is loaded.
#[test]
fn loading_a_room_formats_the_window_only() {
    let mut cache = PreviewProjectionCache::default();
    CanonicalActivityIndex::from_items(&room_key(), &messages(1_000), &mut cache);
    assert_eq!(cache.take_work().computes, WINDOW);
}

/// Whatever the diffs are, the deltas add up to what a rebuild would publish.
#[test]
fn deltas_add_up_to_a_full_rebuild() {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut random = move |bound: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % bound as u64) as usize
    };
    for start in [3usize, 130, 400] {
        let mut room = Room::new(messages(start));
        let mut next = start;
        for _ in 0..300 {
            let mut diffs = Vec::new();
            let mut len = room.items.len();
            for _ in 0..=random(4) {
                let mut item = message(next, "text");
                // Out of order and equal timestamps both occur.
                item.timestamp_ms = Some(random(start + 200) as u64);
                match random(5) {
                    0 => item.is_hidden = true,
                    1 => {
                        item.is_redacted = true;
                        item.is_hidden = random(2) == 0;
                    }
                    2 => {
                        item.body = Some("  ".to_owned());
                        item.formatted = None;
                    }
                    _ => {}
                }
                match random(if len == 0 { 3 } else { 9 }) {
                    0 => {
                        diffs.push(TimelineDiff::PushBack { item });
                        len += 1;
                    }
                    1 => {
                        diffs.push(TimelineDiff::PushFront { item });
                        len += 1;
                    }
                    2 => {
                        diffs.push(TimelineDiff::Insert {
                            index: random(len + 1),
                            item,
                        });
                        len += 1;
                    }
                    3..=5 => {
                        let index = random(len);
                        // A `Set` of a retained row keeps its identity.
                        if diffs.is_empty() {
                            item.id = room.items[index].id.clone();
                            if random(3) > 0 {
                                item.timestamp_ms = room.items[index].timestamp_ms;
                            }
                        }
                        diffs.push(TimelineDiff::Set { index, item });
                    }
                    6 | 7 => {
                        diffs.push(TimelineDiff::Remove { index: random(len) });
                        len -= 1;
                    }
                    _ if random(40) == 0 => {
                        diffs.push(TimelineDiff::Clear);
                        len = 0;
                    }
                    _ => {}
                }
                next += 1;
            }
            room.commit(&diffs);
            room.assert_matches_rebuild();
        }
    }
}
