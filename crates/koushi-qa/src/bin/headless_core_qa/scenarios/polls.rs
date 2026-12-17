//! `polls`: Rust-owned MSC3381 polls (#50) against a disposable local homeserver.
//!
//! Proves the Phase A headless contract end to end with two participants (A & B):
//! - `StartPoll` sends `org.matrix.msc3381.poll.start`, emits `TimelineEvent::PollStarted`,
//!   and projects `TimelineItem.poll` for both creator (`can_end=true`) and member (`can_end=false`).
//! - `CastVote` sends `org.matrix.msc3381.poll.response`, emits `TimelineEvent::PollVoteCast`,
//!   enforces last-vote-wins per voter and dedupe of duplicate selections, and updates live tally.
//! - Non-creator `EndPoll` fails with `TimelineFailureKind::Forbidden`; creator `EndPoll`
//!   sends `org.matrix.msc3381.poll.end`, emits `TimelineEvent::PollEnded`, locks votes,
//!   marks winners, and rejects subsequent `CastVote` and duplicate creator `EndPoll` with
//!   `TimelineFailureKind::PollAlreadyEnded`.
//! - Undisclosed polls hide counts while open (`results_visible=false`, `vote_count=None`,
//!   `total_votes=None`), reveal final counts on end, and never expose per-voter detail.
//!
//! Every printed token and error message is strictly private-data-free.

use koushi_protocol::{
    command::{CoreCommand, TimelineCommand},
    event::{CoreEvent, TimelineDiff, TimelineEvent, TimelineItem, TimelineItemId},
    failure::{CoreFailure, TimelineFailureKind},
    ids::{RequestId, TimelineKey, TimelineKind},
};
use koushi_state::{PollKind, TimelinePoll};

use super::CoreConnection;
use super::cleanup::cleanup_logged_in_runtime;
use super::event_wait::{QaEventDeadline, subscribe_timeline_for_qa, wait_for_invite_in_snapshot};
use super::fixtures::{accept_invite_for_qa, create_room_for_qa, invite_user_for_qa};
use super::participants::{
    QaParticipantLoginGate, QaParticipantLoginOutcome, login_synced_participant_for_qa, qa_data_dir,
};
use super::registry::{EVENT_TIMEOUT, QaConfig};

const SYNTHETIC_ROOM_NAME: &str = "Synthetic Polls Room";
const SYNTHETIC_DISCLOSED_QUESTION: &str = "Synthetic disclosed poll question";
const SYNTHETIC_UNDISCLOSED_QUESTION: &str = "Synthetic undisclosed poll question";

pub(super) async fn run_polls_scenario(config: &QaConfig) -> Result<(), String> {
    let data_dir_a = qa_data_dir("polls-a");
    let QaParticipantLoginOutcome {
        runtime: runtime_a,
        conn: mut conn_a,
        account_key: account_a,
        ..
    } = login_synced_participant_for_qa(
        &config.homeserver,
        data_dir_a,
        &config.user_a,
        &config.password_a,
        "Koushi Polls QA A",
        "polls login A",
        "polls gate A",
        QaParticipantLoginGate::BootstrapNewIdentity,
    )
    .await?;

    let data_dir_b = qa_data_dir("polls-b");
    let participant_b = login_synced_participant_for_qa(
        &config.homeserver,
        data_dir_b,
        &config.user_b,
        &config.password_b,
        "Koushi Polls QA B",
        "polls login B",
        "polls gate B",
        QaParticipantLoginGate::BootstrapNewIdentity,
    )
    .await;

    let QaParticipantLoginOutcome {
        runtime: runtime_b,
        conn: mut conn_b,
        account_key: account_b,
        ..
    } = match participant_b {
        Ok(outcome) => outcome,
        Err(error) => {
            let _ = cleanup_logged_in_runtime(
                conn_a,
                runtime_a,
                account_a,
                "polls cleanup A after B login failure",
            )
            .await;
            return Err(error);
        }
    };

    let flow = run_polls_flow(
        &mut conn_a,
        &account_a,
        &mut conn_b,
        &account_b,
        &config.user_a,
        &config.user_b,
    )
    .await;

    let cleanup_b =
        cleanup_logged_in_runtime(conn_b, runtime_b, account_b, "polls cleanup B").await;
    let cleanup_a =
        cleanup_logged_in_runtime(conn_a, runtime_a, account_a, "polls cleanup A").await;

    flow?;
    cleanup_b?;
    cleanup_a?;
    println!("polls=ok");
    Ok(())
}

async fn run_polls_flow(
    conn_a: &mut CoreConnection,
    account_a: &koushi_protocol::ids::AccountKey,
    conn_b: &mut CoreConnection,
    account_b: &koushi_protocol::ids::AccountKey,
    user_a: &str,
    user_b: &str,
) -> Result<(), String> {
    let room_id = create_room_for_qa(conn_a, SYNTHETIC_ROOM_NAME, false, "polls room").await?;
    invite_user_for_qa(conn_a, &room_id, &account_b.0, "polls invite B").await?;
    wait_for_invite_in_snapshot(conn_b, &room_id, None, "polls B invite received").await?;
    accept_invite_for_qa(conn_b, &room_id, "polls B accept invite").await?;

    let key_a = TimelineKey {
        account_key: account_a.clone(),
        kind: TimelineKind::Room {
            room_id: room_id.clone(),
        },
    };
    let key_b = TimelineKey {
        account_key: account_b.clone(),
        kind: TimelineKind::Room {
            room_id: room_id.clone(),
        },
    };

    let mut items_a = subscribe_timeline_for_qa(conn_a, &key_a, "polls subscribe A").await?;
    let mut items_b = subscribe_timeline_for_qa(conn_b, &key_b, "polls subscribe B").await?;

    // 1. Disclosed poll creation.
    let disclosed_event_id = start_poll(
        conn_a,
        &key_a,
        SYNTHETIC_DISCLOSED_QUESTION,
        vec![
            "Option Alpha".to_owned(),
            "Option Beta".to_owned(),
            "Option Gamma".to_owned(),
        ],
        PollKind::Disclosed,
        1,
        &mut items_a,
        "polls start disclosed",
    )
    .await?;

    let poll_a = wait_for_poll_state(
        conn_a,
        &key_a,
        &mut items_a,
        &disclosed_event_id,
        "polls A sees created disclosed poll",
        |poll| {
            poll.kind == PollKind::Disclosed
                && poll.options.len() == 3
                && poll.results_visible
                && !poll.is_ended
                && poll.can_vote
                && poll.can_end
                && poll.total_votes == Some(0)
        },
    )
    .await?;
    let _poll_b = wait_for_poll_state(
        conn_b,
        &key_b,
        &mut items_b,
        &disclosed_event_id,
        "polls B sees created disclosed poll",
        |poll| {
            poll.kind == PollKind::Disclosed
                && poll.options.len() == 3
                && poll.results_visible
                && !poll.is_ended
                && poll.can_vote
                && !poll.can_end
        },
    )
    .await?;
    let opt_0 = poll_a.options[0].id.clone();
    let opt_1 = poll_a.options[1].id.clone();
    println!("poll_create=ok");

    // 2. Voting: A votes opt_0, then changes to opt_1 (with duplicate option id), then B votes opt_1.
    cast_vote(
        conn_a,
        &key_a,
        &disclosed_event_id,
        vec![opt_0.clone()],
        &mut items_a,
        "polls A first vote",
    )
    .await?;
    wait_for_poll_state(
        conn_a,
        &key_a,
        &mut items_a,
        &disclosed_event_id,
        "polls A observes first vote tally",
        |poll| {
            poll.total_votes == Some(1)
                && poll.own_vote_option_ids == vec![opt_0.clone()]
                && poll.options[0].vote_count == Some(1)
                && poll.options[1].vote_count == Some(0)
        },
    )
    .await?;

    cast_vote(
        conn_a,
        &key_a,
        &disclosed_event_id,
        vec![opt_1.clone(), opt_1.clone()],
        &mut items_a,
        "polls A changed vote deduped",
    )
    .await?;
    wait_for_poll_state(
        conn_a,
        &key_a,
        &mut items_a,
        &disclosed_event_id,
        "polls A observes last-vote-wins tally",
        |poll| {
            poll.total_votes == Some(1)
                && poll.own_vote_option_ids == vec![opt_1.clone()]
                && poll.options[0].vote_count == Some(0)
                && poll.options[1].vote_count == Some(1)
        },
    )
    .await?;

    cast_vote(
        conn_b,
        &key_b,
        &disclosed_event_id,
        vec![opt_1.clone()],
        &mut items_b,
        "polls B vote",
    )
    .await?;
    wait_for_poll_state(
        conn_a,
        &key_a,
        &mut items_a,
        &disclosed_event_id,
        "polls A observes combined tally",
        |poll| {
            poll.total_votes == Some(2)
                && poll.options[0].vote_count == Some(0)
                && poll.options[1].vote_count == Some(2)
                && poll.options[2].vote_count == Some(0)
        },
    )
    .await?;
    println!("poll_vote=ok");

    // 3. Creator-only EndPoll guard + end locking.
    expect_end_poll_failure(
        conn_b,
        &key_b,
        &disclosed_event_id,
        TimelineFailureKind::Forbidden,
        &mut items_b,
        "polls B non-creator end rejected",
    )
    .await?;

    end_poll(
        conn_a,
        &key_a,
        &disclosed_event_id,
        &mut items_a,
        "polls A creator ends disclosed poll",
    )
    .await?;
    wait_for_poll_state(
        conn_a,
        &key_a,
        &mut items_a,
        &disclosed_event_id,
        "polls A observes ended disclosed poll",
        |poll| {
            poll.is_ended
                && !poll.can_vote
                && !poll.can_end
                && poll.total_votes == Some(2)
                && poll.options[1].is_winner
                && !poll.options[0].is_winner
        },
    )
    .await?;
    expect_cast_vote_failure(
        conn_a,
        &key_a,
        &disclosed_event_id,
        vec![opt_0.clone()],
        TimelineFailureKind::PollAlreadyEnded,
        &mut items_a,
        "polls A post-end vote locked",
    )
    .await?;
    expect_end_poll_failure(
        conn_a,
        &key_a,
        &disclosed_event_id,
        TimelineFailureKind::PollAlreadyEnded,
        &mut items_a,
        "polls A duplicate creator end rejected",
    )
    .await?;
    println!("poll_end=ok");

    // 4. Undisclosed poll: hidden counts while open, revealed on end, no voter detail ever.
    let undisclosed_event_id = start_poll(
        conn_a,
        &key_a,
        SYNTHETIC_UNDISCLOSED_QUESTION,
        vec!["Choice One".to_owned(), "Choice Two".to_owned()],
        PollKind::Undisclosed,
        1,
        &mut items_a,
        "polls start undisclosed",
    )
    .await?;
    let undisc_open = wait_for_poll_state(
        conn_a,
        &key_a,
        &mut items_a,
        &undisclosed_event_id,
        "polls A sees open undisclosed poll",
        |poll| {
            poll.kind == PollKind::Undisclosed
                && !poll.results_visible
                && poll.total_votes.is_none()
                && poll.options.iter().all(|opt| opt.vote_count.is_none())
                && poll.can_vote
                && poll.can_end
        },
    )
    .await?;
    wait_for_poll_state(
        conn_b,
        &key_b,
        &mut items_b,
        &undisclosed_event_id,
        "polls B sees open undisclosed poll",
        |poll| poll.kind == PollKind::Undisclosed && !poll.results_visible && poll.can_vote,
    )
    .await?;
    let u_opt_0 = undisc_open.options[0].id.clone();
    let u_opt_1 = undisc_open.options[1].id.clone();

    cast_vote(
        conn_a,
        &key_a,
        &undisclosed_event_id,
        vec![u_opt_0.clone()],
        &mut items_a,
        "polls A undisclosed vote",
    )
    .await?;
    cast_vote(
        conn_b,
        &key_b,
        &undisclosed_event_id,
        vec![u_opt_1.clone()],
        &mut items_b,
        "polls B undisclosed vote",
    )
    .await?;

    let open_after_votes = wait_for_poll_state(
        conn_a,
        &key_a,
        &mut items_a,
        &undisclosed_event_id,
        "polls A sees own vote on open undisclosed poll",
        |poll| {
            !poll.results_visible
                && poll.total_votes.is_none()
                && poll.options.iter().all(|opt| opt.vote_count.is_none())
                && poll.own_vote_option_ids == vec![u_opt_0.clone()]
                && poll.options[0].voted_by_me
        },
    )
    .await?;
    let open_json = serde_json::to_string(&open_after_votes)
        .map_err(|_| "polls: serialize open undisclosed poll failed".to_owned())?;
    if open_json.contains(user_a)
        || open_json.contains(user_b)
        || open_json.contains(&account_a.0)
        || open_json.contains(&account_b.0)
    {
        return Err("polls: undisclosed open projection exposed voter detail".to_owned());
    }

    end_poll(
        conn_a,
        &key_a,
        &undisclosed_event_id,
        &mut items_a,
        "polls A ends undisclosed poll",
    )
    .await?;
    let ended_undisc = wait_for_poll_state(
        conn_a,
        &key_a,
        &mut items_a,
        &undisclosed_event_id,
        "polls A observes ended undisclosed poll results",
        |poll| {
            poll.is_ended
                && poll.results_visible
                && poll.total_votes == Some(2)
                && poll.options[0].vote_count == Some(1)
                && poll.options[1].vote_count == Some(1)
        },
    )
    .await?;
    let ended_json = serde_json::to_string(&ended_undisc)
        .map_err(|_| "polls: serialize ended undisclosed poll failed".to_owned())?;
    if ended_json.contains(user_a)
        || ended_json.contains(user_b)
        || ended_json.contains(&account_a.0)
        || ended_json.contains(&account_b.0)
    {
        return Err("polls: undisclosed ended projection exposed voter detail".to_owned());
    }
    println!("poll_undisclosed=ok");

    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "QA scenario command helper forwarding StartPoll fields"
)]
async fn start_poll(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    question: &str,
    options: Vec<String>,
    kind: PollKind,
    max_selections: u8,
    items: &mut Vec<TimelineItem>,
    label: &str,
) -> Result<String, String> {
    let request_id = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::StartPoll {
        request_id,
        key: key.clone(),
        question: question.to_owned(),
        options,
        kind,
        max_selections,
    }))
    .await
    .map_err(|e| format!("{label}: submit failed: {e}"))?;
    wait_for_poll_started(conn, key, request_id, items, label).await
}

async fn recv_deadline_event(
    deadline: QaEventDeadline,
    conn: &mut CoreConnection,
    label: &str,
) -> Result<CoreEvent, String> {
    match deadline.recv(conn).await {
        Ok(Ok(event)) => Ok(event),
        Ok(Err(_)) => Err(format!("{label}: event stream lagged or closed")),
        Err(_) => Err(format!("{label}: timed out waiting for event")),
    }
}

async fn wait_for_poll_started(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    request_id: RequestId,
    items: &mut Vec<TimelineItem>,
    label: &str,
) -> Result<String, String> {
    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    loop {
        let event = recv_deadline_event(deadline, conn, label).await?;
        apply_timeline_event(key, &event, items);
        match event {
            CoreEvent::Timeline(TimelineEvent::PollStarted {
                request_id: id,
                event_id,
                ..
            }) if id == request_id => return Ok(event_id),
            CoreEvent::OperationFailed {
                request_id: id,
                failure,
            } if id == request_id => {
                return Err(format!("{label}: failed with {failure:?}"));
            }
            _ => {}
        }
    }
}

async fn cast_vote(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    poll_event_id: &str,
    option_ids: Vec<String>,
    items: &mut Vec<TimelineItem>,
    label: &str,
) -> Result<String, String> {
    let request_id = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::CastVote {
        request_id,
        key: key.clone(),
        poll_event_id: poll_event_id.to_owned(),
        option_ids,
    }))
    .await
    .map_err(|e| format!("{label}: submit failed: {e}"))?;

    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    loop {
        let event = recv_deadline_event(deadline, conn, label).await?;
        apply_timeline_event(key, &event, items);
        match event {
            CoreEvent::Timeline(TimelineEvent::PollVoteCast {
                request_id: id,
                event_id,
                ..
            }) if id == request_id => return Ok(event_id),
            CoreEvent::OperationFailed {
                request_id: id,
                failure,
            } if id == request_id => {
                return Err(format!("{label}: failed with {failure:?}"));
            }
            _ => {}
        }
    }
}

async fn end_poll(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    poll_event_id: &str,
    items: &mut Vec<TimelineItem>,
    label: &str,
) -> Result<String, String> {
    let request_id = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::EndPoll {
        request_id,
        key: key.clone(),
        poll_event_id: poll_event_id.to_owned(),
    }))
    .await
    .map_err(|e| format!("{label}: submit failed: {e}"))?;

    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    loop {
        let event = recv_deadline_event(deadline, conn, label).await?;
        apply_timeline_event(key, &event, items);
        match event {
            CoreEvent::Timeline(TimelineEvent::PollEnded {
                request_id: id,
                event_id,
                ..
            }) if id == request_id => return Ok(event_id),
            CoreEvent::OperationFailed {
                request_id: id,
                failure,
            } if id == request_id => {
                return Err(format!("{label}: failed with {failure:?}"));
            }
            _ => {}
        }
    }
}

async fn expect_end_poll_failure(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    poll_event_id: &str,
    expected_kind: TimelineFailureKind,
    items: &mut Vec<TimelineItem>,
    label: &str,
) -> Result<(), String> {
    let request_id = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::EndPoll {
        request_id,
        key: key.clone(),
        poll_event_id: poll_event_id.to_owned(),
    }))
    .await
    .map_err(|e| format!("{label}: submit failed: {e}"))?;
    wait_for_timeline_failure(conn, key, request_id, expected_kind, items, label).await
}

async fn expect_cast_vote_failure(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    poll_event_id: &str,
    option_ids: Vec<String>,
    expected_kind: TimelineFailureKind,
    items: &mut Vec<TimelineItem>,
    label: &str,
) -> Result<(), String> {
    let request_id = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::CastVote {
        request_id,
        key: key.clone(),
        poll_event_id: poll_event_id.to_owned(),
        option_ids,
    }))
    .await
    .map_err(|e| format!("{label}: submit failed: {e}"))?;
    wait_for_timeline_failure(conn, key, request_id, expected_kind, items, label).await
}

async fn wait_for_timeline_failure(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    request_id: RequestId,
    expected_kind: TimelineFailureKind,
    items: &mut Vec<TimelineItem>,
    label: &str,
) -> Result<(), String> {
    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    loop {
        let event = recv_deadline_event(deadline, conn, label).await?;
        apply_timeline_event(key, &event, items);
        match event {
            CoreEvent::OperationFailed {
                request_id: id,
                failure: CoreFailure::TimelineOperationFailed { kind },
            } if id == request_id && kind == expected_kind => return Ok(()),
            CoreEvent::OperationFailed {
                request_id: id,
                failure,
            } if id == request_id => {
                return Err(format!(
                    "{label}: expected {expected_kind:?}, got {failure:?}"
                ));
            }
            CoreEvent::Timeline(
                TimelineEvent::PollEnded { request_id: id, .. }
                | TimelineEvent::PollVoteCast { request_id: id, .. },
            ) if id == request_id => {
                return Err(format!("{label}: unexpectedly succeeded"));
            }
            _ => {}
        }
    }
}

async fn wait_for_poll_state<F>(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    items: &mut Vec<TimelineItem>,
    poll_event_id: &str,
    label: &str,
    predicate: F,
) -> Result<TimelinePoll, String>
where
    F: Fn(&TimelinePoll) -> bool,
{
    if let Some(poll) = find_poll(items, poll_event_id)
        && predicate(&poll)
    {
        return Ok(poll);
    }
    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    loop {
        let event = recv_deadline_event(deadline, conn, label).await?;
        apply_timeline_event(key, &event, items);
        if let Some(poll) = find_poll(items, poll_event_id)
            && predicate(&poll)
        {
            return Ok(poll);
        }
    }
}

fn find_poll(items: &[TimelineItem], poll_event_id: &str) -> Option<TimelinePoll> {
    items.iter().rev().find_map(|item| {
        if matches!(&item.id, TimelineItemId::Event { event_id } if event_id == poll_event_id) {
            item.poll.clone()
        } else {
            None
        }
    })
}

fn apply_timeline_event(key: &TimelineKey, event: &CoreEvent, items: &mut Vec<TimelineItem>) {
    match event {
        CoreEvent::Timeline(TimelineEvent::InitialItems {
            key: event_key,
            items: initial,
            ..
        }) if event_key == key => {
            *items = initial.clone();
        }
        CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
            key: event_key,
            diffs,
            ..
        }) if event_key == key => {
            for diff in diffs {
                match diff {
                    TimelineDiff::Reset { items: next } => *items = next.clone(),
                    TimelineDiff::Clear => items.clear(),
                    TimelineDiff::PushFront { item } => items.insert(0, item.clone()),
                    TimelineDiff::PushBack { item } => items.push(item.clone()),
                    TimelineDiff::Insert { index, item } => {
                        let idx = (*index).min(items.len());
                        items.insert(idx, item.clone());
                    }
                    TimelineDiff::Set { index, item } => {
                        if let Some(slot) = items.get_mut(*index) {
                            *slot = item.clone();
                        }
                    }
                    TimelineDiff::Remove { index } => {
                        if *index < items.len() {
                            items.remove(*index);
                        }
                    }
                    TimelineDiff::Truncate { length } => items.truncate(*length),
                }
            }
        }
        _ => {}
    }
}
