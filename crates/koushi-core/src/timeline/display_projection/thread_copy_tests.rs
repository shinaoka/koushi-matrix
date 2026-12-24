//! #2701: a small batch in a long thread copies the rows it changes, not the
//! loaded thread. A thread has no display window, so its list is unbounded.
//!
//! Every row carries a body of one unusual size, so the number of allocations
//! of that size is the number of rows whose payload was copied, wherever in
//! the projection the copy happens.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
};

use koushi_protocol::event::{
    TimelineDiff, TimelineItem, TimelineMediaKind, TimelineSendState, TimelineViewportObservation,
};

use super::super::test_support::{room_key, thread_key, timeline_item, timeline_media_item};
use super::{
    DisplayProjectionContext, DisplayProjectionState, apply_timeline_diffs_to_items,
    finalize_display_projection_diffs, project_sdk_batch,
};

const BODY_LEN: usize = 4099;

thread_local! {
    static BODIES: Cell<usize> = const { Cell::new(0) };
}

fn count(size: usize) {
    if size == BODY_LEN {
        BODIES.set(BODIES.get() + 1);
    }
}

struct CountingAllocator;

// SAFETY: every call is forwarded unchanged to the system allocator.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        // SAFETY: the caller upholds the contract of `alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        // SAFETY: the caller upholds the contract of `alloc_zeroed`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count(new_size);
        // SAFETY: `ptr` came from this allocator with this layout.
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from this allocator with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

/// Used by the unit-test binary only.
#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn row(id: usize, fill: &str) -> TimelineItem {
    timeline_item(
        &format!("$row-{id}:test"),
        Some(&fill.repeat(BODY_LEN)),
        "@sender:test",
        false,
    )
}

/// Row payloads copied by an append, an edit, a removal and an older page of
/// one row, in a thread that already holds `history` rows.
fn copied_rows(history: usize) -> [usize; 4] {
    let context = DisplayProjectionContext::for_timeline(
        &thread_key().kind,
        &TimelineViewportObservation::default(),
    );
    let mut canonical = (0..history).map(|id| row(id, "a")).collect::<Vec<_>>();
    let mut state = DisplayProjectionState::from_canonical_window(&canonical, 0..history);
    [
        TimelineDiff::PushBack {
            item: row(history, "a"),
        },
        TimelineDiff::Set {
            index: 3,
            item: row(3, "b"),
        },
        TimelineDiff::Remove { index: 5 },
        TimelineDiff::PushFront {
            item: row(history + 1, "a"),
        },
    ]
    .map(|diff| {
        let mut desktop = state.display_items().to_vec();
        BODIES.set(0);
        let batch = project_sdk_batch(
            &mut canonical,
            &mut state,
            std::slice::from_ref(&diff),
            &context,
        );
        let copied = BODIES.get();
        assert_eq!(batch.display_diffs.len(), 1);
        apply_timeline_diffs_to_items(&mut desktop, &batch.display_diffs);
        assert!(desktop == state.display_items());
        assert_eq!(desktop.len(), canonical.len());
        copied
    })
}

#[test]
fn a_small_thread_batch_copies_only_the_rows_it_changes() {
    // One copy each for the canonical list, the slot, the display row and the
    // published diff; a removal copies nothing.
    assert_eq!([1_000, 10_000].map(copied_rows), [[4, 4, 0, 4]; 2]);
}

/// Row payloads copied by one batch in a thread of `history` rows, and the
/// published diffs as `(operation, index)`.
fn copied_by_batch(history: usize, diffs: &[TimelineDiff]) -> (usize, Vec<(&'static str, usize)>) {
    let context = DisplayProjectionContext::for_timeline(
        &thread_key().kind,
        &TimelineViewportObservation::default(),
    );
    let mut canonical = (0..history).map(|id| row(id, "a")).collect::<Vec<_>>();
    let mut state = DisplayProjectionState::from_canonical_window(&canonical, 0..history);
    let mut desktop = state.display_items().to_vec();
    // The first projection only gives the rows their display metadata.
    let first = state.reproject(&context);
    apply_timeline_diffs_to_items(&mut desktop, &first);
    BODIES.set(0);
    let batch = project_sdk_batch(&mut canonical, &mut state, diffs, &context);
    let copied = BODIES.get();
    assert!(!batch.used_reset_fallback);
    apply_timeline_diffs_to_items(&mut desktop, &batch.display_diffs);
    assert!(desktop == state.display_items());
    assert_eq!(desktop.len(), canonical.len());
    let published = batch
        .display_diffs
        .iter()
        .map(|diff| match diff {
            TimelineDiff::Remove { index } => ("remove", *index),
            TimelineDiff::Insert { index, .. } => ("insert", *index),
            TimelineDiff::Set { index, .. } => ("set", *index),
            _ => ("other", 0),
        })
        .collect();
    (copied, published)
}

/// The rows between two distant changes are neither copied nor published.
#[test]
fn distant_changes_in_one_batch_do_not_copy_the_rows_between_them() {
    for history in [1_000, 10_000] {
        let last = history - 1;
        let far = history - 6;
        // Exact endpoints: removing the last then first row (e.g. 9,999 then 0
        // at 10,000 rows) keeps every interior row without copying it.
        assert_eq!(
            copied_by_batch(
                history,
                &[
                    TimelineDiff::Remove { index: last },
                    TimelineDiff::Remove { index: 0 },
                ],
            ),
            (0, vec![("remove", last), ("remove", 0)]),
        );
        assert_eq!(
            copied_by_batch(
                history,
                &[
                    TimelineDiff::Remove { index: far },
                    TimelineDiff::Remove { index: 5 },
                ],
            ),
            (0, vec![("remove", far), ("remove", 5)]),
        );
        // The same length before and after: every row between them shifts.
        assert_eq!(
            copied_by_batch(
                history,
                &[
                    TimelineDiff::Remove { index: 5 },
                    TimelineDiff::PushBack {
                        item: row(history, "a"),
                    },
                ],
            ),
            (4, vec![("remove", 5), ("insert", last)]),
        );
        assert_eq!(
            copied_by_batch(
                history,
                &[
                    TimelineDiff::Remove { index: 5 },
                    TimelineDiff::Set {
                        index: far,
                        item: row(far + 1, "b"),
                    },
                ],
            ),
            (4, vec![("remove", 5), ("set", far)]),
        );
    }
}

/// Any mix of moved, removed, added and edited rows is published as an
/// incremental program that validates; none falls back to a Reset.
#[test]
fn scattered_moves_and_edits_never_fall_back_to_a_reset() {
    let mut seed = 2703_u64;
    let mut next = move |bound: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % bound
    };
    let item = |id: usize, body: &str| {
        timeline_item(&format!("$row-{id}:test"), Some(body), "@a:test", false)
    };
    for round in 0..3_000 {
        let before = (0..next(16)).map(|id| item(id, "a")).collect::<Vec<_>>();
        let mut after = before.clone();
        for change in 0..next(6) {
            let at = next(after.len() + 1);
            match next(4) {
                0 => after.insert(at, item(100 + change, "a")),
                1 if at < after.len() => after[at].body = Some("b".to_owned()),
                2 if at < after.len() => drop(after.remove(at)),
                3 if at < after.len() => {
                    let moved = after.remove(at);
                    after.insert(next(after.len() + 1), moved);
                }
                _ => {}
            }
        }
        let expected = after.iter().collect::<Vec<_>>();
        let (diffs, reset) = finalize_display_projection_diffs(&before, &expected, false);
        assert!(!reset, "round {round}: {diffs:?}");
        let mut desktop = before;
        apply_timeline_diffs_to_items(&mut desktop, &diffs);
        assert_eq!(desktop, after, "round {round}: {diffs:?}");
    }
}

/// A row kept from the previous display must be the row a render from nothing
/// builds, whatever the batch and whatever changed in the display-only fields.
#[test]
fn a_display_that_keeps_rows_equals_one_rendered_from_nothing() {
    let mut seed = 2701_u64;
    let mut next = move |bound: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % bound
    };
    for kind in [thread_key().kind, room_key().kind] {
        let mut canonical = Vec::new();
        let mut state = DisplayProjectionState::from_canonical_window(&canonical, 0..0);
        let mut fresh_id = 0;
        for _ in 0..1500 {
            let statuses = [(format!("txn-{}", next(6)), TimelineSendState::Sending)];
            let avatar = ["mxc://test/a", "mxc://test/b"][next(2)];
            let context = DisplayProjectionContext::for_timeline(
                &kind,
                &TimelineViewportObservation::default(),
            )
            .with_send_states(&statuses.into_iter().collect())
            .with_own_avatar(Some("@me:test"), (next(3) > 0).then_some(avatar));
            let diffs = (0..next(4))
                .map(|_| {
                    fresh_id += 1;
                    // A small id space also moves and duplicates identities.
                    let id = format!(
                        "$row-{}:test",
                        if next(8) == 0 { next(9) } else { fresh_id }
                    );
                    let sender = ["@me:test", "@a:test"][next(2)];
                    let mut item = if next(3) == 0 {
                        let file = TimelineMediaKind::File;
                        let mut item = timeline_media_item(&id, sender, None, 1, "notes.md", file);
                        let media = item.media.as_mut().expect("media");
                        media.mimetype = Some("text/markdown".to_owned());
                        item.thread_root = Some("$root:test".to_owned());
                        item
                    } else {
                        timeline_item(&id, Some("body"), sender, next(5) == 0)
                    };
                    if next(6) == 0 {
                        item.id = koushi_protocol::event::TimelineItemId::Transaction {
                            transaction_id: format!("txn-{fresh_id}"),
                        };
                    }
                    let index = next(canonical.len() + 1);
                    match next(14) {
                        0 | 1 => TimelineDiff::PushFront { item },
                        2..=5 => TimelineDiff::PushBack { item },
                        6 | 7 => TimelineDiff::Insert { index, item },
                        8..=10 => TimelineDiff::Set { index, item },
                        11 | 12 => TimelineDiff::Remove { index },
                        _ if next(6) == 0 => TimelineDiff::Reset { items: vec![item] },
                        _ => TimelineDiff::PushBack { item },
                    }
                })
                .collect::<Vec<_>>();
            let mut desktop = state.display_items().to_vec();
            let batch = project_sdk_batch(&mut canonical, &mut state, &diffs, &context);
            apply_timeline_diffs_to_items(&mut desktop, &batch.display_diffs);
            assert_eq!(desktop, state.display_items(), "{diffs:?}");
            let mut from_nothing = state.clone();
            from_nothing.display_items.clear();
            from_nothing.render_display_items(&context, false);
            assert_eq!(
                state.display_items(),
                from_nothing.display_items(),
                "{diffs:?}"
            );
        }
    }
}
