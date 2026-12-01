//! Space rail order: each Space's `m.space_order` room account data (MSC3230),
//! the order Element Web and Element X use for top-level Spaces.
//!
//! The rail sorts Spaces with an order first, ascending by the order string
//! and then by room ID, followed by Spaces without one in room-ID order. A
//! drag-reorder is planned here as the fewest `order` writes that make that
//! sort produce the requested sequence. See the state-machine canon,
//! "Space rail order".

use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};

use serde::{Deserialize, Serialize};

use crate::state::SpaceSummary;

/// MSC3230: an `order` is at most 50 characters.
pub const SPACE_ORDER_MAX_LEN: usize = 50;

/// MSC3230: an `order` uses printable ASCII, `0x20..=0x7E`.
const FIRST_CHAR: u8 = 0x20;
const LAST_CHAR: u8 = 0x7E;
/// The number of digits, one per allowed character.
const BASE: u8 = LAST_CHAR - FIRST_CHAR + 1;

/// One planned `m.space_order` write.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SpaceOrderWrite {
    pub space_id: String,
    pub order: String,
}

/// A written order shown before sync confirms it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SpaceOrderEcho {
    /// The order this echo shows.
    pub order: String,
    /// The synced order the first in-flight write replaced. A room-list update
    /// carrying any other order ends the echo.
    pub replaced: Option<String>,
}

/// Element's top-level Space comparison (`compare_top_level_space_rooms` in
/// matrix-sdk-ui, `sortRootSpaces` in Element Web).
pub fn compare_space_order(
    a_space_id: &str,
    a_order: Option<&str>,
    b_space_id: &str,
    b_order: Option<&str>,
) -> Ordering {
    match (a_order, b_order) {
        (Some(a_order), Some(b_order)) => a_order.cmp(b_order).then(a_space_id.cmp(b_space_id)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => a_space_id.cmp(b_space_id),
    }
}

pub fn sort_spaces_by_order(spaces: &mut [SpaceSummary]) {
    spaces.sort_by(|a, b| {
        compare_space_order(
            &a.space_id,
            a.order.as_deref(),
            &b.space_id,
            b.order.as_deref(),
        )
    });
}

/// Plans the `order` writes that make [`sort_spaces_by_order`] produce
/// `requested`. Returns `None` unless `requested` is a permutation of
/// `spaces`; an empty plan means the order already holds.
pub fn plan_space_order_writes(
    spaces: &[SpaceSummary],
    requested: &[String],
) -> Option<Vec<SpaceOrderWrite>> {
    let current = spaces
        .iter()
        .map(|space| (space.space_id.as_str(), space.order.as_deref()))
        .collect::<BTreeMap<_, _>>();
    let mut seen = BTreeSet::new();
    if requested.len() != spaces.len() || current.len() != spaces.len() {
        return None;
    }
    let mut entries = Vec::with_capacity(requested.len());
    for space_id in requested {
        let order = *current.get(space_id.as_str())?;
        if !seen.insert(space_id.as_str()) {
            return None;
        }
        entries.push((space_id.as_str(), order.and_then(order_digits)));
    }

    // A trailing run of order-less Spaces already in room-ID order sorts last
    // by itself and needs no write. A present but invalid order still sorts
    // as an order, so it ends the run (and is rewritten).
    let mut tail = entries.len();
    while tail > 0 {
        let (space_id, _) = &entries[tail - 1];
        let has_order = current.get(space_id).copied().flatten().is_some();
        let ascends = entries
            .get(tail)
            .is_none_or(|(next_space_id, _)| space_id < next_space_id);
        if has_order || !ascends {
            break;
        }
        tail -= 1;
    }
    let head = &entries[..tail];

    let new_orders = keep_ascending_and_fill(head).unwrap_or_else(|| {
        keys_between(&[], None, head.len())
            .expect("an unbounded range always fits a short key per Space")
    });

    Some(
        head.iter()
            .zip(new_orders)
            .filter(|((_, order), new_order)| order.as_ref() != Some(new_order))
            .map(|((space_id, _), new_order)| SpaceOrderWrite {
                space_id: (*space_id).to_owned(),
                order: digits_to_order(&new_order),
            })
            .collect(),
    )
}

/// Keeps the longest strictly ascending run of existing orders and fills the
/// gaps between kept neighbours. `None` when a gap cannot fit its Spaces.
fn keep_ascending_and_fill(head: &[(&str, Option<Vec<u8>>)]) -> Option<Vec<Vec<u8>>> {
    let kept = longest_ascending_orders(head);
    let mut result = vec![Vec::new(); head.len()];
    let mut lower: Vec<u8> = Vec::new();
    let mut gap_start = 0;
    for index in kept.iter().copied().chain([head.len()]) {
        let upper = head.get(index).and_then(|(_, order)| order.as_deref());
        let keys = keys_between(&lower, upper, index - gap_start)?;
        result[gap_start..index].clone_from_slice(&keys);
        if let Some(upper) = upper {
            result[index] = upper.to_vec();
            lower = upper.to_vec();
        }
        gap_start = index + 1;
    }
    Some(result)
}

/// Indices of the longest strictly ascending subsequence of present orders,
/// preferring earlier indices on ties so the plan is deterministic.
fn longest_ascending_orders(head: &[(&str, Option<Vec<u8>>)]) -> Vec<usize> {
    let mut length = vec![0_usize; head.len()];
    let mut previous = vec![None; head.len()];
    for index in 0..head.len() {
        let Some(order) = &head[index].1 else {
            continue;
        };
        length[index] = 1;
        for earlier in 0..index {
            if let Some(earlier_order) = &head[earlier].1
                && earlier_order < order
                && length[earlier] + 1 > length[index]
            {
                length[index] = length[earlier] + 1;
                previous[index] = Some(earlier);
            }
        }
    }
    let Some(mut cursor) = (0..head.len())
        .filter(|index| length[*index] > 0)
        .max_by(|a, b| length[*a].cmp(&length[*b]).then(b.cmp(a)))
    else {
        return Vec::new();
    };
    let mut kept = vec![cursor];
    while let Some(earlier) = previous[cursor] {
        kept.push(earlier);
        cursor = earlier;
    }
    kept.reverse();
    kept
}

/// `count` keys strictly between `lower` and `upper` (`None`: unbounded),
/// ascending. `None` when they do not fit within [`SPACE_ORDER_MAX_LEN`].
fn keys_between(lower: &[u8], upper: Option<&[u8]>, count: usize) -> Option<Vec<Vec<u8>>> {
    if count == 0 {
        return Some(Vec::new());
    }
    let middle = midpoint(lower, upper)?;
    if middle.len() > SPACE_ORDER_MAX_LEN {
        return None;
    }
    let before = count / 2;
    let mut keys = keys_between(lower, Some(&middle), before)?;
    let after = keys_between(&middle, upper, count - before - 1)?;
    keys.push(middle);
    keys.extend(after);
    Some(keys)
}

/// A key strictly between `lower` and `upper` in string order, never ending
/// in the lowest digit (so a later key can always fit below it).
fn midpoint(lower: &[u8], upper: Option<&[u8]>) -> Option<Vec<u8>> {
    if let Some(upper) = upper {
        let mut shared = 0;
        while shared < upper.len() && lower.get(shared).copied().unwrap_or(0) == upper[shared] {
            shared += 1;
        }
        if shared == upper.len() {
            // `upper` is `lower` or `lower` followed by lowest digits: no
            // string lies between them.
            return None;
        }
        if shared > 0 {
            let rest = midpoint(
                lower.get(shared..).unwrap_or_default(),
                Some(&upper[shared..]),
            )?;
            return Some([&upper[..shared], &rest].concat());
        }
    }
    let low = lower.first().copied().unwrap_or(0);
    let high = upper.map_or(BASE, |upper| upper[0]);
    if high <= low {
        return None;
    }
    if high - low > 1 {
        return Some(vec![low + (high - low) / 2]);
    }
    if let Some(upper) = upper
        && upper.len() > 1
    {
        return Some(vec![upper[0]]);
    }
    let rest = midpoint(lower.get(1..).unwrap_or_default(), None)?;
    Some([&[low][..], &rest].concat())
}

/// An order's digits, or `None` when it is not a valid MSC3230 order.
fn order_digits(order: &str) -> Option<Vec<u8>> {
    if order.len() > SPACE_ORDER_MAX_LEN {
        return None;
    }
    order
        .bytes()
        .map(|byte| {
            (FIRST_CHAR..=LAST_CHAR)
                .contains(&byte)
                .then(|| byte - FIRST_CHAR)
        })
        .collect()
}

fn digits_to_order(digits: &[u8]) -> String {
    digits
        .iter()
        .map(|digit| char::from(digit + FIRST_CHAR))
        .collect()
}

/// Applies in-flight echoes to a fresh room-list projection, ending each echo
/// whose Space now carries an order other than the one it replaced.
pub(crate) fn reconcile_space_order_echoes(
    echoes: &mut BTreeMap<String, SpaceOrderEcho>,
    spaces: &mut [SpaceSummary],
) {
    for space in spaces {
        let Some(echo) = echoes.get(&space.space_id) else {
            continue;
        };
        if space.order == echo.replaced {
            space.order = Some(echo.order.clone());
        } else {
            echoes.remove(&space.space_id);
        }
    }
}

#[cfg(test)]
#[path = "space_order_tests.rs"]
mod tests;
