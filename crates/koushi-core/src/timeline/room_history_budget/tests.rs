use koushi_protocol::ids::{AccountKey, TimelineKey};

use super::{RoomHistoryBudget, recency};

fn key(account: &str, room: &str) -> TimelineKey {
    TimelineKey::room(
        AccountKey(format!("@{account}:example.invalid")),
        format!("!{room}:example.invalid"),
    )
}

fn rooms(budget: &RoomHistoryBudget, account: &str) -> Vec<String> {
    budget
        .retained_rooms(&AccountKey(format!("@{account}:example.invalid")))
        .into_iter()
        .map(|room| {
            room.trim_start_matches('!')
                .split(':')
                .next()
                .unwrap()
                .to_owned()
        })
        .collect()
}

fn inactive(budget: &RoomHistoryBudget) -> Vec<String> {
    budget
        .inactive_keys()
        .into_iter()
        .map(|key| {
            key.room_id()
                .trim_start_matches('!')
                .split(':')
                .next()
                .unwrap()
                .to_owned()
        })
        .collect()
}

#[test]
fn capacity_two_keeps_the_two_most_recently_departed_rooms() {
    let budget = RoomHistoryBudget::new(2);
    for room in ["a", "b", "a", "c", "d"] {
        budget.admit_foreground(&key("alice", room));
    }
    // D is displayed and counted apart; A and C are the reusable rooms.
    assert_eq!(inactive(&budget), ["c", "a"]);
    assert_eq!(rooms(&budget, "alice"), ["a", "c", "d"]);
    let diagnostics = budget.diagnostics();
    assert_eq!(diagnostics.inactive_retained, 2);
    assert!(diagnostics.foreground);
    assert_eq!(diagnostics.evictions, 1, "B was evicted");
    // A was still retained when reopened: one hit, four misses.
    assert_eq!((diagnostics.hits, diagnostics.misses), (1, 4));
    // Nothing but a committed open admits: B gets no API to refresh itself,
    // and its absence from the retained set is what the SDK releases.
    assert!(!recency(&budget).contains_key(&key("alice", "b")));
}

#[test]
fn reopening_the_displayed_room_coalesces() {
    let budget = RoomHistoryBudget::new(2);
    budget.admit_foreground(&key("alice", "a"));
    budget.admit_foreground(&key("alice", "a"));
    budget.admit_foreground(&key("alice", "a"));
    let diagnostics = budget.diagnostics();
    assert_eq!(diagnostics.admissions, 1);
    assert_eq!(diagnostics.inactive_retained, 0);
}

#[test]
fn capacity_zero_keeps_only_the_displayed_room() {
    let budget = RoomHistoryBudget::new(0);
    budget.admit_foreground(&key("alice", "a"));
    budget.admit_foreground(&key("alice", "b"));
    assert!(inactive(&budget).is_empty());
    assert_eq!(rooms(&budget, "alice"), ["b"]);
    budget.clear_foreground(&AccountKey("@alice:example.invalid".to_owned()));
    assert!(rooms(&budget, "alice").is_empty());
    assert_eq!(budget.diagnostics().evictions, 2);
}

#[test]
fn capacity_one_keeps_the_previous_room_only() {
    let budget = RoomHistoryBudget::new(1);
    for room in ["a", "b", "c"] {
        budget.admit_foreground(&key("alice", room));
    }
    assert_eq!(inactive(&budget), ["b"]);
}

#[test]
fn default_capacity_is_twenty_and_more_visits_stay_bounded() {
    let budget = RoomHistoryBudget::default();
    assert_eq!(budget.capacity(), 20);
    for cycle in 0..3 {
        for index in 0..45 {
            budget.admit_foreground(&key("alice", &format!("r{index}")));
        }
        let diagnostics = budget.diagnostics();
        assert_eq!(diagnostics.inactive_retained, 20, "cycle {cycle}");
    }
    // The 20 most recently departed rooms, most recent first.
    let expected: Vec<String> = (24..44).rev().map(|index| format!("r{index}")).collect();
    assert_eq!(inactive(&budget), expected);
}

#[test]
fn lowering_evicts_now_and_raising_never_restores() {
    let budget = RoomHistoryBudget::new(5);
    for room in ["a", "b", "c", "d", "e", "f"] {
        budget.admit_foreground(&key("alice", room));
    }
    assert_eq!(inactive(&budget), ["e", "d", "c", "b", "a"]);
    let mut revision = budget.subscribe();
    revision.borrow_and_update();
    budget.set_capacity(2);
    assert!(
        revision.has_changed().unwrap(),
        "a reduction is published now"
    );
    assert_eq!(inactive(&budget), ["e", "d"]);
    budget.set_capacity(10);
    assert_eq!(inactive(&budget), ["e", "d"], "no eager restore");
    budget.set_capacity(10_000);
    assert_eq!(budget.capacity(), 200, "the range is enforced in Rust");
}

#[test]
fn reducing_capacity_keeps_the_displayed_room_and_evicts_only_inactive_rooms() {
    let budget = RoomHistoryBudget::new(5);
    let account = AccountKey("@alice:example.invalid".to_owned());
    for room in ["a", "b", "c", "d", "e"] {
        budget.admit_foreground(&key("alice", room));
    }
    assert_eq!(inactive(&budget), ["d", "c", "b", "a"]);
    assert!(budget.is_foreground(&key("alice", "e")));

    budget.set_capacity(0);

    // The displayed room is outside the inactive budget, so a reduction to
    // zero evicts only the inactive rooms and keeps the open room retained.
    assert!(budget.is_foreground(&key("alice", "e")));
    assert!(inactive(&budget).is_empty());
    assert_eq!(
        rooms(&budget, "alice"),
        ["e"],
        "only the displayed room stays retained"
    );
    assert_eq!(budget.retained_rooms(&account).len(), 1);
    assert_eq!(budget.diagnostics().evictions, 4);
}

#[test]
fn accounts_share_one_budget_without_mixing_overlapping_room_ids() {
    let budget = RoomHistoryBudget::new(2);
    budget.admit_foreground(&key("alice", "shared"));
    budget.admit_foreground(&key("bob", "shared"));
    budget.admit_foreground(&key("bob", "other"));
    // alice/shared and bob/shared are distinct entries of one budget.
    assert_eq!(rooms(&budget, "alice"), ["shared"]);
    assert_eq!(rooms(&budget, "bob"), ["other", "shared"]);
    budget.admit_foreground(&key("alice", "third"));
    // Two inactive total, independent of account count: alice/shared evicted.
    assert_eq!(rooms(&budget, "alice"), ["third"]);
    assert_eq!(budget.diagnostics().inactive_retained, 2);

    budget.forget_account(&AccountKey("@bob:example.invalid".to_owned()));
    assert!(rooms(&budget, "bob").is_empty());
    assert_eq!(rooms(&budget, "alice"), ["third"]);
}

#[test]
fn leaving_a_room_forgets_it() {
    let budget = RoomHistoryBudget::new(3);
    for room in ["a", "b", "c"] {
        budget.admit_foreground(&key("alice", room));
    }
    budget.forget_room(&key("alice", "a"));
    budget.forget_room(&key("alice", "c"));
    assert_eq!(inactive(&budget), ["b"]);
    assert!(!budget.diagnostics().foreground);
}

/// A replaced session's manager can drop after its successor bound the same
/// account: that late teardown must not wipe the successor's entries.
#[test]
fn a_replaced_binding_teardown_leaves_the_successor_entries() {
    let budget = RoomHistoryBudget::new(2);
    let account = AccountKey("@a:example.invalid".to_owned());
    let old = budget.claim_account(&account);
    budget.admit_foreground(&key("a", "one"));
    let new = budget.claim_account(&account);
    budget.admit_foreground(&key("a", "two"));
    assert!(!budget.forget_account_owned(&account, old));
    assert_eq!(rooms(&budget, "a"), ["one", "two"]);
    assert!(budget.forget_account_owned(&account, new));
    assert!(rooms(&budget, "a").is_empty());
    assert!(!budget.is_foreground(&key("a", "two")));
}

/// An old binding and its successor on the same account; the successor has
/// admitted `one`, `two` and then `three` (foreground), so `two` and `one`
/// are retained inactive.
fn replaced_binding_with_successor_rooms() -> (
    RoomHistoryBudget,
    super::AccountRoomHistory,
    super::AccountRoomHistory,
) {
    let budget = RoomHistoryBudget::new(3);
    let account = AccountKey("@a:example.invalid".to_owned());
    let mut old = super::AccountRoomHistory::new(budget.clone());
    old.bind_account_for_testing(account.clone());
    let mut successor = super::AccountRoomHistory::new(budget.clone());
    successor.bind_account_for_testing(account);
    for room in ["one", "two", "three"] {
        assert!(successor.admit_foreground(&key("a", room)).is_some());
    }
    (budget, old, successor)
}

fn assert_successor_untouched(budget: &RoomHistoryBudget) {
    assert!(budget.is_foreground(&key("a", "three")));
    assert_eq!(inactive(budget), ["two", "one"]);
    assert_eq!(rooms(budget, "a"), ["one", "three", "two"]);
    assert_eq!(budget.diagnostics().admissions, 3);
}

/// A replaced binding's late room selection must not admit a room into the
/// account its successor owns.
#[test]
fn a_replaced_binding_cannot_admit_a_late_selection() {
    let (budget, old, _successor) = replaced_binding_with_successor_rooms();
    assert_eq!(old.admit_foreground(&key("a", "late")), None);
    assert_eq!(old.admit_foreground(&key("a", "one")), None);
    assert_successor_untouched(&budget);
}

/// A replaced binding must not clear its successor's foreground.
#[test]
fn a_replaced_binding_cannot_clear_the_successor_foreground() {
    let (budget, old, _successor) = replaced_binding_with_successor_rooms();
    assert!(!old.clear_foreground());
    assert_successor_untouched(&budget);
}

/// A replaced binding's late leave must not remove the successor's retained
/// or displayed room.
#[test]
fn a_replaced_binding_cannot_forget_a_successor_room_on_a_late_leave() {
    let (budget, old, successor) = replaced_binding_with_successor_rooms();
    assert!(!old.forget_room("!two:example.invalid"));
    assert!(!old.forget_room("!three:example.invalid"));
    assert_successor_untouched(&budget);
    // The owning binding still can.
    assert!(successor.forget_room("!two:example.invalid"));
    assert_eq!(inactive(&budget), ["one"]);
}
