use super::{
    ActivityFact, ActivityKnowledge, ActivitySummary, LatestRemoteEvent, RecentActivity,
    WITHDRAWN_LIMIT,
};
use crate::MatrixConversationActivitySource;
use matrix_sdk::{
    deserialized_responses::{TimelineEvent, UnableToDecryptInfo, UnableToDecryptReason},
    event_cache::RFindMapOutcome,
    ruma::{OwnedEventId, event_id, room_id, serde::Raw, user_id},
};
use matrix_sdk_test::event_factory::EventFactory;

fn id(name: &str) -> OwnedEventId {
    OwnedEventId::try_from(format!("${name}:example.invalid")).unwrap()
}

fn factory() -> EventFactory {
    EventFactory::new()
        .room(room_id!("!activity:example.invalid"))
        .sender(user_id!("@writer:example.invalid"))
}

fn message(name: &str, timestamp: u64) -> TimelineEvent {
    factory()
        .text_msg(name)
        .event_id(id(name))
        .server_ts(timestamp)
        .into_event()
}

fn undecrypted(name: &str, timestamp: u64) -> TimelineEvent {
    TimelineEvent::from_utd(
        Raw::from_json_string(
            serde_json::json!({
                "type": "m.room.encrypted",
                "event_id": id(name),
                "sender": "@writer:example.invalid",
                "origin_server_ts": timestamp,
                "content": { "algorithm": "m.megolm.v1.aes-sha2", "ciphertext": "x" },
            })
            .to_string(),
        )
        .unwrap(),
        UnableToDecryptInfo {
            session_id: None,
            reason: UnableToDecryptReason::Unknown,
        },
    )
}

fn redaction(target: &str) -> TimelineEvent {
    factory()
        .redaction(id(target))
        .event_id(id(&format!("redacts-{target}")))
        .into_event()
}

fn reaction() -> TimelineEvent {
    factory()
        .reaction(event_id!("$target:example.invalid"), "+1")
        .event_id(event_id!("$reaction:example.invalid"))
        .server_ts(99)
        .into_event()
}

fn sync(limited: bool, events: &[TimelineEvent]) -> RecentActivity {
    let mut observed = RecentActivity::default();
    observed.observe(limited, events);
    observed
}

fn known(events: &[TimelineEvent]) -> ActivitySummary {
    let mut summary = ActivitySummary::default();
    summary.apply(&sync(false, events));
    assert_eq!(summary.knowledge(), ActivityKnowledge::Known);
    summary
}

fn newest(summary: &ActivitySummary) -> Option<u64> {
    summary.newest().map(|activity| activity.timestamp_ms)
}

#[test]
fn the_last_event_of_the_timeline_wins_over_the_latest_timestamp() {
    let summary = known(&[message("a", 30), message("b", 10), reaction()]);
    assert_eq!(newest(&summary), Some(10));
}

#[test]
fn a_sync_without_conversation_says_nothing() {
    assert!(sync(false, &[reaction()]).is_empty());
}

#[test]
fn redacting_known_events_needs_no_history_until_none_is_left() {
    let mut summary = known(&[message("a", 1), message("b", 2)]);
    summary.apply(&sync(false, &[redaction("b")]));
    assert_eq!(summary.knowledge(), ActivityKnowledge::Known);
    assert_eq!(newest(&summary), Some(1));

    summary.apply(&sync(false, &[redaction("a")]));
    assert_eq!(summary.knowledge(), ActivityKnowledge::Unresolved);
    assert_eq!(newest(&summary), None);
    assert!(summary.is_withdrawn(id("a").as_str()));
}

#[test]
fn a_redacted_event_does_not_come_back_with_a_later_duplicate() {
    let mut summary = known(&[message("a", 1), message("b", 2)]);
    summary.apply(&sync(false, &[redaction("b")]));
    summary.apply(&sync(false, &[message("b", 2)]));
    assert_eq!(newest(&summary), Some(1));
}

#[test]
fn a_gap_hides_what_was_known_before_it_but_keeps_it_as_a_lower_bound() {
    let mut summary = known(&[message("a", 1)]);
    // Only a reaction follows the gap: messages in it may be missing.
    summary.apply(&sync(true, &[reaction()]));
    assert_eq!(newest(&summary), Some(1));
    summary.apply(&sync(false, &[message("b", 2)]));
    summary.apply(&sync(false, &[redaction("b")]));
    assert_eq!(
        summary.knowledge(),
        ActivityKnowledge::Unresolved,
        "the event before the gap is not the one before `b`"
    );
}

#[test]
fn batches_add_up_like_their_syncs() {
    let syncs = [
        sync(false, &[message("a", 1), message("b", 2)]),
        sync(true, &[reaction()]),
        sync(false, &[message("c", 3), message("d", 4)]),
        sync(false, &[redaction("d"), message("a", 1)]),
    ];
    let mut one_by_one = known(&[message("z", 9)]);
    let mut batch = RecentActivity::default();
    for sync in &syncs {
        one_by_one.apply(sync);
        batch.append(sync);
    }
    let mut at_once = known(&[message("z", 9)]);
    at_once.apply(&batch);
    assert_eq!(newest(&one_by_one), Some(1));
    assert_eq!(newest(&at_once), Some(1));
    assert_eq!(one_by_one.knowledge(), at_once.knowledge());
}

#[test]
fn more_redactions_than_kept_are_not_trusted() {
    let mut summary = known(&[message("a", 1)]);
    let redactions: Vec<_> = (0..=WITHDRAWN_LIMIT)
        .map(|index| redaction(&format!("other{index}")))
        .collect();
    summary.apply(&sync(false, &redactions));
    assert_eq!(summary.knowledge(), ActivityKnowledge::Unresolved);

    // One redaction per sync never adds up to that.
    let mut summary = known(&[message("a", 1)]);
    for redaction in &redactions {
        summary.apply(&sync(false, std::slice::from_ref(redaction)));
    }
    assert_eq!(summary.knowledge(), ActivityKnowledge::Known);
}

#[test]
fn a_late_decryption_of_the_newest_events_asks_once() {
    let mut summary = known(&[message("a", 1), undecrypted("b", 2)]);
    assert_eq!(
        summary.newest().unwrap().source,
        MatrixConversationActivitySource::EncryptedMessage
    );
    summary.decrypted(&[id("a"), id("elsewhere")]);
    assert_eq!(summary.knowledge(), ActivityKnowledge::Known);
    summary.decrypted(&[id("b")]);
    assert_eq!(summary.knowledge(), ActivityKnowledge::Unresolved);

    // `b` was a reaction, so the history answers with `a`.
    summary.resolve_with(ActivityFact::from_event(&message("a", 1)).unwrap());
    assert_eq!(newest(&summary), Some(1));
    assert_eq!(summary.knowledge(), ActivityKnowledge::Known);
}

#[test]
fn a_late_decryption_keeps_later_messages_that_stay_unreadable() {
    let mut summary = known(&[message("a", 1), undecrypted("b", 2), undecrypted("c", 3)]);
    summary.decrypted(&[id("b")]);
    // `b` was a reaction, and the event cache has not stored `c` yet.
    summary.resolve_with(ActivityFact::from_event(&message("a", 1)).unwrap());
    assert_eq!(newest(&summary), Some(3));
    summary.apply(&sync(false, &[redaction("c")]));
    assert_eq!(newest(&summary), Some(1));

    // After lost reports, any of them may be no conversation.
    let mut summary = known(&[message("a", 1), undecrypted("b", 2), undecrypted("c", 3)]);
    summary.decryption_reports_lost();
    assert_eq!(summary.knowledge(), ActivityKnowledge::Unresolved);
    summary.resolve_with(ActivityFact::from_event(&message("a", 1)).unwrap());
    assert_eq!(newest(&summary), Some(1));
}

#[test]
fn a_decryption_reported_before_its_sync_still_counts() {
    let mut summary = known(&[message("a", 1)]);
    summary.decrypted(&[id("b")]);
    summary.apply(&sync(false, &[undecrypted("b", 2)]));
    assert_eq!(summary.knowledge(), ActivityKnowledge::Unresolved);
}

#[test]
fn a_stored_answer_does_not_undo_a_later_sync() {
    let mut summary = known(&[message("a", 1), message("b", 2)]);
    summary.resolve_with(ActivityFact::from_event(&message("a", 1)).unwrap());
    assert_eq!(newest(&summary), Some(2));

    // After missed syncs only the stored answer counts.
    summary.distrust();
    assert_eq!(summary.knowledge(), ActivityKnowledge::Unresolved);
    summary.resolve_with(ActivityFact::from_event(&message("a", 1)).unwrap());
    assert_eq!(newest(&summary), Some(1));
}

/// Move the SDK's latest event from `b`, which has timestamp 2.
fn move_from_b(summary: &mut ActivitySummary, latest: Option<(&str, u64, bool)>) {
    move_latest(summary, "b", latest);
}

fn move_latest(summary: &mut ActivitySummary, previous: &str, latest: Option<(&str, u64, bool)>) {
    let previous = id(previous);
    let latest = latest
        .map(|(name, timestamp_ms, is_conversation)| (id(name), timestamp_ms, is_conversation));
    summary.latest_event_moved(
        previous.as_str(),
        latest.as_ref().map(
            |(event_id, timestamp_ms, is_conversation)| LatestRemoteEvent {
                event_id: event_id.as_str(),
                timestamp_ms: *timestamp_ms,
                is_conversation: *is_conversation,
            },
        ),
    );
}

#[test]
fn a_latest_event_that_syncs_explain_asks_nothing() {
    let mut summary = known(&[message("a", 1), message("b", 2), message("c", 3)]);
    move_from_b(&mut summary, Some(("b", 2, true)));
    move_from_b(&mut summary, Some(("c", 3, true)));
    move_from_b(&mut summary, Some(("sticker", 4, false)));
    assert_eq!(summary.knowledge(), ActivityKnowledge::Known);
    assert_eq!(newest(&summary), Some(3));

    // The syncs brought and redacted `d` before the SDK computed anything.
    let mut summary = known(&[message("b", 2), message("d", 4)]);
    summary.apply(&sync(false, &[redaction("d")]));
    move_from_b(&mut summary, Some(("d", 4, true)));
    assert_eq!(summary.knowledge(), ActivityKnowledge::Known);

    // The sync redacted `b`, and the SDK follows.
    let mut summary = known(&[message("a", 1), message("b", 2)]);
    summary.apply(&sync(false, &[redaction("b")]));
    move_from_b(&mut summary, Some(("a", 1, true)));
    assert_eq!(summary.knowledge(), ActivityKnowledge::Known);
    assert_eq!(newest(&summary), Some(1));
}

#[test]
fn a_latest_event_that_no_sync_explains_withdraws_the_one_before() {
    for latest in [
        None,
        Some(("a", 1, true)),
        Some(("unheard", 9, true)),
        Some(("older-sticker", 1, false)),
    ] {
        let mut summary = known(&[message("a", 1), message("b", 2), undecrypted("c", 3)]);
        move_from_b(&mut summary, latest);
        assert_eq!(summary.knowledge(), ActivityKnowledge::Unresolved);
        // `c` is newer than what the history can say yet.
        summary.resolve_with(ActivityFact::from_event(&message("a", 1)).unwrap());
        assert_eq!(newest(&summary), Some(3));
        summary.apply(&sync(false, &[redaction("c")]));
        assert_eq!(newest(&summary), Some(1), "`b` is gone");
    }
}

#[test]
fn a_latest_event_that_goes_back_withdraws_every_event_it_passed() {
    let mut summary = known(&[message("a", 1), message("b", 2), message("c", 3)]);
    move_latest(&mut summary, "c", Some(("a", 1, true)));
    assert_eq!(summary.knowledge(), ActivityKnowledge::Unresolved);
    summary.resolve_with(ActivityFact::from_event(&message("a", 1)).unwrap());
    assert_eq!(newest(&summary), Some(1));

    // Nothing that the SDK passed is a bound any more, even behind a gap.
    for latest in [None, Some(("older-sticker", 0, false))] {
        let mut summary = known(&[message("a", 1), message("b", 2)]);
        move_from_b(&mut summary, latest);
        assert_eq!(summary.knowledge(), ActivityKnowledge::Unresolved);
        assert_eq!(newest(&summary), None);
    }
}

/// The SDK passes over what it cannot read, so only the history knows whether
/// such an event is still there.
#[test]
fn the_history_decides_about_an_unreadable_event_that_was_passed() {
    for (answer, expected) in [(message("a", 1), 1), (undecrypted("b", 2), 2)] {
        let mut summary = known(&[message("a", 1), undecrypted("b", 2), message("c", 3)]);
        move_latest(&mut summary, "c", Some(("a", 1, true)));
        assert_eq!(newest(&summary), Some(2), "a bound until then");
        summary.resolve_with(ActivityFact::from_event(&answer).unwrap());
        assert_eq!(newest(&summary), Some(expected));
    }
}

/// A walk that ends without an event has still seen all that is above its end.
fn walks_without_an_event() -> [(RFindMapOutcome<ActivityFact>, ActivityKnowledge); 2] {
    [
        (RFindMapOutcome::ReachedGap, ActivityKnowledge::Gap),
        (RFindMapOutcome::ReachedLimit, ActivityKnowledge::Limit),
    ]
}

#[test]
fn an_unreadable_event_that_was_passed_is_no_bound_if_the_history_lacks_it() {
    for (answer, knowledge) in walks_without_an_event() {
        let mut summary = known(&[undecrypted("a", 100), message("b", 200)]);
        move_from_b(&mut summary, None);
        assert_eq!(summary.knowledge(), ActivityKnowledge::Unresolved);
        summary.resolve(Some(answer));
        assert_eq!(summary.knowledge(), knowledge);
        assert_eq!(newest(&summary), None, "{knowledge:?}");
    }
}

#[test]
fn a_late_decryption_behind_which_the_history_ends_is_no_bound() {
    for (answer, knowledge) in walks_without_an_event() {
        let mut summary = ActivitySummary::default();
        summary.apply(&sync(true, &[undecrypted("reaction", 500)]));
        assert_eq!(newest(&summary), Some(500));
        summary.decrypted(&[id("reaction")]);
        summary.resolve(Some(answer));
        assert_eq!(summary.knowledge(), knowledge);
        assert_eq!(newest(&summary), None, "{knowledge:?}");
    }
}

#[test]
fn a_walk_without_an_event_keeps_what_it_does_not_refute() {
    for (answer, knowledge) in walks_without_an_event() {
        // `a` may be below the end of the walk.
        let mut summary = known(&[message("a", 1), undecrypted("b", 2)]);
        summary.decrypted(&[id("b")]);
        summary.resolve(Some(answer));
        assert_eq!(newest(&summary), Some(1), "{knowledge:?}");
    }
    for (answer, knowledge) in walks_without_an_event() {
        // The event cache may not have stored `c` yet.
        let mut summary = known(&[undecrypted("a", 1), message("b", 2), message("c", 3)]);
        move_from_b(&mut summary, None);
        summary.resolve(Some(answer));
        assert_eq!(newest(&summary), Some(3), "{knowledge:?}");
        summary.apply(&sync(false, &[redaction("c")]));
        assert_eq!(newest(&summary), None, "{knowledge:?}");
    }
    // An error refutes nothing.
    let mut summary = known(&[undecrypted("a", 1)]);
    summary.decrypted(&[id("a")]);
    summary.resolve(None);
    assert_eq!(summary.knowledge(), ActivityKnowledge::Failed);
    assert_eq!(newest(&summary), Some(1));
}

#[test]
fn a_whole_history_without_an_event_keeps_only_what_came_later() {
    let start = || Some(RFindMapOutcome::ReachedStart);
    let mut summary = known(&[undecrypted("a", 1), message("b", 2), message("c", 3)]);
    move_from_b(&mut summary, None);
    summary.resolve(start());
    assert_eq!(summary.knowledge(), ActivityKnowledge::Known);
    assert_eq!(newest(&summary), Some(3));
    summary.apply(&sync(false, &[redaction("c")]));
    assert_eq!(newest(&summary), None);

    let mut summary = known(&[message("a", 1), undecrypted("b", 2)]);
    summary.decrypted(&[id("b")]);
    summary.resolve(start());
    assert_eq!(summary.knowledge(), ActivityKnowledge::ProvenEmpty);
    assert_eq!(newest(&summary), None);

    // After missed syncs not even those count.
    let mut summary = known(&[message("b", 2), message("c", 3)]);
    move_from_b(&mut summary, None);
    summary.distrust();
    summary.resolve(start());
    assert_eq!(summary.knowledge(), ActivityKnowledge::ProvenEmpty);
    assert_eq!(newest(&summary), None);
}

#[test]
fn a_latest_event_that_is_no_conversation_any_more_is_withdrawn() {
    // Redacted in place.
    let mut summary = known(&[message("a", 1), message("b", 2)]);
    move_from_b(&mut summary, Some(("b", 2, false)));
    assert_eq!(summary.knowledge(), ActivityKnowledge::Unresolved);
    assert_eq!(newest(&summary), Some(1));

    // Unreadable when it came, and a sticker now.
    let mut summary = known(&[message("b", 2), undecrypted("c", 3)]);
    move_from_b(&mut summary, Some(("c", 3, false)));
    assert_eq!(summary.knowledge(), ActivityKnowledge::Unresolved);
    assert_eq!(newest(&summary), Some(2));
}

#[test]
fn a_sticker_passes_the_readable_events_before_it() {
    let summary = known(&[message("a", 1), message("b", 2), undecrypted("c", 3)]);
    assert_eq!(summary.newest_readable_until(5), Some(&*id("b")));
    assert_eq!(summary.newest_readable_until(1), Some(&*id("a")));
    assert_eq!(summary.newest_readable_until(0), None);
}

#[test]
fn debug_output_names_no_event() {
    let shown = format!("{:?}", sync(false, &[message("secret", 1), redaction("x")]));
    assert!(!shown.contains("example.invalid"), "{shown}");
}
