use koushi_protocol::{
    event::{TimelineDiff, TimelineItem, TimelineItemId},
    ids::{AccountKey, TimelineKey},
};

use super::{BatchDelta, resolve_removals, take_copied_rows, take_resolve_steps};
use crate::timeline::{
    display_projection::apply_timeline_diffs_to_items, test_support::timeline_item,
    thread_projection::thread_summary_affected_root_event_ids,
};

fn row(id: usize) -> TimelineItem {
    timeline_item(&format!("$row-{id}:test"), Some("body"), "@a:test", false)
}

fn added(delta: &BatchDelta<'_>) -> Vec<TimelineItem> {
    delta.added().cloned().collect()
}

fn missing_from(rows: &[TimelineItem], other: &[TimelineItem]) -> Vec<TimelineItem> {
    rows.iter()
        .filter(|row| other.iter().all(|candidate| candidate.id != row.id))
        .cloned()
        .collect()
}

#[test]
fn the_copied_rows_follow_the_batch_and_not_the_history() {
    for history in [10, 10_000] {
        let before = (0..history).map(row).collect::<Vec<_>>();
        let copies = |diffs: &[TimelineDiff]| {
            take_copied_rows();
            let delta = BatchDelta::new(before.len(), diffs);
            delta.copy_replaced(&before);
            take_copied_rows()
        };
        let item = row(history);
        assert_eq!(copies(&[TimelineDiff::PushBack { item: item.clone() }]), 0);
        assert_eq!(copies(&[TimelineDiff::PushFront { item: item.clone() }]), 0);
        let set = TimelineDiff::Set { index: 4, item };
        assert_eq!(copies(std::slice::from_ref(&set)), 1);
        assert_eq!(copies(&[set, TimelineDiff::Remove { index: 7 }]), 2);
        assert_eq!(copies(&[TimelineDiff::Clear]), history);
    }
}

#[test]
fn a_row_added_and_dropped_in_one_batch_is_on_neither_side() {
    let before = (0..3).map(row).collect::<Vec<_>>();
    let diffs = [
        TimelineDiff::Insert {
            index: 1,
            item: row(9),
        },
        TimelineDiff::Remove { index: 1 },
    ];
    let delta = BatchDelta::new(before.len(), &diffs);
    assert!(added(&delta).is_empty());
    assert!(delta.copy_replaced(&before).is_empty());
}

/// Every diff kind, in and out of range, against the plain replay.
#[test]
fn random_batches_agree_with_a_full_replay() {
    let mut seed = 2701_u64;
    let mut next = move |bound: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % bound
    };
    let key = TimelineKey::room(AccountKey("@me:test".to_owned()), "!room:test".to_owned());
    let mut fresh = 1000;
    for _ in 0..2000 {
        let len = next(8);
        let mut before = (0..len).map(row).collect::<Vec<_>>();
        for item in &mut before {
            item.thread_root = Some(format!("$root-{}:test", next(4)));
        }
        let mut diffs = Vec::new();
        for _ in 0..=next(6) {
            fresh += 1;
            let mut item = row(fresh);
            item.thread_root = Some(format!("$root-{}:test", next(9)));
            let index = next(10);
            diffs.push(match next(16) {
                0..=2 => TimelineDiff::PushFront { item },
                3..=5 => TimelineDiff::PushBack { item },
                6..=8 => TimelineDiff::Insert { index, item },
                9..=11 => TimelineDiff::Set { index, item },
                12 | 13 => TimelineDiff::Remove { index },
                14 => TimelineDiff::Truncate { length: index },
                _ if index == 0 => TimelineDiff::Clear,
                _ => TimelineDiff::Reset { items: vec![item] },
            });
        }
        let mut after = before.clone();
        apply_timeline_diffs_to_items(&mut after, &diffs);
        let delta = BatchDelta::new(before.len(), &diffs);
        let replaced = delta.copy_replaced(&before);
        assert_eq!(added(&delta), missing_from(&after, &before), "{diffs:?}");
        assert_eq!(replaced, missing_from(&before, &after), "{diffs:?}");
        assert_eq!(
            thread_summary_affected_root_event_ids(&key, &replaced, delta.added()),
            thread_summary_affected_root_event_ids(&key, &before, &after),
        );
    }
}

/// A row that keeps its event id is on both sides, so it compares as changed.
#[test]
fn an_edited_row_is_both_replaced_and_added() {
    let before = (0..5).map(row).collect::<Vec<_>>();
    let mut edited = before[2].clone();
    edited.body = Some("edited".to_owned());
    let diffs = [TimelineDiff::Set {
        index: 2,
        item: edited.clone(),
    }];
    let delta = BatchDelta::new(before.len(), &diffs);
    assert_eq!(delta.copy_replaced(&before), [before[2].clone()]);
    assert_eq!(added(&delta), [edited]);
    assert!(
        matches!(&before[2].id, TimelineItemId::Event { event_id } if event_id == "$row-2:test")
    );
}

/// #2713: every pattern costs about the same, and none depends on the history.
#[test]
fn a_run_of_removals_is_not_quadratic() {
    const REMOVALS: usize = 4_096;
    for removals in [
        vec![1; REMOVALS],
        // Leaves one row between two removed ones.
        (1..=REMOVALS).collect(),
        (1..=REMOVALS).rev().collect(),
    ] {
        take_resolve_steps();
        let rows = resolve_removals(1_000_000, &removals);
        assert!(rows.iter().all(Option::is_some));
        // 4,096 rows are halved 12 times.
        assert_eq!(take_resolve_steps(), 12 * REMOVALS);
    }
    assert_eq!(
        resolve_removals(6, &[1, 2, 3, 3, 0, 1, 0]),
        [Some(1), Some(3), Some(5), None, Some(0), Some(4), Some(2)]
    );
}

#[test]
fn random_runs_of_removals_agree_with_a_full_replay() {
    let mut seed = 2713_u64;
    let mut next = move |bound: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % bound
    };
    for _ in 0..500 {
        let before = (0..next(40)).map(row).collect::<Vec<_>>();
        let mut diffs = (0..next(4))
            .map(|id| TimelineDiff::Insert {
                index: next(40),
                item: row(100 + id),
            })
            .collect::<Vec<_>>();
        diffs.extend((0..next(30)).map(|_| TimelineDiff::Remove { index: next(42) }));
        let mut after = before.clone();
        apply_timeline_diffs_to_items(&mut after, &diffs);
        let delta = BatchDelta::new(before.len(), &diffs);
        assert_eq!(added(&delta), missing_from(&after, &before), "{diffs:?}");
        assert_eq!(
            delta.copy_replaced(&before),
            missing_from(&before, &after),
            "{diffs:?}"
        );
    }
}
