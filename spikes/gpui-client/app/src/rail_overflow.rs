//! Which spaces with unread messages lie out of sight in the scrolling rail,
//! and where to scroll to reach one. Only positions are measured here; the
//! counts are Core's. The same arithmetic as `workspaceRailOverflow.ts`.

/// Sub-pixel slack: offsets and boxes may be fractional.
const SLACK: f32 = 1.;

/// A space's box in the rail's content, and what Core says about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub top: f32,
    pub bottom: f32,
    pub unread: u64,
    pub highlight: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub scroll_top: f32,
    pub height: f32,
    pub content_height: f32,
}

/// What waits on one side of the visible part.
#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub count: u64,
    pub mention: bool,
    /// The space with news that is closest to the visible part.
    pub nearest: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overflow {
    pub above: Option<Edge>,
    pub below: Option<Edge>,
}

fn news(item: &Item) -> u64 {
    // Core counts a mention as unread, but a mention alone still shows.
    item.unread.max(item.highlight)
}

/// `inset` is the height of the marker at an edge that overflows: a space
/// under it counts as out of sight. A space cut by an edge does too.
pub fn summarize(items: &[Item], view: Viewport, inset: f32) -> Overflow {
    let hidden_above = view.scroll_top > SLACK;
    let hidden_below = view.scroll_top + view.height < view.content_height - SLACK;
    let top = view.scroll_top + if hidden_above { inset } else { 0. };
    let bottom = view.scroll_top + view.height - if hidden_below { inset } else { 0. };
    let (mut above, mut below) = (Vec::new(), Vec::new());
    for item in items.iter().filter(|item| news(item) > 0) {
        if item.top < top - SLACK {
            above.push(item);
        } else if item.bottom > bottom + SLACK {
            below.push(item);
        }
    }
    // Items come in rail order: the nearest above is the last, below the first.
    let edge = |items: &[&Item], nearest: Option<&&Item>| {
        Some(Edge {
            count: items.iter().map(|item| news(item)).sum(),
            mention: items.iter().any(|item| item.highlight > 0),
            nearest: nearest?.id.clone(),
        })
    };
    Overflow {
        above: edge(&above, above.last()),
        below: edge(&below, below.first()),
    }
}

/// The scroll position that shows `item` whole with the least movement and
/// `inset` clear of the edge, or none when it needs no scrolling.
pub fn scroll_to(item: &Item, view: Viewport, inset: f32) -> Option<f32> {
    let max = (view.content_height - view.height).max(0.);
    let target = if item.top < view.scroll_top + inset - SLACK {
        item.top - inset
    } else if item.bottom > view.scroll_top + view.height - inset + SLACK {
        item.bottom + inset - view.height
    } else {
        return None;
    };
    let target = target.clamp(0., max);
    ((target - view.scroll_top).abs() > SLACK).then_some(target)
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    fn item(n: usize, unread: u64, highlight: u64) -> Item {
        Item {
            id: format!("space {n}"),
            top: n as f32 * 54.,
            bottom: n as f32 * 54. + 44.,
            unread,
            highlight,
        }
    }

    fn view(scroll_top: f32) -> Viewport {
        // Ten spaces in a rail that shows four.
        Viewport {
            scroll_top,
            height: 216.,
            content_height: 540.,
        }
    }

    #[test]
    fn what_waits_on_each_side_is_added_up() {
        let items: Vec<_> = [
            (0, 0),
            (3, 0),
            (0, 2),
            (0, 0),
            (0, 0),
            (0, 0),
            (5, 1),
            (7, 0),
        ]
        .iter()
        .enumerate()
        .map(|(n, (unread, highlight))| item(n, *unread, *highlight))
        .collect();
        let overflow = summarize(&items, view(162.), 20.);
        let above = overflow.above.unwrap();
        assert_eq!((above.count, above.mention), (5, true));
        assert_eq!(above.nearest, "space 2");
        let below = overflow.below.unwrap();
        assert_eq!((below.count, below.mention), (12, true));
        assert_eq!(below.nearest, "space 6");
    }

    #[test]
    fn nothing_is_said_when_all_is_in_sight() {
        let items = [item(0, 4, 0), item(1, 0, 0)];
        let all = Viewport {
            scroll_top: 0.,
            height: 400.,
            content_height: 400.,
        };
        assert_eq!(summarize(&items, all, 20.), Overflow::default());
        // News in sight says nothing.
        let overflow = summarize(&[item(1, 2, 0), item(5, 0, 0)], view(0.), 20.);
        assert_eq!(overflow.above, None);
        assert_eq!(overflow.below, None);
        let overflow = summarize(&[item(5, 3, 0)], view(0.), 20.);
        assert_eq!(overflow.below.unwrap().count, 3);
    }

    #[test]
    fn a_space_under_the_marker_counts_as_out_of_sight() {
        // Its box ends 10 below the edge's marker line, which is 20 high.
        let near = Item {
            top: 150.,
            bottom: 200.,
            ..item(0, 1, 0)
        };
        assert!(
            summarize(std::slice::from_ref(&near), view(0.), 20.)
                .below
                .is_some()
        );
        assert!(summarize(&[near], view(0.), 0.).below.is_none());
    }

    #[test]
    fn scrolling_to_a_space_moves_as_little_as_it_can() {
        let target = item(8, 1, 0);
        // Below: its bottom edge, 20 clear of the viewport's.
        assert_eq!(scroll_to(&target, view(0.), 20.), Some(280.));
        let behind = item(0, 1, 0);
        assert_eq!(scroll_to(&behind, view(162.), 20.), Some(0.));
        assert_eq!(scroll_to(&item(2, 1, 0), view(54.), 20.), None);
    }
}
