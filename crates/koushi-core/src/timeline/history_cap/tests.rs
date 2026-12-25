use koushi_protocol::event::{
    TimelineDiff, TimelineItem, TimelineUnreadPosition, TimelineViewportObservation,
};
use koushi_protocol::ids::TimelineKind;

use super::{EvictedReadMarker, evicted_event_ids};
use crate::timeline::batch_delta::BatchDelta;
use crate::timeline::navigation::derive_timeline_navigation_snapshot_with_read_state;
use crate::timeline::test_support::{room_key, timeline_item};

const OWN: Option<&str> = Some("@me:test");

fn id(row: usize) -> String {
    format!("$row-{row}:test")
}

fn rows(range: std::ops::Range<usize>) -> Vec<TimelineItem> {
    range
        .map(|row| timeline_item(&id(row), Some("body"), "@a:test", false))
        .collect()
}

fn follow(
    current: Option<EvictedReadMarker>,
    marker: &str,
    evicted: &[TimelineItem],
    added: &[TimelineItem],
) -> Option<EvictedReadMarker> {
    EvictedReadMarker::after_batch(
        current,
        &room_key().kind,
        Some(marker),
        OWN,
        evicted,
        added.iter(),
    )
}

/// Position, first unread event and number of unread messages.
fn unread(
    items: &[TimelineItem],
    marker: &str,
    evicted: Option<&EvictedReadMarker>,
) -> (TimelineUnreadPosition, Option<String>, u64) {
    let kind: TimelineKind = room_key().kind;
    let snapshot = derive_timeline_navigation_snapshot_with_read_state(
        &kind,
        items,
        Some(marker),
        Some(marker),
        evicted,
        None,
        koushi_protocol::event::TimelineReadStateSync::Synced,
        &TimelineViewportObservation {
            first_visible_event_id: items.last().map(|_| id(9)),
            last_visible_event_id: items.last().map(|_| id(9)),
            at_bottom: true,
            ..Default::default()
        },
        OWN,
    );
    (
        snapshot.unread_position,
        snapshot.first_unread_event_id,
        snapshot.unread_event_count,
    )
}

#[test]
fn an_unloaded_read_marker_stays_above_with_its_unread_messages() {
    let marker = id(2);
    let before = unread(&rows(0..10), &marker, None);
    assert_eq!(
        before,
        (TimelineUnreadPosition::AboveViewport, Some(id(3)), 7)
    );

    // Twice, as the room keeps growing.
    let evicted = follow(None, &marker, &rows(0..5), &[]);
    assert_eq!(unread(&rows(5..10), &marker, evicted.as_ref()), before);
    let evicted = follow(evicted, &marker, &rows(5..7), &[]);
    assert_eq!(unread(&rows(7..10), &marker, evicted.as_ref()), before);

    // Scrolling back counts no message twice.
    let evicted = follow(evicted, &marker, &[], &rows(4..7));
    assert_eq!(unread(&rows(4..10), &marker, evicted.as_ref()), before);
    let evicted = follow(evicted, &marker, &[], &rows(0..4));
    assert_eq!(evicted, None, "the marker is loaded again");
    assert_eq!(unread(&rows(0..10), &marker, None), before);
}

#[test]
fn an_unloaded_read_marker_can_move_on_another_device() {
    let evicted = follow(None, &id(2), &rows(0..7), &[]);
    let after_five = unread(&rows(7..10), &id(5), evicted.as_ref());
    assert_eq!(
        after_five,
        (TimelineUnreadPosition::AboveViewport, Some(id(6)), 4)
    );
    // Read up to a loaded message: nothing has to be remembered.
    assert_eq!(follow(evicted, &id(8), &[], &rows(10..11)), None);
}

#[test]
fn a_marker_that_was_never_loaded_is_still_unknown() {
    let evicted = follow(None, "$elsewhere:test", &rows(0..5), &[]);
    assert_eq!(evicted, None);
    assert_eq!(
        unread(&rows(5..10), "$elsewhere:test", None).0,
        TimelineUnreadPosition::Unknown
    );
}

#[test]
fn only_rows_that_are_gone_without_a_reset_are_unloaded() {
    let before = rows(0..5);
    let evicted = |diffs: &[TimelineDiff]| {
        let delta = BatchDelta::new(before.len(), diffs);
        let mut evicted = evicted_event_ids(diffs, &delta.copy_replaced(&before), delta.added())
            .into_iter()
            .collect::<Vec<_>>();
        evicted.sort();
        evicted
    };
    let remove = |index| TimelineDiff::Remove { index };

    assert_eq!(evicted(&[remove(0), remove(0)]), [id(0), id(1)]);
    // A redaction or an edit replaces its row.
    let replacement = before[1].clone();
    assert!(
        evicted(&[TimelineDiff::Set {
            index: 1,
            item: replacement.clone()
        }])
        .is_empty()
    );
    // An event that moves is removed first.
    assert!(evicted(&[remove(1), TimelineDiff::PushBack { item: replacement }]).is_empty());
    assert!(evicted(&[TimelineDiff::Clear]).is_empty());
}
