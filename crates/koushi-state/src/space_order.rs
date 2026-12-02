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

/// Written orders shown before sync confirms them.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SpaceOrderEcho {
    /// The newest order written for this Space: what the rail shows.
    pub order: String,
    /// Earlier writes still in flight, oldest first. Sync carrying one of them
    /// is this client's own earlier write landing, not a change elsewhere.
    pub earlier: Vec<String>,
    /// The order sync last carried for this Space.
    pub synced: Option<String>,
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

/// Shows `writes` as echoes and re-sorts. Returns whether any Space changed.
pub(crate) fn apply_space_order_writes(
    echoes: &mut BTreeMap<String, SpaceOrderEcho>,
    spaces: &mut [SpaceSummary],
    writes: &[SpaceOrderWrite],
) -> bool {
    let mut changed = false;
    for write in writes {
        let Some(space) = spaces
            .iter_mut()
            .find(|space| space.space_id == write.space_id)
        else {
            continue;
        };
        match echoes.get_mut(&write.space_id) {
            Some(echo) => {
                let previous = std::mem::replace(&mut echo.order, write.order.clone());
                echo.earlier.push(previous);
            }
            None => {
                // No echo yet, so the Space shows what sync last carried.
                echoes.insert(
                    write.space_id.clone(),
                    SpaceOrderEcho {
                        order: write.order.clone(),
                        earlier: Vec::new(),
                        synced: space.order.clone(),
                    },
                );
            }
        }
        space.order = Some(write.order.clone());
        changed = true;
    }
    if changed {
        sort_spaces_by_order(spaces);
    }
    changed
}

/// One write failed. When it is the newest write for its Space, the echo ends
/// and the Space shows what sync last carried. Returns whether any Space
/// changed.
pub(crate) fn fail_space_order_write(
    echoes: &mut BTreeMap<String, SpaceOrderEcho>,
    spaces: &mut [SpaceSummary],
    space_id: &str,
    order: &str,
) -> bool {
    let Some(echo) = echoes.get_mut(space_id) else {
        return false;
    };
    if echo.order != order {
        echo.earlier.retain(|earlier| earlier != order);
        return false;
    }
    let echo = echoes.remove(space_id).expect("echo found above");
    if let Some(space) = spaces.iter_mut().find(|space| space.space_id == space_id) {
        space.order = echo.synced;
    }
    sort_spaces_by_order(spaces);
    true
}

/// Applies in-flight echoes to a fresh room-list projection. An echo ends when
/// sync carries its newest order, or an order this client did not write
/// (another client changed it). An authoritative projection also drops echoes
/// for Spaces it no longer lists.
pub(crate) fn reconcile_space_order_echoes(
    echoes: &mut BTreeMap<String, SpaceOrderEcho>,
    spaces: &mut [SpaceSummary],
    authoritative: bool,
) {
    for space in spaces.iter_mut() {
        let Some(echo) = echoes.get_mut(&space.space_id) else {
            continue;
        };
        let synced = space.order.take();
        if synced.as_deref() == Some(echo.order.as_str()) {
            space.order = synced;
            echoes.remove(&space.space_id);
            continue;
        }
        let own_earlier = synced
            .as_ref()
            .and_then(|synced| echo.earlier.iter().position(|earlier| earlier == synced));
        if let Some(position) = own_earlier {
            echo.earlier.drain(..=position);
            echo.synced = synced;
        } else if synced != echo.synced {
            space.order = synced;
            echoes.remove(&space.space_id);
            continue;
        }
        space.order = Some(echo.order.clone());
    }
    if authoritative {
        echoes.retain(|space_id, _| spaces.iter().any(|space| &space.space_id == space_id));
    }
}

/// The writes that carry a pre-`m.space_order` local Koushi order into the
/// account once: only while no listed Space has an order yet, so an order set
/// in Element (or already seeded from another device) always wins. Spaces the
/// old order never saw follow it in room-ID order.
pub(crate) fn legacy_space_order_writes(
    spaces: &[SpaceSummary],
    legacy_order: &[String],
) -> Vec<SpaceOrderWrite> {
    if spaces.iter().any(|space| space.order.is_some()) {
        return Vec::new();
    }
    let position = legacy_order
        .iter()
        .enumerate()
        .map(|(position, space_id)| (space_id.as_str(), position))
        .collect::<BTreeMap<_, _>>();
    let mut requested = spaces
        .iter()
        .map(|space| space.space_id.clone())
        .collect::<Vec<_>>();
    requested.sort_by_cached_key(|space_id| {
        (
            position
                .get(space_id.as_str())
                .copied()
                .unwrap_or(usize::MAX),
            space_id.clone(),
        )
    });
    plan_space_order_writes(spaces, &requested).unwrap_or_default()
}

#[cfg(test)]
#[path = "space_order_tests.rs"]
mod tests;
