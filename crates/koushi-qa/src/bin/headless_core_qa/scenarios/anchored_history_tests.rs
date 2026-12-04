use koushi_protocol::event::{TimelineDiff, TimelineItem};

use super::{Observed, PaginationDirection, ProjectionMirror};
use crate::event_wait::projection_timeline_item;

fn row(body: &str) -> TimelineItem {
    let mut item = projection_timeline_item(body, false);
    item.body = Some(body.to_owned());
    item
}

/// The newest row can already be projected when the paginating loop starts
/// (it arrives with `InitialItems` or an earlier page): no later diff names it.
#[test]
fn a_row_delivered_by_initial_items_counts_as_projected() {
    let mut mirror = ProjectionMirror::default();
    mirror.reset_to(&[row("a"), row("newest")]);
    assert!(mirror.contains("newest"));
}

#[test]
fn a_diff_applied_to_the_mirror_projects_its_row() {
    let mut mirror = ProjectionMirror::default();
    mirror.reset_to(&[row("a")]);
    mirror.apply(&TimelineDiff::PushBack {
        item: row("newest"),
    });
    assert!(mirror.contains("newest"));
    mirror.apply(&TimelineDiff::Set {
        index: 1,
        item: row("edited"),
    });
    assert!(!mirror.contains("newest") && mirror.contains("edited"));
    mirror.apply(&TimelineDiff::Remove { index: 0 });
    assert!(!mirror.contains("a"));
    mirror.apply(&TimelineDiff::Truncate { length: 0 });
    assert!(!mirror.contains("edited"));
}

#[test]
fn reset_and_clear_replace_the_projection() {
    let mut mirror = ProjectionMirror::default();
    mirror.apply(&TimelineDiff::Reset {
        items: vec![row("x"), row("y")],
    });
    assert!(mirror.contains("y"));
    mirror.apply(&TimelineDiff::Clear);
    assert!(!mirror.contains("y"));
}

fn observed(direction: PaginationDirection) -> Observed<'static> {
    Observed {
        direction,
        body: "anchor",
        mirror: ProjectionMirror::default(),
        projected: false,
    }
}

#[test]
fn forward_accepts_a_seeded_row() {
    let mut o = observed(PaginationDirection::Forward);
    o.reset_to(&[row("a"), row("anchor")]);
    assert!(o.projected);
}

#[test]
fn forward_accepts_a_reset_holding_the_row() {
    let mut o = observed(PaginationDirection::Forward);
    o.apply_diffs(&[TimelineDiff::Reset {
        items: vec![row("anchor")],
    }]);
    assert!(o.projected);
}

#[test]
fn backward_rejects_a_seeded_row() {
    let mut o = observed(PaginationDirection::Backward);
    o.reset_to(&[row("anchor"), row("b")]);
    assert!(o.mirror.contains("anchor"));
    assert!(!o.projected);
}

#[test]
fn backward_rejects_a_reset_replaying_the_row() {
    let mut o = observed(PaginationDirection::Backward);
    o.apply_diffs(&[TimelineDiff::Reset {
        items: vec![row("anchor")],
    }]);
    assert!(!o.projected);
}

#[test]
fn backward_rejects_a_set_or_push_back_of_the_row() {
    let mut o = observed(PaginationDirection::Backward);
    o.apply_diffs(&[
        TimelineDiff::PushBack { item: row("x") },
        TimelineDiff::Set {
            index: 0,
            item: row("anchor"),
        },
        TimelineDiff::PushBack {
            item: row("anchor"),
        },
    ]);
    assert!(!o.projected);
}

#[test]
fn backward_accepts_a_page_that_adds_the_row() {
    let mut o = observed(PaginationDirection::Backward);
    o.apply_diffs(&[TimelineDiff::PushFront {
        item: row("anchor"),
    }]);
    assert!(o.projected);
    let mut o = observed(PaginationDirection::Backward);
    o.apply_diffs(&[TimelineDiff::Insert {
        index: 0,
        item: row("anchor"),
    }]);
    assert!(o.projected);
}
