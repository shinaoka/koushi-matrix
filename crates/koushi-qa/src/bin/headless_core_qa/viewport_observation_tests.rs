use super::*;
use crate::contracts::{ScriptedQaEventSource, withheld_projection_test_item};
use crate::{AccountKey, Duration, TimelineReadStateSync, TimelineUnreadPosition};
use koushi_protocol::event::{TimelineDisplayWindow, TimelineNavigationSnapshot};
use koushi_protocol::ids::{RuntimeConnectionId, TimelineGeneration};
fn cause() -> RequestId {
    RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 2,
    }
}
fn key() -> TimelineKey {
    TimelineKey::room(
        AccountKey("@member:example.invalid".into()),
        "!room:example.invalid",
    )
}
fn initial(cause_request_id: RequestId) -> CoreEvent {
    CoreEvent::Timeline(TimelineEvent::InitialItems {
        request_id: Some(cause()),
        cause_request_id: Some(cause_request_id),
        key: key(),
        actor_generation: 1,
        generation: TimelineGeneration(0),
        items: vec![withheld_projection_test_item(
            "$visible:example.invalid",
            "Synthetic",
        )],
    })
}
fn navigation(window: Option<TimelineDisplayWindow>) -> CoreEvent {
    CoreEvent::Timeline(TimelineEvent::NavigationUpdated {
        key: key(),
        snapshot: Box::new(TimelineNavigationSnapshot {
            display_window: window,
            pending_send_transactions: Vec::new(),
            read_marker_event_id: None,
            read_marker_display_event_id: None,
            first_unread_event_id: None,
            first_unread_display_event_id: None,
            unread_event_count: 0,
            unread_position: TimelineUnreadPosition::None,
            newer_event_count: 0,
            can_jump_to_bottom: false,
            local_viewed_event_id: None,
            server_confirmed_read_event_id: None,
            read_state_sync: TimelineReadStateSync::NotRequested,
        }),
    })
}
fn window(revision: u64) -> TimelineDisplayWindow {
    TimelineDisplayWindow {
        revision,
        first_event_id: Some("$visible:example.invalid".into()),
        last_event_id: Some("$visible:example.invalid".into()),
        reaches_live_end: true,
    }
}
fn observation() -> TimelineViewportObservation {
    TimelineViewportObservation {
        first_visible_event_id: Some("$visible:example.invalid".into()),
        last_visible_event_id: Some("$visible:example.invalid".into()),
        ..Default::default()
    }
}
#[tokio::test]
async fn replay_attaches_current_revision_after_causal_initial_and_metadata() {
    let mut source = ScriptedQaEventSource {
        events: [
            initial(cause()),
            navigation(None),
            navigation(Some(window(7))),
        ]
        .into(),
    };
    let observed = observation_from_replay(
        &mut source,
        &key(),
        cause(),
        observation(),
        QaEventDeadline::after(Duration::from_secs(1)),
    )
    .await
    .unwrap();
    assert_eq!(
        observed.display_window_revision,
        Some(7),
        "None is rejected by the production Room guard"
    );
}

#[tokio::test]
async fn replay_ignores_wrong_cause_then_uses_current_boundaries_after_diffs() {
    let mut wrong = cause();
    wrong.sequence += 1;
    let latest = withheld_projection_test_item("$latest:example.invalid", "Synthetic latest");
    let mut current = window(9);
    current.last_event_id = Some("$latest:example.invalid".into());
    current.reaches_live_end = false;
    let mut source = ScriptedQaEventSource {
        events: [
            initial(wrong),
            navigation(Some(window(1))),
            initial(cause()),
            crate::contracts::withheld_projection_items_updated(key(), latest),
            navigation(Some(window(7))),
            navigation(Some(current)),
        ]
        .into(),
    };
    let mut desired = observation();
    desired.at_bottom = true;
    let observed = observation_from_replay(
        &mut source,
        &key(),
        cause(),
        desired,
        QaEventDeadline::after(Duration::from_secs(1)),
    )
    .await
    .unwrap();
    assert_eq!(observed.display_window_revision, Some(9));
    assert!(!observed.at_bottom, "historical window bottom is not live");
}

#[tokio::test(start_paused = true)]
async fn replay_without_window_metadata_has_one_bounded_deadline() {
    let mut source = ScriptedQaEventSource {
        events: [initial(cause()), navigation(None)].into(),
    };
    let began = tokio::time::Instant::now();
    let error = observation_from_replay(
        &mut source,
        &key(),
        cause(),
        observation(),
        QaEventDeadline::after(Duration::from_secs(1)),
    )
    .await
    .unwrap_err();
    assert_eq!(tokio::time::Instant::now() - began, Duration::from_secs(1));
    assert!(error.contains("timed out"));
    assert!(!error.contains("example.invalid"));
}

#[tokio::test]
async fn replay_rejects_observation_outside_the_committed_display() {
    let mut source = ScriptedQaEventSource {
        events: [initial(cause()), navigation(Some(window(7)))].into(),
    };
    let mut desired = observation();
    desired.first_visible_event_id = Some("$outside:example.invalid".into());
    let error = observation_from_replay(
        &mut source,
        &key(),
        cause(),
        desired,
        QaEventDeadline::after(Duration::from_secs(1)),
    )
    .await
    .unwrap_err();
    assert!(error.contains("outside"));
    assert!(!error.contains("example.invalid"));
}

#[tokio::test]
async fn replay_boundary_skips_metadata_row_without_activity_identity() {
    let mut pending =
        withheld_projection_test_item("$pending-root:example.invalid", "Synthetic pending root");
    pending.display_metadata = Some(koushi_protocol::event::TimelineDisplayMetadata {
        row_id: "synthetic-pending-send".into(),
        kind: koushi_protocol::event::TimelineDisplayKind::Event,
        content_event_id: Some("$pending-root:example.invalid".into()),
        activity_event_id: None,
        display_timestamp_ms: None,
        group_count: 1,
        group_position: 0,
        group_id: None,
    });
    let mut initial = initial(cause());
    if let CoreEvent::Timeline(TimelineEvent::InitialItems { items, .. }) = &mut initial {
        items.insert(0, pending);
    }
    let mut source = ScriptedQaEventSource {
        events: [initial, navigation(Some(window(7)))].into(),
    };
    let observed = observation_from_replay(
        &mut source,
        &key(),
        cause(),
        observation(),
        QaEventDeadline::after(Duration::from_secs(1)),
    )
    .await
    .unwrap();
    assert_eq!(observed.display_window_revision, Some(7));
}

fn room_row(event_id: &str) -> TimelineItem {
    withheld_projection_test_item(event_id, "Synthetic")
}
fn hidden_room_row(event_id: &str) -> TimelineItem {
    let mut item = room_row(event_id);
    item.is_hidden = true;
    item
}

#[test]
fn live_end_observation_reports_the_latest_displayed_row_at_the_bottom() {
    let items = [
        room_row("$older:example.invalid"),
        room_row("$latest:example.invalid"),
        hidden_room_row("$hidden:example.invalid"),
    ];
    let observation = live_end_observation(&items).expect("a displayed row exists");
    assert!(
        observation.at_bottom,
        "a resident room is reported at the bottom so Core shows its live appends"
    );
    assert_eq!(
        observation.first_visible_event_id.as_deref(),
        Some("$latest:example.invalid")
    );
    assert_eq!(
        observation.last_visible_event_id.as_deref(),
        Some("$latest:example.invalid")
    );
}

#[test]
fn live_end_observation_refuses_a_window_without_a_displayed_row() {
    let items = [hidden_room_row("$hidden:example.invalid")];
    assert!(live_end_observation(&items).is_err());
}

#[test]
fn thread_root_premise_refuses_a_root_buried_under_newer_rows() {
    let mut items = vec![room_row("$root:example.invalid")];
    items.extend((0..200).map(|index| room_row(&format!("$seed{index}:example.invalid"))));
    assert_eq!(
        thread_root_premise(&items, "$root:example.invalid"),
        ThreadRootPremise::NotLatest,
        "a root behind 200 newer rows is outside the bottom window that shows the live reply"
    );
}

#[test]
fn thread_root_premise_accepts_the_latest_displayed_row() {
    let items = [
        room_row("$older:example.invalid"),
        room_row("$root:example.invalid"),
        hidden_room_row("$hidden:example.invalid"),
    ];
    assert_eq!(
        thread_root_premise(&items, "$root:example.invalid"),
        ThreadRootPremise::Latest
    );
}

#[test]
fn thread_root_premise_waits_while_the_root_is_a_local_echo() {
    let items = [
        room_row("$older:example.invalid"),
        local_echo_row("txn-root"),
    ];
    assert_eq!(
        thread_root_premise(&items, "$root:example.invalid"),
        ThreadRootPremise::NotYetSynced,
        "a local echo has no event id, so the previous synced row is not a verdict"
    );
}

fn local_echo_row(transaction_id: &str) -> TimelineItem {
    let mut item = room_row("$unused:example.invalid");
    item.id = TimelineItemId::Transaction {
        transaction_id: transaction_id.to_owned(),
    };
    item
}

fn room_initial(cause_request_id: RequestId, items: Vec<TimelineItem>) -> CoreEvent {
    CoreEvent::Timeline(TimelineEvent::InitialItems {
        request_id: Some(cause()),
        cause_request_id: Some(cause_request_id),
        key: key(),
        actor_generation: 1,
        generation: TimelineGeneration(0),
        items,
    })
}

fn room_diffs(diffs: Vec<koushi_protocol::event::TimelineDiff>) -> CoreEvent {
    CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
        key: key(),
        generation: TimelineGeneration(0),
        batch_id: koushi_protocol::ids::TimelineBatchId(1),
        diffs,
    })
}

async fn wait_root(events: Vec<CoreEvent>) -> Result<Vec<TimelineItem>, String> {
    let mut source = ScriptedQaEventSource {
        events: events.into(),
    };
    wait_for_thread_root_latest_row(
        &mut source,
        &key(),
        cause(),
        "$root:example.invalid",
        Duration::from_secs(1),
        Duration::from_secs(1),
    )
    .await
}

/// #2413: the sender's replay still holds its root as a local echo; the
/// premise holds once its sync loop replaces the echo with the synced root.
#[tokio::test]
async fn thread_root_wait_follows_the_local_echo_to_the_synced_root() {
    let items = wait_root(vec![
        room_initial(
            cause(),
            vec![
                room_row("$older:example.invalid"),
                local_echo_row("txn-root"),
            ],
        ),
        room_diffs(vec![koushi_protocol::event::TimelineDiff::Set {
            index: 1,
            item: room_row("$root:example.invalid"),
        }]),
    ])
    .await
    .expect("the synced root becomes the latest displayed row");
    assert_eq!(
        latest_displayed_event_id(&items),
        Some("$root:example.invalid")
    );
}

#[tokio::test]
async fn thread_root_wait_ignores_an_earlier_replay() {
    let mut earlier = cause();
    earlier.sequence -= 1;
    let mut source = ScriptedQaEventSource {
        events: [
            room_initial(
                earlier,
                vec![
                    room_row("$root:example.invalid"),
                    room_row("$newer:example.invalid"),
                ],
            ),
            room_initial(cause(), vec![room_row("$root:example.invalid")]),
        ]
        .into(),
    };
    let items = wait_for_thread_root_latest_row(
        &mut source,
        &key(),
        cause(),
        "$root:example.invalid",
        Duration::from_secs(1),
        Duration::from_secs(1),
    )
    .await
    .expect("the replay for the request is the window under test");
    assert!(
        source.events.is_empty(),
        "the earlier replay was skipped and the causal replay was consumed"
    );
    assert_eq!(items.len(), 1);
    assert_eq!(
        latest_displayed_event_id(&items),
        Some("$root:example.invalid")
    );
}

#[tokio::test(start_paused = true)]
async fn thread_root_wait_refuses_a_synced_root_behind_a_newer_row() {
    let began = tokio::time::Instant::now();
    let error = wait_root(vec![room_initial(
        cause(),
        vec![
            room_row("$root:example.invalid"),
            room_row("$newer:example.invalid"),
        ],
    )])
    .await
    .expect_err("a present root that is not the latest row fails the premise");
    assert_eq!(
        tokio::time::Instant::now() - began,
        Duration::ZERO,
        "NotLatest fails immediately without waiting for the settle timeout"
    );
    assert_eq!(
        error,
        "thread_summary premise failed: the thread root is not the latest displayed room row"
    );
}

#[tokio::test(start_paused = true)]
async fn thread_root_wait_fails_when_the_root_never_syncs() {
    let began = tokio::time::Instant::now();
    let error = wait_root(vec![room_initial(
        cause(),
        vec![
            room_row("$older:example.invalid"),
            local_echo_row("txn-root"),
        ],
    )])
    .await
    .expect_err("the wait is bounded");
    assert_eq!(tokio::time::Instant::now() - began, Duration::from_secs(1));
    assert!(
        error.starts_with("thread_summary premise failed"),
        "{error}"
    );
    assert!(
        error.contains("latest displayed row: position 0 of 2"),
        "{error}"
    );
    assert!(!error.contains("example.invalid"), "{error}");
    assert!(!error.contains("txn-root"), "{error}");
}

fn window_reaching(revision: u64, reaches_live_end: bool) -> TimelineDisplayWindow {
    TimelineDisplayWindow {
        reaches_live_end,
        ..window(revision)
    }
}

#[tokio::test]
async fn return_to_live_waits_past_windows_published_before_the_jump() {
    let mut source = ScriptedQaEventSource {
        events: [
            navigation(Some(window_reaching(7, false))),
            navigation(None),
            navigation(Some(window_reaching(8, true))),
        ]
        .into(),
    };
    assert_eq!(
        wait_for_live_end_window(&mut source, &key(), cause()).await,
        Ok(())
    );
    assert!(source.events.is_empty());
}

#[tokio::test]
async fn return_to_live_reports_its_failed_request() {
    let mut source = ScriptedQaEventSource {
        events: [
            navigation(Some(window_reaching(7, false))),
            CoreEvent::OperationFailed {
                request_id: cause(),
                failure: koushi_protocol::failure::CoreFailure::TimelineOperationFailed {
                    kind: koushi_protocol::failure::TimelineFailureKind::NotSubscribed,
                },
            },
        ]
        .into(),
    };
    assert!(
        wait_for_live_end_window(&mut source, &key(), cause())
            .await
            .is_err()
    );
}
