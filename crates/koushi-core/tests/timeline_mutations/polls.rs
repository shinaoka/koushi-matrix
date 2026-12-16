use super::fixture::Fixture;
use crate::timeline::{TimelineMessage, test_support::fake_rid};
use koushi_protocol::{
    command::TimelineCommand,
    event::{CoreEvent, TimelineDiff, TimelineEvent, TimelineItemId},
    failure::{CoreFailure, TimelineFailureKind},
};
use koushi_state::{CatalogLocale, ComposerFormattingOptions, PollKind};
use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch, events::AnySyncTimelineEvent, serde::Raw};
use matrix_sdk_test::{JoinedRoomBuilder, User};
use serde_json::json;
use wiremock::{
    Mock, ResponseTemplate,
    matchers::{body_partial_json, method, path_regex},
};

const POLL_EVENT_ID: &str = "$poll-start-1:example.invalid";
const OTHER_POLL_EVENT_ID: &str = "$poll-start-bob:example.invalid";

fn raw_sync_event(
    event_id: &str,
    sender: &str,
    event_type: &str,
    ts: u64,
    content: serde_json::Value,
) -> Raw<AnySyncTimelineEvent> {
    let value = json!({
        "event_id": event_id,
        "sender": sender,
        "origin_server_ts": ts,
        "type": event_type,
        "content": content,
    });
    Raw::from_json_string(value.to_string()).expect("valid raw sync event")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_poll_validates_input_and_emits_poll_started_with_redacted_debug() {
    let mut fixture = Fixture::new(false).await;

    // Invalid input (empty question) fails locally with InvalidPollInput without HTTP.
    let invalid_cmd = TimelineCommand::StartPoll {
        request_id: fake_rid(801),
        key: fixture.key.clone(),
        question: "   ".to_owned(),
        options: vec!["Alpha".to_owned(), "Beta".to_owned()],
        kind: PollKind::Disclosed,
        max_selections: 1,
    };
    fixture.command(invalid_cmd).await;
    fixture
        .wait_for(|event| {
            matches!(
                event,
                CoreEvent::OperationFailed {
                    request_id,
                    failure: CoreFailure::TimelineOperationFailed {
                        kind: TimelineFailureKind::InvalidPollInput
                    }
                } if *request_id == fake_rid(801)
            )
        })
        .await;

    // Valid StartPoll sends org.matrix.msc3381.poll.start and emits PollStarted.
    Mock::given(method("PUT"))
        .and(path_regex(
            r"/_matrix/client/v3/rooms/.+/send/org\.matrix\.msc3381\.poll\.start/",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "event_id": POLL_EVENT_ID
        })))
        .expect(1)
        .mount(fixture.server.server())
        .await;

    let cmd = TimelineCommand::StartPoll {
        request_id: fake_rid(802),
        key: fixture.key.clone(),
        question: "Synthetic private question?".to_owned(),
        options: vec!["Option Alpha".to_owned(), "Option Beta".to_owned()],
        kind: PollKind::Undisclosed,
        max_selections: 1,
    };
    let cmd_debug = format!("{cmd:?}");
    assert!(!cmd_debug.contains("Synthetic private question?"));
    assert!(!cmd_debug.contains("Option Alpha"));

    fixture.command(cmd).await;
    let started_event = fixture
        .wait_for(|event| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::PollStarted {
                    request_id,
                    event_id,
                    ..
                }) if *request_id == fake_rid(802) && event_id == POLL_EVENT_ID
            )
        })
        .await;
    let event_debug = format!("{started_event:?}");
    assert!(!event_debug.contains(POLL_EVENT_ID));
    assert!(!event_debug.contains("!mutation:example.invalid"));

    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn poll_projection_vote_and_creator_only_end_flow() {
    let mut fixture = Fixture::new(false).await;
    let client = fixture.context.timeline.room().client();
    let room_id = fixture.context.timeline.room().room_id().to_owned();

    // Sync two polls: one created by Alice (own user), one created by Bob (other user).
    let alice_poll = raw_sync_event(
        POLL_EVENT_ID,
        User::Alice.as_str(),
        "org.matrix.msc3381.poll.start",
        10_000,
        json!({
            "org.matrix.msc3381.poll.start": {
                "question": { "org.matrix.msc1767.text": "Synthetic tea poll?" },
                "kind": "org.matrix.msc3381.poll.disclosed",
                "max_selections": 1,
                "answers": [
                    { "id": "ans-1", "org.matrix.msc1767.text": "Sencha" },
                    { "id": "ans-2", "org.matrix.msc1767.text": "Hojicha" }
                ]
            },
            "org.matrix.msc1767.text": "Synthetic tea poll?\n1. Sencha\n2. Hojicha"
        }),
    );
    let bob_poll = raw_sync_event(
        OTHER_POLL_EVENT_ID,
        User::Bob.as_str(),
        "org.matrix.msc3381.poll.start",
        10_050,
        json!({
            "org.matrix.msc3381.poll.start": {
                "question": { "org.matrix.msc1767.text": "Bob's poll" },
                "kind": "org.matrix.msc3381.poll.undisclosed",
                "max_selections": 1,
                "answers": [
                    { "id": "b-1", "org.matrix.msc1767.text": "Yes" },
                    { "id": "b-2", "org.matrix.msc1767.text": "No" }
                ]
            },
            "org.matrix.msc1767.text": "Bob's poll"
        }),
    );
    fixture
        .server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(&room_id)
                .add_timeline_event(alice_poll)
                .add_timeline_event(bob_poll),
        )
        .await;

    // Wait until both polls are projected in TimelineItem diffs.
    fixture
        .wait_for(|event| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::ItemsUpdated { diffs, .. })
                    if diffs.iter().any(|diff| match diff {
                        TimelineDiff::PushBack { item } | TimelineDiff::Insert { item, .. } | TimelineDiff::Set { item, .. } => {
                            matches!(&item.id, TimelineItemId::Event { event_id } if event_id == OTHER_POLL_EVENT_ID)
                                && item.poll.as_ref().is_some_and(|p| !p.can_end && p.can_vote && !p.results_visible)
                        }
                        _ => false,
                    })
            )
        })
        .await;

    // Alice cannot end Bob's poll -> Forbidden before any HTTP request.
    fixture
        .command(TimelineCommand::EndPoll {
            request_id: fake_rid(810),
            key: fixture.key.clone(),
            poll_event_id: OTHER_POLL_EVENT_ID.to_owned(),
        })
        .await;
    fixture
        .wait_for(|event| {
            matches!(
                event,
                CoreEvent::OperationFailed {
                    request_id,
                    failure: CoreFailure::TimelineOperationFailed {
                        kind: TimelineFailureKind::Forbidden
                    }
                } if *request_id == fake_rid(810)
            )
        })
        .await;

    // Unknown option id rejected with InvalidPollInput.
    fixture
        .command(TimelineCommand::CastVote {
            request_id: fake_rid(811),
            key: fixture.key.clone(),
            poll_event_id: POLL_EVENT_ID.to_owned(),
            option_ids: vec!["ans-missing".to_owned()],
        })
        .await;
    fixture
        .wait_for(|event| {
            matches!(
                event,
                CoreEvent::OperationFailed {
                    request_id,
                    failure: CoreFailure::TimelineOperationFailed {
                        kind: TimelineFailureKind::InvalidPollInput
                    }
                } if *request_id == fake_rid(811)
            )
        })
        .await;

    // CastVote sends org.matrix.msc3381.poll.response with deduped answers and emits PollVoteCast.
    Mock::given(method("PUT"))
        .and(path_regex(
            r"/_matrix/client/v3/rooms/.+/send/org\.matrix\.msc3381\.poll\.response/",
        ))
        .and(body_partial_json(json!({
            "org.matrix.msc3381.poll.response": {
                "answers": ["ans-1"]
            }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "event_id": "$vote-1:example.invalid"
        })))
        .expect(1)
        .mount(fixture.server.server())
        .await;
    fixture
        .command(TimelineCommand::CastVote {
            request_id: fake_rid(812),
            key: fixture.key.clone(),
            poll_event_id: POLL_EVENT_ID.to_owned(),
            option_ids: vec!["ans-1".to_owned(), "ans-1".to_owned()],
        })
        .await;
    fixture
        .wait_for(|event| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::PollVoteCast {
                    request_id,
                    poll_event_id,
                    event_id,
                    ..
                }) if *request_id == fake_rid(812)
                    && poll_event_id == POLL_EVENT_ID
                    && event_id == "$vote-1:example.invalid"
            )
        })
        .await;

    // Sync the poll response + a later replacement response from Alice -> last-vote-wins updates tally to ans-2.
    let vote_1 = raw_sync_event(
        "$vote-1:example.invalid",
        User::Alice.as_str(),
        "org.matrix.msc3381.poll.response",
        11_000,
        json!({
            "m.relates_to": { "rel_type": "m.reference", "event_id": POLL_EVENT_ID },
            "org.matrix.msc3381.poll.response": { "answers": ["ans-1"] }
        }),
    );
    let vote_2 = raw_sync_event(
        "$vote-2:example.invalid",
        User::Alice.as_str(),
        "org.matrix.msc3381.poll.response",
        12_000,
        json!({
            "m.relates_to": { "rel_type": "m.reference", "event_id": POLL_EVENT_ID },
            "org.matrix.msc3381.poll.response": { "answers": ["ans-2"] }
        }),
    );
    fixture
        .server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(&room_id)
                .add_timeline_event(vote_1)
                .add_timeline_event(vote_2),
        )
        .await;
    fixture
        .wait_for(|event| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::ItemsUpdated { diffs, .. })
                    if diffs.iter().any(|diff| match diff {
                        TimelineDiff::Set { item, .. } => {
                            matches!(&item.id, TimelineItemId::Event { event_id } if event_id == POLL_EVENT_ID)
                                && item.poll.as_ref().is_some_and(|p| {
                                    p.total_votes == Some(1)
                                        && p.own_vote_option_ids == vec!["ans-2"]
                                        && p.options[0].vote_count == Some(0)
                                        && p.options[1].vote_count == Some(1)
                                })
                        }
                        _ => false,
                    })
            )
        })
        .await;

    // Creator ends Alice's poll -> sends org.matrix.msc3381.poll.end with localized
    // fallback text and emits PollEnded.
    Mock::given(method("PUT"))
        .and(path_regex(
            r"/_matrix/client/v3/rooms/.+/send/org\.matrix\.msc3381\.poll\.end/",
        ))
        .and(body_partial_json(json!({
            "org.matrix.msc1767.text": "投票が終了しました。"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "event_id": "$end-1:example.invalid"
        })))
        .expect(1)
        .mount(fixture.server.server())
        .await;
    fixture
        .manager
        .send(TimelineMessage::CommandWithComposerFormatting {
            command: TimelineCommand::EndPoll {
                request_id: fake_rid(813),
                key: fixture.key.clone(),
                poll_event_id: POLL_EVENT_ID.to_owned(),
            },
            formatting_options: ComposerFormattingOptions::default(),
            catalog_locale: CatalogLocale::Ja,
        })
        .await
        .expect("send EndPoll command");
    fixture
        .wait_for(|event| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::PollEnded {
                    request_id,
                    poll_event_id,
                    event_id,
                    ..
                }) if *request_id == fake_rid(813)
                    && poll_event_id == POLL_EVENT_ID
                    && event_id == "$end-1:example.invalid"
            )
        })
        .await;

    // Sync poll end event -> poll locks and subsequent CastVote / EndPoll fail with PollAlreadyEnded.
    let end_ts = MilliSecondsSinceUnixEpoch(15_000u32.into());
    let poll_end = raw_sync_event(
        "$end-1:example.invalid",
        User::Alice.as_str(),
        "org.matrix.msc3381.poll.end",
        end_ts.0.into(),
        json!({
            "m.relates_to": { "rel_type": "m.reference", "event_id": POLL_EVENT_ID },
            "org.matrix.msc3381.poll.end": {},
            "org.matrix.msc1767.text": "Poll ended."
        }),
    );
    fixture
        .server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(&room_id).add_timeline_event(poll_end),
        )
        .await;
    fixture
        .wait_for(|event| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::ItemsUpdated { diffs, .. })
                    if diffs.iter().any(|diff| match diff {
                        TimelineDiff::Set { item, .. } => {
                            matches!(&item.id, TimelineItemId::Event { event_id } if event_id == POLL_EVENT_ID)
                                && item.poll.as_ref().is_some_and(|p| {
                                    p.is_ended && !p.can_vote && !p.can_end && p.options[1].is_winner
                                })
                        }
                        _ => false,
                    })
            )
        })
        .await;

    fixture
        .command(TimelineCommand::CastVote {
            request_id: fake_rid(814),
            key: fixture.key.clone(),
            poll_event_id: POLL_EVENT_ID.to_owned(),
            option_ids: vec!["ans-1".to_owned()],
        })
        .await;
    fixture
        .wait_for(|event| {
            matches!(
                event,
                CoreEvent::OperationFailed {
                    request_id,
                    failure: CoreFailure::TimelineOperationFailed {
                        kind: TimelineFailureKind::PollAlreadyEnded
                    }
                } if *request_id == fake_rid(814)
            )
        })
        .await;

    fixture
        .command(TimelineCommand::EndPoll {
            request_id: fake_rid(815),
            key: fixture.key.clone(),
            poll_event_id: POLL_EVENT_ID.to_owned(),
        })
        .await;
    fixture
        .wait_for(|event| {
            matches!(
                event,
                CoreEvent::OperationFailed {
                    request_id,
                    failure: CoreFailure::TimelineOperationFailed {
                        kind: TimelineFailureKind::PollAlreadyEnded
                    }
                } if *request_id == fake_rid(815)
            )
        })
        .await;

    fixture.stop().await;
}

/// #2519: confirmed own vote `["opt-1"]`, `max_selections = 2`. Clicking
/// `opt-2` sends `["opt-1", "opt-2"]`; that vote fails. The Rust pending
/// selection must fall back to the confirmed vote, so clicking `opt-1` next
/// sends nothing (never-empty) instead of the stale `["opt-2"]`, and a later
/// click on `opt-3` builds on the confirmed `["opt-1"]`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn toggle_poll_option_failed_vote_restores_confirmed_selection() {
    const MULTI_POLL_EVENT_ID: &str = "$poll-multi:example.invalid";
    let mut fixture = Fixture::new(false).await;
    let client = fixture.context.timeline.room().client();
    let room_id = fixture.context.timeline.room().room_id().to_owned();

    let poll = raw_sync_event(
        MULTI_POLL_EVENT_ID,
        User::Bob.as_str(),
        "org.matrix.msc3381.poll.start",
        10_000,
        json!({
            "org.matrix.msc3381.poll.start": {
                "question": { "org.matrix.msc1767.text": "Synthetic multi poll?" },
                "kind": "org.matrix.msc3381.poll.disclosed",
                "max_selections": 2,
                "answers": [
                    { "id": "opt-1", "org.matrix.msc1767.text": "One" },
                    { "id": "opt-2", "org.matrix.msc1767.text": "Two" },
                    { "id": "opt-3", "org.matrix.msc1767.text": "Three" }
                ]
            },
            "org.matrix.msc1767.text": "Synthetic multi poll?"
        }),
    );
    let confirmed_vote = raw_sync_event(
        "$vote-confirmed:example.invalid",
        User::Alice.as_str(),
        "org.matrix.msc3381.poll.response",
        11_000,
        json!({
            "m.relates_to": { "rel_type": "m.reference", "event_id": MULTI_POLL_EVENT_ID },
            "org.matrix.msc3381.poll.response": { "answers": ["opt-1"] }
        }),
    );
    fixture
        .server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(&room_id)
                .add_timeline_event(poll)
                .add_timeline_event(confirmed_vote),
        )
        .await;
    fixture
        .wait_for(|event| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::ItemsUpdated { diffs, .. })
                    if diffs.iter().any(|diff| match diff {
                        TimelineDiff::PushBack { item } | TimelineDiff::Insert { item, .. } | TimelineDiff::Set { item, .. } => {
                            matches!(&item.id, TimelineItemId::Event { event_id } if event_id == MULTI_POLL_EVENT_ID)
                                && item.poll.as_ref().is_some_and(|p| {
                                    p.max_selections == 2 && p.own_vote_option_ids == vec!["opt-1"]
                                })
                        }
                        _ => false,
                    })
            )
        })
        .await;

    // The first vote is rejected by the server; later votes succeed.
    Mock::given(method("PUT"))
        .and(path_regex(
            r"/_matrix/client/v3/rooms/.+/send/org\.matrix\.msc3381\.poll\.response/",
        ))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "errcode": "M_FORBIDDEN",
            "error": "synthetic rejection"
        })))
        .up_to_n_times(1)
        .mount(fixture.server.server())
        .await;
    Mock::given(method("PUT"))
        .and(path_regex(
            r"/_matrix/client/v3/rooms/.+/send/org\.matrix\.msc3381\.poll\.response/",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "event_id": "$vote-after-failure:example.invalid"
        })))
        .mount(fixture.server.server())
        .await;

    let key = fixture.key.clone();
    let toggle = |request: u64, option_id: &str| TimelineCommand::TogglePollOption {
        request_id: fake_rid(request),
        key: key.clone(),
        poll_event_id: MULTI_POLL_EVENT_ID.to_owned(),
        option_id: option_id.to_owned(),
    };

    // Click opt-2: Rust sends ["opt-1", "opt-2"], which fails.
    fixture.command(toggle(901, "opt-2")).await;
    fixture
        .wait_for(|event| {
            matches!(
                event,
                CoreEvent::OperationFailed {
                    request_id,
                    failure: CoreFailure::TimelineOperationFailed { .. }
                } if *request_id == fake_rid(901)
            )
        })
        .await;

    // Click opt-1: the pending ["opt-1", "opt-2"] was dropped, so this would
    // empty the confirmed ["opt-1"]; nothing is sent.
    fixture.command(toggle(902, "opt-1")).await;
    // Click opt-3: builds on the confirmed ["opt-1"].
    fixture.command(toggle(903, "opt-3")).await;
    fixture
        .wait_for(|event| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::PollVoteCast { request_id, .. })
                    if *request_id == fake_rid(903)
            )
        })
        .await;

    let sent: Vec<serde_json::Value> = fixture
        .server
        .server()
        .received_requests()
        .await
        .expect("request recording is enabled")
        .into_iter()
        .filter(|request| {
            request
                .url
                .path()
                .contains("/send/org.matrix.msc3381.poll.response/")
        })
        .map(|request| {
            serde_json::from_slice::<serde_json::Value>(&request.body)
                .expect("poll response body is JSON")["org.matrix.msc3381.poll.response"]["answers"]
                .clone()
        })
        .collect();
    assert_eq!(
        sent,
        vec![json!(["opt-1", "opt-2"]), json!(["opt-1", "opt-3"])],
        "a failed vote must not leave a stale pending selection behind"
    );

    fixture.stop().await;
}
