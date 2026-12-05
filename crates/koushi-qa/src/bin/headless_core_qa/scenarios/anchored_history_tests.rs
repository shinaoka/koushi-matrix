use koushi_protocol::event::{TimelineDiff, TimelineItem};

use super::{Observed, PaginationDirection, ProjectionMirror, require_unpaginated_premise};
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

/// Forward: the EndReached gate reads the final projection, so a row that was
/// projected and then removed must not count (the flag is not sticky).
fn forward_with_row() -> Observed<'static> {
    let mut o = observed(PaginationDirection::Forward);
    o.reset_to(&[row("a"), row("anchor")]);
    assert!(o.projected);
    o
}

#[test]
fn forward_reset_without_the_row_unprojects_it() {
    let mut o = forward_with_row();
    o.apply_diffs(&[TimelineDiff::Reset {
        items: vec![row("a")],
    }]);
    assert!(!o.projected);
}

#[test]
fn forward_remove_of_the_row_unprojects_it() {
    let mut o = forward_with_row();
    o.apply_diffs(&[TimelineDiff::Remove { index: 1 }]);
    assert!(!o.projected);
}

#[test]
fn forward_truncate_past_the_row_unprojects_it() {
    let mut o = forward_with_row();
    o.apply_diffs(&[TimelineDiff::Truncate { length: 1 }]);
    assert!(!o.projected);
}

#[test]
fn forward_row_removed_then_re_added_is_projected_again() {
    let mut o = forward_with_row();
    o.apply_diffs(&[TimelineDiff::Remove { index: 1 }]);
    o.apply_diffs(&[TimelineDiff::PushBack {
        item: row("anchor"),
    }]);
    assert!(o.projected);
}

/// Backward: a page's add stays proof; removals never invent or revoke the
/// diff-add rule, and a removal alone does not project anything.
#[test]
fn backward_removals_never_project_the_row() {
    let mut o = observed(PaginationDirection::Backward);
    o.reset_to(&[row("anchor"), row("b")]);
    o.apply_diffs(&[
        TimelineDiff::Remove { index: 1 },
        TimelineDiff::Truncate { length: 0 },
        TimelineDiff::Reset {
            items: vec![row("anchor")],
        },
    ]);
    assert!(!o.projected);
}

#[test]
fn backward_add_then_remove_keeps_the_page_proof() {
    let mut o = observed(PaginationDirection::Backward);
    o.apply_diffs(&[TimelineDiff::PushFront {
        item: row("anchor"),
    }]);
    o.apply_diffs(&[TimelineDiff::Remove { index: 0 }]);
    assert!(o.projected);
}

/// #2043: a jump into a gap-free run of the room cache opens on the whole run.
/// A view that already holds the target before any page measures nothing, in
/// either direction, so the stage refuses it instead of passing or blaming
/// pagination.
#[test]
fn a_view_opened_with_its_target_fails_the_premise() {
    let mut initial = ProjectionMirror::default();
    initial.reset_to(&[row("created the room"), row("oldest"), row("anchor")]);
    for label in ["forward", "backward"] {
        let error = require_unpaginated_premise(label, &initial, "oldest").unwrap_err();
        assert!(error.contains("premise"), "{error}");
    }
}

#[test]
fn a_view_opened_without_its_target_meets_the_premise() {
    let mut initial = ProjectionMirror::default();
    initial.reset_to(&[row("anchor"), row("newer")]);
    assert!(require_unpaginated_premise("backward", &initial, "oldest").is_ok());
    assert!(require_unpaginated_premise("forward", &initial, "newest").is_ok());
}
