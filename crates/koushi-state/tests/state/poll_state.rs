//! State-model and projection tests for MSC3381 polls (#50).

use std::collections::BTreeMap;

use koushi_state::{
    CatalogLocale, POLL_MAX_OPTIONS, POLL_MIN_OPTIONS, PollAggregate, PollEndInput, PollKind,
    PollOptionSpec, PollResponseInput, PollStartInput, PollValidationError,
    PollVoteValidationError, poll_ended_fallback_text, project_poll_from_votes,
    validate_poll_start, validate_poll_vote,
};

const CREATOR: &str = "@alice:example.invalid";
const VOTER_B: &str = "@bob:example.invalid";
const VOTER_C: &str = "@carol:example.invalid";

fn option(id: &str, text: &str) -> PollOptionSpec {
    PollOptionSpec {
        id: id.to_owned(),
        text: text.to_owned(),
    }
}

fn response(
    sender: &str,
    timestamp_ms: u64,
    answers: &[&str],
    event_id: &str,
) -> PollResponseInput {
    PollResponseInput {
        sender: sender.to_owned(),
        timestamp_ms,
        answer_ids: answers.iter().map(|id| (*id).to_owned()).collect(),
        event_id: event_id.to_owned(),
    }
}

#[test]
fn start_validation_enforces_question_option_bounds_and_max_selections() {
    assert_eq!(POLL_MIN_OPTIONS, 2);
    assert_eq!(POLL_MAX_OPTIONS, 20);

    // Empty or whitespace question rejected.
    assert_eq!(
        validate_poll_start(PollStartInput {
            question: "   ".to_owned(),
            options: vec!["Alpha".to_owned(), "Beta".to_owned()],
            kind: PollKind::Disclosed,
            max_selections: 1,
        }),
        Err(PollValidationError::EmptyQuestion)
    );

    // Fewer than 2 options rejected.
    assert_eq!(
        validate_poll_start(PollStartInput {
            question: "Pick one".to_owned(),
            options: vec!["Only one".to_owned()],
            kind: PollKind::Disclosed,
            max_selections: 1,
        }),
        Err(PollValidationError::TooFewOptions)
    );

    // Blank option rejected.
    assert_eq!(
        validate_poll_start(PollStartInput {
            question: "Pick one".to_owned(),
            options: vec!["Alpha".to_owned(), "   ".to_owned()],
            kind: PollKind::Disclosed,
            max_selections: 1,
        }),
        Err(PollValidationError::EmptyOption)
    );

    // Exactly 20 options accepted; 21 options rejected.
    let twenty_options: Vec<String> = (1..=20).map(|i| format!("Option {i}")).collect();
    let validated = validate_poll_start(PollStartInput {
        question: "  Lunch spot?  ".to_owned(),
        options: twenty_options.clone(),
        kind: PollKind::Undisclosed,
        max_selections: 1,
    })
    .expect("20 options must be accepted");
    assert_eq!(validated.question, "Lunch spot?");
    assert_eq!(validated.options.len(), 20);
    assert_eq!(validated.kind, PollKind::Undisclosed);
    assert_eq!(validated.max_selections, 1);

    let mut twenty_one = twenty_options;
    twenty_one.push("Option 21".to_owned());
    assert_eq!(
        validate_poll_start(PollStartInput {
            question: "Too many".to_owned(),
            options: twenty_one,
            kind: PollKind::Disclosed,
            max_selections: 1,
        }),
        Err(PollValidationError::TooManyOptions)
    );

    // max_selections == 0 or > options.len() rejected.
    assert_eq!(
        validate_poll_start(PollStartInput {
            question: "Pick".to_owned(),
            options: vec!["A".to_owned(), "B".to_owned()],
            kind: PollKind::Disclosed,
            max_selections: 0,
        }),
        Err(PollValidationError::InvalidMaxSelections)
    );
    assert_eq!(
        validate_poll_start(PollStartInput {
            question: "Pick".to_owned(),
            options: vec!["A".to_owned(), "B".to_owned()],
            kind: PollKind::Disclosed,
            max_selections: 3,
        }),
        Err(PollValidationError::InvalidMaxSelections)
    );
}

#[test]
fn disclosed_poll_aggregates_last_vote_wins_and_dedupes_responses() {
    let mut poll = PollAggregate::new(
        CREATOR.to_owned(),
        "Favorite tea?".to_owned(),
        PollKind::Disclosed,
        1,
        vec![
            option("opt-a", "Sencha"),
            option("opt-b", "Hojicha"),
            option("opt-c", "Matcha"),
        ],
    );

    // Bob votes for A, then repeats the exact same response (duplicate event), then changes to B.
    poll.apply_response(response(
        VOTER_B,
        1_000,
        &["opt-a"],
        "$resp-b1:example.invalid",
    ));
    poll.apply_response(response(
        VOTER_B,
        1_000,
        &["opt-a"],
        "$resp-b1:example.invalid",
    ));
    poll.apply_response(response(
        VOTER_B,
        2_000,
        &["opt-b", "opt-b"],
        "$resp-b2:example.invalid",
    ));
    // Out-of-order older response from Bob must NOT overwrite the newer vote at 2_000.
    poll.apply_response(response(
        VOTER_B,
        1_500,
        &["opt-c"],
        "$resp-b-old:example.invalid",
    ));

    // Creator votes for B as well, with duplicate answer id in payload.
    poll.apply_response(response(
        CREATOR,
        2_500,
        &["opt-b", "opt-b"],
        "$resp-a1:example.invalid",
    ));

    // Carol sends an unknown answer id -> ignored (0 valid votes).
    poll.apply_response(response(
        VOTER_C,
        2_600,
        &["opt-unknown"],
        "$resp-c1:example.invalid",
    ));

    let projected_for_creator = poll.project(Some(CREATOR), true, false);
    assert_eq!(projected_for_creator.question, "Favorite tea?");
    assert_eq!(projected_for_creator.kind, PollKind::Disclosed);
    assert!(projected_for_creator.results_visible);
    assert!(!projected_for_creator.is_ended);
    assert!(projected_for_creator.can_vote);
    assert!(projected_for_creator.can_end);
    assert_eq!(projected_for_creator.total_votes, Some(2));
    assert_eq!(projected_for_creator.own_vote_option_ids, vec!["opt-b"]);
    assert_eq!(projected_for_creator.options[0].vote_count, Some(0));
    assert!(!projected_for_creator.options[0].voted_by_me);
    assert_eq!(projected_for_creator.options[1].vote_count, Some(2));
    assert!(projected_for_creator.options[1].voted_by_me);
    assert_eq!(projected_for_creator.options[2].vote_count, Some(0));

    // Non-creator sees the same counts, own vote for Bob, and cannot end the poll.
    let projected_for_bob = poll.project(Some(VOTER_B), true, false);
    assert!(!projected_for_bob.can_end);
    assert!(projected_for_bob.can_vote);
    assert_eq!(projected_for_bob.own_vote_option_ids, vec!["opt-b"]);
    assert_eq!(projected_for_bob.total_votes, Some(2));
}

#[test]
fn undisclosed_poll_hides_counts_until_end_and_exposes_no_voter_detail() {
    let mut poll = PollAggregate::new(
        CREATOR.to_owned(),
        "Secret preference?".to_owned(),
        PollKind::Undisclosed,
        1,
        vec![option("opt-1", "Choice 1"), option("opt-2", "Choice 2")],
    );

    poll.apply_response(response(VOTER_B, 1_000, &["opt-1"], "$r1:example.invalid"));
    poll.apply_response(response(CREATOR, 1_100, &["opt-2"], "$r2:example.invalid"));

    // While open: undisclosed hides per-option counts and total_votes, keeps own vote.
    let open = poll.project(Some(CREATOR), true, false);
    assert_eq!(open.kind, PollKind::Undisclosed);
    assert!(!open.results_visible);
    assert!(!open.is_ended);
    assert_eq!(open.total_votes, None);
    assert_eq!(open.options[0].vote_count, None);
    assert_eq!(open.options[1].vote_count, None);
    assert_eq!(open.own_vote_option_ids, vec!["opt-2"]);
    assert!(!open.options[0].voted_by_me);
    assert!(open.options[1].voted_by_me);

    // Serialized JSON and Debug output must never leak voter IDs or question text in Debug.
    let json = serde_json::to_string(&open).expect("serialize undisclosed poll");
    assert!(!json.contains(VOTER_B));
    assert!(!json.contains(CREATOR));
    let debug = format!("{open:?}");
    assert!(!debug.contains("Secret preference?"));
    assert!(!debug.contains("Choice 1"));
    assert!(!debug.contains(VOTER_B));
    assert!(!debug.contains(CREATOR));

    // Non-creator attempting to end the poll is rejected.
    assert!(!poll.apply_end(PollEndInput {
        sender: VOTER_B.to_owned(),
        timestamp_ms: 2_000,
    }));
    assert!(!poll.project(Some(CREATOR), true, false).is_ended);

    // Creator ends the poll -> results reveal, votes lock, late votes ignored.
    assert!(poll.apply_end(PollEndInput {
        sender: CREATOR.to_owned(),
        timestamp_ms: 3_000,
    }));
    // Duplicate end is idempotent and returns false.
    assert!(!poll.apply_end(PollEndInput {
        sender: CREATOR.to_owned(),
        timestamp_ms: 4_000,
    }));
    // Out-of-order earlier end must not replace a later recorded end timestamp.
    assert!(!poll.apply_end(PollEndInput {
        sender: CREATOR.to_owned(),
        timestamp_ms: 2_000,
    }));
    // Vote after end_timestamp is ignored.
    poll.apply_response(response(
        VOTER_C,
        3_500,
        &["opt-1"],
        "$r-late:example.invalid",
    ));

    let ended = poll.project(Some(CREATOR), true, false);
    assert!(ended.is_ended);
    assert_eq!(ended.ended_at_ms, Some(3_000));
    assert!(ended.results_visible);
    assert!(!ended.can_vote);
    assert!(!ended.can_end);
    assert_eq!(ended.total_votes, Some(2));
    assert_eq!(ended.options[0].vote_count, Some(1));
    assert_eq!(ended.options[1].vote_count, Some(1));
    assert!(ended.options[0].is_winner);
    assert!(ended.options[1].is_winner);

    // Even after end, undisclosed poll JSON exposes no per-voter detail.
    let ended_json = serde_json::to_string(&ended).expect("serialize ended undisclosed poll");
    assert!(!ended_json.contains(VOTER_B));
    assert!(!ended_json.contains(CREATOR));
}

#[test]
fn vote_validation_rejects_ended_unknown_empty_and_over_limit_selections() {
    let mut votes = BTreeMap::new();
    votes.insert(
        "opt-1".to_owned(),
        vec![VOTER_B.to_owned(), VOTER_B.to_owned()],
    );
    let open = project_poll_from_votes(
        "Pick one".to_owned(),
        PollKind::Disclosed,
        1,
        vec![option("opt-1", "One"), option("opt-2", "Two")],
        &votes,
        Some(CREATOR),
        Some(CREATOR),
        None,
        false,
        true,
        false,
    );
    // Defensive dedupe in project_poll_from_votes.
    assert_eq!(open.options[0].vote_count, Some(1));

    assert_eq!(
        validate_poll_vote(&open, &[]),
        Err(PollVoteValidationError::EmptySelection)
    );
    assert_eq!(
        validate_poll_vote(&open, &["nope".to_owned()]),
        Err(PollVoteValidationError::UnknownOption)
    );
    assert_eq!(
        validate_poll_vote(&open, &["opt-1".to_owned(), "opt-2".to_owned()]),
        Err(PollVoteValidationError::TooManySelections)
    );
    // Repeated valid option id is deduped cleanly.
    assert_eq!(
        validate_poll_vote(&open, &["opt-2".to_owned(), "opt-2".to_owned()]),
        Ok(vec!["opt-2".to_owned()])
    );

    let ended = project_poll_from_votes(
        "Pick one".to_owned(),
        PollKind::Disclosed,
        1,
        vec![option("opt-1", "One"), option("opt-2", "Two")],
        &votes,
        Some(CREATOR),
        Some(CREATOR),
        Some(5_000),
        false,
        true,
        false,
    );
    assert_eq!(
        validate_poll_vote(&ended, &["opt-1".to_owned()]),
        Err(PollVoteValidationError::PollEnded)
    );
}

#[test]
fn poll_ended_fallback_text_is_localized_for_all_catalog_locales() {
    assert_eq!(poll_ended_fallback_text(CatalogLocale::En), "Poll ended.");
    assert_eq!(
        poll_ended_fallback_text(CatalogLocale::Pseudo),
        "Poll ended."
    );
    assert_eq!(
        poll_ended_fallback_text(CatalogLocale::Ja),
        "投票が終了しました。"
    );
    assert_eq!(
        poll_ended_fallback_text(CatalogLocale::Ko),
        "투표가 종료되었습니다."
    );
    assert_eq!(
        poll_ended_fallback_text(CatalogLocale::ZhHans),
        "投票已结束。"
    );
    assert_eq!(
        poll_ended_fallback_text(CatalogLocale::ZhHant),
        "投票已結束。"
    );
}
