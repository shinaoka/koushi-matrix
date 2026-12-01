use super::*;

fn space(space_id: &str, order: Option<&str>) -> SpaceSummary {
    SpaceSummary {
        space_id: space_id.to_owned(),
        raw_name: None,
        display_name: space_id.to_owned(),
        avatar: None,
        join_rule: None,
        topic: None,
        child_room_ids: Vec::new(),
        parent_side_child_room_ids: Vec::new(),
        order: order.map(str::to_owned),
    }
}

fn ids(spaces: &[SpaceSummary]) -> Vec<&str> {
    spaces.iter().map(|space| space.space_id.as_str()).collect()
}

fn apply(spaces: &mut [SpaceSummary], writes: &[SpaceOrderWrite]) {
    for write in writes {
        let space = spaces
            .iter_mut()
            .find(|space| space.space_id == write.space_id)
            .expect("write targets a known Space");
        space.order = Some(write.order.clone());
    }
    sort_spaces_by_order(spaces);
}

/// Plans `requested`, applies the writes, and asserts the sort now yields it
/// with every written order valid under MSC3230.
fn assert_plan_reaches(spaces: &[SpaceSummary], requested: &[&str]) -> Vec<SpaceOrderWrite> {
    let requested = requested
        .iter()
        .map(|id| (*id).to_owned())
        .collect::<Vec<_>>();
    let writes = plan_space_order_writes(spaces, &requested).expect("complete reorder");
    for write in &writes {
        assert!(!write.order.is_empty());
        assert!(write.order.len() <= SPACE_ORDER_MAX_LEN, "{write:?}");
        assert!(
            write
                .order
                .bytes()
                .all(|byte| (0x20..=0x7E).contains(&byte)),
            "{write:?}"
        );
    }
    let mut after = spaces.to_vec();
    apply(&mut after, &writes);
    assert_eq!(ids(&after), requested);
    writes
}

#[test]
fn sort_matches_element_order_then_room_id() {
    let mut spaces = vec![
        space("!d", None),
        space("!c", Some("b")),
        space("!b", None),
        space("!a", Some("b")),
        space("!e", Some("a")),
    ];
    sort_spaces_by_order(&mut spaces);
    assert_eq!(ids(&spaces), ["!e", "!a", "!c", "!b", "!d"]);
}

#[test]
fn plan_rejects_anything_but_a_permutation() {
    let spaces = vec![space("!a", None), space("!b", None)];
    let plan = |requested: &[&str]| {
        plan_space_order_writes(
            &spaces,
            &requested
                .iter()
                .map(|id| (*id).to_owned())
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(plan(&["!a"]), None);
    assert_eq!(plan(&["!a", "!a"]), None);
    assert_eq!(plan(&["!a", "!c"]), None);
    assert_eq!(plan(&["!a", "!b", "!c"]), None);
}

#[test]
fn plan_writes_nothing_when_the_order_already_holds() {
    let spaces = vec![space("!x", Some("m")), space("!a", None), space("!b", None)];
    assert_eq!(
        assert_plan_reaches(&spaces, &["!x", "!a", "!b"]),
        Vec::new()
    );
}

#[test]
fn moving_one_ordered_space_writes_only_that_space() {
    let spaces = vec![
        space("!a", Some("a")),
        space("!b", Some("b")),
        space("!c", Some("c")),
    ];
    let writes = assert_plan_reaches(&spaces, &["!c", "!a", "!b"]);
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].space_id, "!c");
}

#[test]
fn order_less_spaces_ahead_of_the_room_id_tail_get_orders() {
    // The reported case: two Spaces without orders, the user wants the one
    // with the larger room ID first.
    let spaces = vec![space("!s", None), space("!t", None)];
    let writes = assert_plan_reaches(&spaces, &["!t", "!s"]);
    assert_eq!(
        writes
            .iter()
            .map(|write| write.space_id.as_str())
            .collect::<Vec<_>>(),
        ["!t"],
        "!s stays order-less: it is the room-ID tail"
    );
}

#[test]
fn plan_fits_between_adjacent_and_awkward_orders() {
    let cases: &[&[Option<&str>]] = &[
        &[Some("a"), Some("a "), Some("b")],
        &[Some(" "), Some("  "), Some("~")],
        &[Some("~"), Some("~~"), Some("~~~")],
        &[Some("a"), Some("a"), Some("a")],
        &[Some(" !"), None, Some("!")],
        // An invalid order (DEL is outside MSC3230's range) still sorts as an
        // order and is rewritten whenever it must move.
        &[Some("\u{7f}"), None, None],
    ];
    for orders in cases {
        let spaces = orders
            .iter()
            .enumerate()
            .map(|(index, order)| space(&format!("!{index}"), *order))
            .collect::<Vec<_>>();
        let mut sorted = spaces.clone();
        sort_spaces_by_order(&mut sorted);
        let current = ids(&sorted);
        let n = current.len();
        for from in 0..n {
            for to in 0..n {
                let mut requested = current.clone();
                let moved = requested.remove(from);
                requested.insert(to, moved);
                assert_plan_reaches(&sorted, &requested);
            }
        }
    }
}

#[test]
fn plan_falls_back_to_rewriting_when_no_key_fits() {
    // Nothing sorts strictly between "a" and "a " (a prefix followed by the
    // lowest character), so the Space moved between them forces a rewrite.
    let spaces = vec![
        space("!x", Some("a")),
        space("!y", Some("a ")),
        space("!z", Some("b")),
    ];
    assert_plan_reaches(&spaces, &["!x", "!z", "!y"]);
}

#[test]
fn repeated_moves_stay_within_the_length_limit() {
    let mut spaces = (0..12)
        .map(|index| space(&format!("!{index:02}"), None))
        .collect::<Vec<_>>();
    sort_spaces_by_order(&mut spaces);
    // Always drop the last Space between the first two: the worst case for
    // key growth. Every plan must still be valid and reach its order.
    for _ in 0..400 {
        let mut requested = ids(&spaces)
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let moved = requested.pop().expect("non-empty");
        requested.insert(1, moved);
        let requested_refs = requested.iter().map(String::as_str).collect::<Vec<_>>();
        let writes = assert_plan_reaches(&spaces, &requested_refs);
        apply(&mut spaces, &writes);
    }
}

#[test]
fn every_permutation_of_mixed_spaces_is_reachable() {
    let spaces = vec![
        space("!a", Some("m")),
        space("!b", None),
        space("!c", Some("c")),
        space("!d", None),
    ];
    let mut sorted = spaces.clone();
    sort_spaces_by_order(&mut sorted);
    let base = ids(&sorted);
    let mut permutation = base.clone();
    permutations(&mut permutation, 0, &mut |requested| {
        assert_plan_reaches(&sorted, requested);
    });
}

fn permutations<'a>(items: &mut Vec<&'a str>, start: usize, visit: &mut impl FnMut(&[&'a str])) {
    if start == items.len() {
        visit(items);
        return;
    }
    for index in start..items.len() {
        items.swap(start, index);
        permutations(items, start + 1, visit);
        items.swap(start, index);
    }
}

fn write(space_id: &str, order: &str) -> SpaceOrderWrite {
    SpaceOrderWrite {
        space_id: space_id.to_owned(),
        order: order.to_owned(),
    }
}

#[test]
fn echoes_follow_this_clients_writes_and_end_on_anyone_elses() {
    let mut echoes = BTreeMap::new();
    let mut spaces = vec![space("!a", None)];
    apply_space_order_writes(&mut echoes, &mut spaces, &[write("!a", "b")]);
    apply_space_order_writes(&mut echoes, &mut spaces, &[write("!a", "c")]);
    assert_eq!(spaces[0].order.as_deref(), Some("c"));

    // Nothing synced yet: the newest write shows.
    let mut synced = vec![space("!a", None)];
    reconcile_space_order_echoes(&mut echoes, &mut synced, true);
    assert_eq!(synced[0].order.as_deref(), Some("c"));

    // The earlier write lands first: still ours, so "c" keeps showing.
    let mut synced = vec![space("!a", Some("b"))];
    reconcile_space_order_echoes(&mut echoes, &mut synced, true);
    assert_eq!(synced[0].order.as_deref(), Some("c"));

    // Another client's order ends the echo.
    let mut synced = vec![space("!a", Some("q"))];
    reconcile_space_order_echoes(&mut echoes, &mut synced, true);
    assert_eq!(synced[0].order.as_deref(), Some("q"));
    assert!(echoes.is_empty());
}

#[test]
fn only_the_newest_writes_failure_restores_the_synced_order() {
    let mut echoes = BTreeMap::new();
    let mut spaces = vec![space("!a", Some("s"))];
    apply_space_order_writes(&mut echoes, &mut spaces, &[write("!a", "b")]);
    apply_space_order_writes(&mut echoes, &mut spaces, &[write("!a", "c")]);

    assert!(!fail_space_order_write(&mut echoes, &mut spaces, "!a", "b"));
    assert_eq!(spaces[0].order.as_deref(), Some("c"));
    assert_eq!(echoes["!a"].earlier, Vec::<String>::new());

    assert!(fail_space_order_write(&mut echoes, &mut spaces, "!a", "c"));
    assert_eq!(spaces[0].order.as_deref(), Some("s"));
    assert!(echoes.is_empty());
}

#[test]
fn a_provisional_list_keeps_echoes_for_spaces_it_omits() {
    let mut echoes = BTreeMap::new();
    let mut spaces = vec![space("!a", None)];
    apply_space_order_writes(&mut echoes, &mut spaces, &[write("!a", "b")]);
    reconcile_space_order_echoes(&mut echoes, &mut [], false);
    assert!(echoes.contains_key("!a"));
    reconcile_space_order_echoes(&mut echoes, &mut [], true);
    assert!(echoes.is_empty());
}

#[test]
fn the_old_local_order_is_seeded_only_into_an_unordered_account() {
    let spaces = vec![space("!a", None), space("!b", None), space("!c", None)];
    let writes = legacy_space_order_writes(&spaces, &["!c".to_owned(), "!a".to_owned()]);
    let mut after = spaces.clone();
    apply(&mut after, &writes);
    assert_eq!(ids(&after), ["!c", "!a", "!b"]);

    let ordered = vec![space("!a", Some("m")), space("!b", None)];
    assert!(legacy_space_order_writes(&ordered, &["!b".to_owned(), "!a".to_owned()]).is_empty());
}
