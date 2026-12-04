use koushi_protocol::event::{TimelineDiff, TimelineItem};

use super::ProjectionMirror;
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
