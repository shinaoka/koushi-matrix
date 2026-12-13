//! A headless renderer reports facts against the same published window as React.
use super::event_wait::{QaEventDeadline, QaEventSource};
use super::registry::EVENT_TIMEOUT;
use super::{
    CoreCommand, CoreConnection, CoreEvent, RequestId, TimelineCommand, TimelineEvent,
    TimelineItem, TimelineItemId, TimelineKey, TimelineViewportObservation,
};
use koushi_protocol::ids::TimelineGeneration;
use std::time::Duration;

pub(super) async fn fresh_viewport_observation_for_qa(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    observation: TimelineViewportObservation,
) -> Result<TimelineViewportObservation, String> {
    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    let cause = admit_replay(conn, key, &deadline).await?;
    observation_from_replay(conn, key, cause, observation, deadline).await
}

/// Requests the replay of the window a renderer would observe.
async fn admit_replay(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    deadline: &QaEventDeadline,
) -> Result<RequestId, String> {
    let cause = conn.next_request_id();
    tokio::time::timeout_at(
        deadline.instant,
        conn.command(CoreCommand::Timeline(TimelineCommand::Subscribe {
            request_id: cause,
            key: key.clone(),
            initial_backfill: koushi_protocol::command::InitialBackfillPolicy::Disabled,
        })),
    )
    .await
    .map_err(|_| "QA viewport replay admission timed out".to_owned())?
    .map_err(|_| "QA viewport replay admission failed".to_owned())?;
    Ok(cause)
}

async fn live_end_observation_for_qa(
    conn: &mut CoreConnection,
    key: &TimelineKey,
) -> Result<TimelineViewportObservation, String> {
    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    let cause = admit_replay(conn, key, &deadline).await?;
    observation_from_replay_with(conn, key, cause, deadline, live_end_observation).await
}

/// #2374: a room draws a thread reply as its own row at its chronological
/// position, and Core shows a live appended row only to a renderer that
/// reported the room at the bottom (#1654). A headless participant that keeps
/// a room resident reports it at the live end as the app's renderer does: the
/// latest displayed row is the visible span.
pub(super) fn live_end_observation(
    room_items: &[TimelineItem],
) -> Result<TimelineViewportObservation, String> {
    let latest = latest_displayed_event_id(room_items)
        .ok_or_else(|| "QA live-end viewport: the room window has no displayed row".to_owned())?;
    Ok(TimelineViewportObservation {
        first_visible_event_id: Some(latest.to_owned()),
        last_visible_event_id: Some(latest.to_owned()),
        at_bottom: true,
        ..Default::default()
    })
}

/// Brings `key` to its live end the way the app's jump-to-latest does, then
/// reports it there through the same replayed window React observes (see
/// [`live_end_observation`]). A window that earlier pages extended backward no
/// longer reaches the live end, so the report alone would be refused; a room
/// actor this replay first creates, or rows that arrive before the jump took
/// effect, can leave the window short of the live end once, so the jump is
/// repeated a bounded number of times.
pub(super) async fn report_live_end_viewport_for_qa(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    label: &str,
) -> Result<(), String> {
    const ATTEMPTS: usize = 3;
    for _ in 0..ATTEMPTS {
        let request_id = conn.next_request_id();
        conn.command(CoreCommand::Timeline(TimelineCommand::ReturnToLive {
            request_id,
            key: key.clone(),
        }))
        .await
        .map_err(|_| format!("{label}: return to live submission failed"))?;
        wait_for_live_end_window(conn, key, request_id)
            .await
            .map_err(|error| format!("{label}: {error}"))?;
        let observation = live_end_observation_for_qa(conn, key)
            .await
            .map_err(|error| format!("{label}: {error}"))?;
        if !observation.at_bottom {
            continue;
        }
        let request_id = conn.next_request_id();
        return conn
            .command(CoreCommand::Timeline(TimelineCommand::ObserveViewport {
                request_id,
                key: key.clone(),
                observation,
            }))
            .await
            .map_err(|_| format!("{label}: live-end viewport submission failed"));
    }
    Err(format!(
        "{label}: the replayed room window did not reach the live end after {ATTEMPTS} returns to live"
    ))
}

/// Waits until the window published for `key` reaches the live end, or the
/// return to live `request_id` failed. The jump is applied by the room actor
/// behind its mailbox, so a replay requested right after it can still serve the
/// window from before the jump.
async fn wait_for_live_end_window<S: QaEventSource + ?Sized>(
    source: &mut S,
    key: &TimelineKey,
    request_id: RequestId,
) -> Result<(), String> {
    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    loop {
        let event = deadline
            .recv(source)
            .await
            .map_err(|_| "QA return to live timed out".to_owned())?
            .map_err(|_| "QA return to live stream closed or lagged".to_owned())?;
        match event {
            CoreEvent::Timeline(TimelineEvent::NavigationUpdated {
                key: event_key,
                snapshot,
            }) if event_key == *key
                && snapshot
                    .display_window
                    .as_ref()
                    .is_some_and(|window| window.reaches_live_end) =>
            {
                return Ok(());
            }
            CoreEvent::OperationFailed {
                request_id: failed, ..
            } if failed == request_id => {
                return Err("QA return to live failed".to_owned());
            }
            _ => {}
        }
    }
}

const THREAD_ROOT_NOT_LATEST: &str =
    "thread_summary premise failed: the thread root is not the latest displayed room row";

/// #2374: the thread stage asserts the root's summary and the live reply row
/// in one room window; a reader at the bottom sees both only when the root is
/// the room's latest displayed row when the thread starts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ThreadRootPremise {
    /// The synced root is the latest displayed row.
    Latest,
    /// The window does not show the synced root yet: the sender's own root is
    /// still a local echo (no event id) until its sync loop delivers the remote
    /// echo.
    NotYetSynced,
    /// The synced root is displayed but a newer row follows it.
    NotLatest,
}

fn thread_root_premise(room_items: &[TimelineItem], root_event_id: &str) -> ThreadRootPremise {
    if latest_displayed_event_id(room_items) == Some(root_event_id) {
        ThreadRootPremise::Latest
    } else if room_items
        .iter()
        .any(|item| event_id(item) == Some(root_event_id))
    {
        ThreadRootPremise::NotLatest
    } else {
        ThreadRootPremise::NotYetSynced
    }
}

/// #2413: the sender's send flow completes on its local echo and the HTTP
/// send response, before its own sync loop replaces the echo with the synced
/// event. Follows the room window replayed for `cause` (and its live diffs)
/// until the synced root is the latest displayed row, so the premise check and
/// the main read receipt anchored on the root both see it in the loaded
/// timeline. Fails when the synced root is displayed behind a newer row, or
/// when it does not arrive within `settle_timeout` after the replay.
pub(super) async fn wait_for_thread_root_latest_row<S: QaEventSource + ?Sized>(
    source: &mut S,
    key: &TimelineKey,
    cause: RequestId,
    root_event_id: &str,
    replay_timeout: Duration,
    settle_timeout: Duration,
) -> Result<Vec<TimelineItem>, String> {
    let mut deadline = QaEventDeadline::after(replay_timeout);
    let mut replayed = false;
    let mut represented: Option<(TimelineGeneration, Vec<TimelineItem>)> = None;
    loop {
        let event = match deadline.recv(source).await {
            Ok(Ok(event)) => event,
            Ok(Err(lag)) => {
                return Err(format!(
                    "thread_summary premise: A's room event stream lagged (skipped={})",
                    lag.skipped
                ));
            }
            Err(_) if !replayed => {
                return Err(
                    "thread_summary premise: timed out waiting for A's room window replay"
                        .to_owned(),
                );
            }
            Err(_) => {
                let latest = match represented.as_ref() {
                    Some((_, items)) => {
                        match items.iter().rposition(|item| event_id(item).is_some()) {
                            Some(index) => format!("position {index} of {}", items.len()),
                            None => format!("none (window_rows={})", items.len()),
                        }
                    }
                    None => "none (no active window)".to_owned(),
                };
                return Err(format!(
                    "thread_summary premise failed: A's room window did not show the synced \
                     thread root within {}s (latest displayed row: {latest})",
                    settle_timeout.as_secs()
                ));
            }
        };
        match event {
            CoreEvent::Timeline(TimelineEvent::InitialItems {
                key: event_key,
                cause_request_id,
                generation,
                items,
                ..
            }) if event_key == *key => {
                if cause_request_id == Some(cause) && !replayed {
                    replayed = true;
                    deadline = QaEventDeadline::after(settle_timeout);
                } else if !replayed {
                    // A replay for an earlier request: not the window under test.
                    continue;
                }
                represented = Some((generation, items));
            }
            CoreEvent::Timeline(TimelineEvent::ResyncRequired { key: event_key, .. })
                if event_key == *key =>
            {
                represented = None;
                continue;
            }
            CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                key: event_key,
                generation,
                diffs,
                ..
            }) if event_key == *key => {
                let Some((current_generation, items)) = represented.as_mut() else {
                    continue;
                };
                if *current_generation != generation {
                    represented = None;
                    continue;
                }
                for diff in &diffs {
                    super::scenario_timeline::apply_timeline_diff(items, diff);
                }
            }
            CoreEvent::OperationFailed { request_id, .. } if request_id == cause => {
                return Err("thread_summary premise: A's room window replay failed".to_owned());
            }
            _ => continue,
        }
        let Some((_, items)) = represented.as_ref() else {
            continue;
        };
        match thread_root_premise(items, root_event_id) {
            ThreadRootPremise::Latest => return Ok(items.clone()),
            ThreadRootPremise::NotLatest => return Err(THREAD_ROOT_NOT_LATEST.to_owned()),
            ThreadRootPremise::NotYetSynced => {}
        }
    }
}

fn latest_displayed_event_id(items: &[TimelineItem]) -> Option<&str> {
    items.iter().rev().find_map(event_id)
}

fn event_id(item: &TimelineItem) -> Option<&str> {
    if item.is_hidden {
        return None;
    }
    match &item.display_metadata {
        Some(metadata) => metadata.activity_event_id.as_deref(),
        None => match &item.id {
            TimelineItemId::Event { event_id } => Some(event_id.as_str()),
            _ => None,
        },
    }
}

async fn observation_from_replay<S: QaEventSource + ?Sized>(
    source: &mut S,
    key: &TimelineKey,
    cause: RequestId,
    observation: TimelineViewportObservation,
    deadline: QaEventDeadline,
) -> Result<TimelineViewportObservation, String> {
    observation_from_replay_with(source, key, cause, deadline, |_| Ok(observation.clone())).await
}

/// Like [`observation_from_replay`], with the observation built from the
/// replayed window itself, so it names rows of the window it is reported on.
async fn observation_from_replay_with<S: QaEventSource + ?Sized>(
    source: &mut S,
    key: &TimelineKey,
    cause: RequestId,
    deadline: QaEventDeadline,
    mut build: impl FnMut(&[TimelineItem]) -> Result<TimelineViewportObservation, String>,
) -> Result<TimelineViewportObservation, String> {
    let mut represented = None;
    loop {
        let event = deadline
            .recv(source)
            .await
            .map_err(|_| "QA viewport replay timed out".to_owned())?
            .map_err(|_| "QA viewport replay stream closed or lagged".to_owned())?;
        match event {
            CoreEvent::Timeline(TimelineEvent::InitialItems {
                key: event_key,
                cause_request_id: Some(request),
                generation,
                actor_generation,
                items,
                ..
            }) if event_key == *key && request == cause => {
                represented = Some((generation, actor_generation, items));
            }
            CoreEvent::Timeline(TimelineEvent::InitialItems { key: event_key, .. })
            | CoreEvent::Timeline(TimelineEvent::ResyncRequired { key: event_key, .. })
                if event_key == *key =>
            {
                represented = None;
            }
            CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                key: event_key,
                generation,
                diffs,
                ..
            }) if event_key == *key => {
                if let Some((current_generation, _, items)) = represented.as_mut() {
                    if *current_generation != generation {
                        represented = None;
                        continue;
                    }
                    for diff in &diffs {
                        super::scenario_timeline::apply_timeline_diff(items, diff);
                    }
                }
            }
            CoreEvent::Timeline(TimelineEvent::NavigationUpdated {
                key: event_key,
                snapshot,
            }) if event_key == *key => {
                let (Some((generation, actor_generation, items)), Some(window)) =
                    (represented.as_ref(), snapshot.display_window.as_ref())
                else {
                    continue;
                };
                if items.iter().find_map(event_id) != window.first_event_id.as_deref()
                    || items.iter().rev().find_map(event_id) != window.last_event_id.as_deref()
                {
                    continue;
                }
                let mut observation = build(items)?;
                if [
                    &observation.first_visible_event_id,
                    &observation.last_visible_event_id,
                ]
                .into_iter()
                .flatten()
                .any(|id| !items.iter().any(|item| event_id(item) == Some(id.as_str())))
                {
                    return Err(
                        "QA viewport target is outside the replayed display window".to_owned()
                    );
                }
                if !observation.settled_thread_reply_event_ids.is_empty() {
                    observation.settled_thread_reply_generation = Some(generation.0);
                    observation.settled_thread_reply_actor_generation = Some(*actor_generation);
                }
                observation.display_window_revision = Some(window.revision);
                observation.at_bottom &= window.reaches_live_end;
                return Ok(observation);
            }
            CoreEvent::OperationFailed { request_id, .. } if request_id == cause => {
                return Err("QA viewport replay failed".to_owned());
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "viewport_observation_tests.rs"]
mod tests;
