use super::*;

#[test]
fn automatic_targets_admins_even_in_small_rooms_and_full_population_decides_default() {
    let mut joined = (0..30)
        .map(|n| format!("@member{n}:example.invalid"))
        .collect::<BTreeSet<_>>();
    let own = "@member0:example.invalid";
    let admins = BTreeSet::from(["@member1:example.invalid".to_owned()]);
    assert_eq!(
        targets(&joined, &admins, own, false, false).unwrap().len(),
        29
    );
    assert_eq!(targets(&joined, &admins, own, true, true).unwrap().len(), 1);
    joined.insert("@member30:example.invalid".to_owned());
    assert_eq!(
        targets(&joined, &admins, own, false, false).unwrap().len(),
        1
    );
    assert_eq!(
        targets(&joined, &admins, own, true, false).unwrap().len(),
        30
    );
    joined.remove(own);
    assert_eq!(
        targets(&joined, &admins, own, true, false),
        Err(Failure::MembershipChanged)
    );
}

#[test]
fn chunks_reject_replay_conflicts_metadata_changes_and_bounds() {
    let mut receipt = Receipt::default();
    let id = "a".repeat(48);
    assert_eq!(reserve_chunk(&mut receipt, &id, 2, 0, b"first"), Ok(true));
    // A durable reservation interrupted before import must retry idempotently.
    assert_eq!(reserve_chunk(&mut receipt, &id, 2, 0, b"first"), Ok(true));
    receipt.completed.insert(0);
    assert_eq!(reserve_chunk(&mut receipt, &id, 2, 0, b"first"), Ok(false));
    assert_eq!(
        reserve_chunk(&mut receipt, &id, 2, 0, b"conflict"),
        Err(Failure::InvalidResponse)
    );
    assert_eq!(
        reserve_chunk(&mut receipt, &id, 3, 1, b"second"),
        Err(Failure::InvalidResponse)
    );
    assert_eq!(
        reserve_chunk(&mut receipt, &"b".repeat(48), 2, 1, b"second"),
        Err(Failure::InvalidResponse)
    );
    assert_eq!(
        reserve_chunk(&mut receipt, &id, 2, 2, b"bad"),
        Err(Failure::TooLarge)
    );
    assert_eq!(
        reserve_chunk(&mut receipt, &id, 257, 1, b"bad"),
        Err(Failure::TooLarge)
    );
    assert_eq!(
        reserve_chunk(&mut receipt, &id, 2, 1, &vec![0; MESSAGE_LIMIT + 1]),
        Err(Failure::TooLarge)
    );
    assert_eq!(reserve_chunk(&mut receipt, &id, 2, 1, b"second"), Ok(true));
}

#[test]
fn restart_cooldown_fails_closed_for_clock_rollback() {
    assert!(!automatic_due(100, 99));
    assert!(!automatic_due(100, 100 + AUTO_COOLDOWN - 1));
    assert!(automatic_due(100, 100 + AUTO_COOLDOWN));
}

#[test]
fn automatic_request_cooldown_respects_manual_sent_at_except_startup_interrupted_receipt() {
    let now = 1_796_979_857;
    // Same-second completed manual dispatch blocks automatic request even when auto_at == 0.
    assert!(!automatic_request_due(0, now, true, false, now));
    assert!(!automatic_request_due(
        0,
        now - AUTO_COOLDOWN + 1,
        true,
        false,
        now
    ));
    // Clock rollback on completed sent_at fails closed.
    assert!(!automatic_request_due(0, now + 1, true, false, now));
    // A failed manual dispatch (sent == false) with auto_at == 0 does not block retry.
    assert!(automatic_request_due(0, now, false, false, now));
    // A failed automatic dispatch still obeys auto_at cooldown.
    assert!(!automatic_request_due(now, now, false, false, now));
    // Once cooldown elapses since both auto_at and sent_at, automatic retry is due.
    assert!(automatic_request_due(
        0,
        now - AUTO_COOLDOWN,
        true,
        false,
        now
    ));
    assert!(automatic_request_due(0, 0, true, false, now));
    // Startup crash-recovery of an interrupted durable chunk reservation bypasses
    // recent sent_at once while auto_at == 0, then obeys auto_at cooldown.
    assert!(automatic_request_due(0, now, true, true, now));
    assert!(!automatic_request_due(now, now, true, true, now));
    assert!(!automatic_request_due(
        now - AUTO_COOLDOWN + 1,
        now,
        true,
        true,
        now
    ));
    assert!(automatic_request_due(
        now - AUTO_COOLDOWN,
        now,
        true,
        true,
        now
    ));
}
