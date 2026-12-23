use super::*;

#[test]
fn compares_each_enabled_item_only_against_a_known_block() {
    for i in 0..3 {
        let mut enabled = [false; 3];
        enabled[i] = true;
        let mut blocked = [false; 3];
        blocked[i] = true;
        let mut partial = [Some(true); 3];
        partial[i] = Some(false);
        for (status, items, expected) in [
            (Status::Undecided, [None; 3], [false; 3]),
            (Status::Denied, [None; 3], blocked),
            (Status::Allowed, partial, blocked),
            (Status::Allowed, [Some(true); 3], [false; 3]),
            (Status::Allowed, [None; 3], [false; 3]),
            (Status::Unknown, [None; 3], [false; 3]),
        ] {
            let state = Permission { status, items };
            assert_eq!(Reminder::default().missing(state, enabled), expected);
            assert_eq!(Reminder::default().missing(state, [false; 3]), [false; 3]);
        }
    }
}

#[test]
fn dismissals_expire_only_on_restart_or_an_observed_grant() {
    let enabled = [true; 3];
    let denied = Permission {
        status: Status::Denied,
        items: [None; 3],
    };
    let granted = Permission {
        status: Status::Allowed,
        items: [Some(true), Some(false), None],
    };
    let mut reminder = Reminder::default();
    reminder.not_now = true;
    assert_eq!(reminder.missing(denied, enabled), [false; 3]);
    let mut reminder = Reminder::default();
    assert_eq!(reminder.missing(denied, enabled), enabled);
    reminder.suppress(enabled);
    reminder.observe(Permission::default());
    reminder.observe(denied);
    assert_eq!(reminder.missing(denied, enabled), [false; 3]);
    let mut restarted = Reminder {
        suppressed: reminder.suppressed,
        ..Default::default()
    };
    assert_eq!(restarted.missing(denied, enabled), [false; 3]);
    restarted.observe(granted);
    assert_eq!(restarted.missing(granted, enabled), [false; 3]);
    assert_eq!(restarted.missing(denied, enabled), [true, false, false]);
    assert_eq!(
        Reminder::default().missing(granted, enabled),
        [false, true, false]
    );
}
