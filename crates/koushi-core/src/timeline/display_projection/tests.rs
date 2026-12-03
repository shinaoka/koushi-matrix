use std::collections::HashMap;

use koushi_state::{AppAction, TimelineThreadRootOrder};

use tokio::sync::mpsc;

use koushi_protocol::event::{
    TimelineDiff, TimelineItem, TimelineItemId, TimelineMediaKind, TimelineSendState,
    TimelineViewportObservation,
};

use super::super::item_projection::timeline_item_event_id;
use super::super::navigation::ROOM_REPLAY_INITIAL_ITEMS_MAX;
use super::super::test_support::{
    replacement_generation_fixture, room_key, thread_key, timeline_item, timeline_media_item,
};
use super::{
    DisplayProjectionBatch, DisplayProjectionContext, DisplayProjectionState,
    apply_timeline_diffs_to_display_items, apply_timeline_diffs_to_items,
    commit_sdk_batch_for_generation, project_sdk_batch,
};

#[test]
fn pending_send_converges_to_local_and_remote_echo_without_an_empty_projection() {
    let seed = timeline_item("$seed:test", Some("seed"), "@sender:test", false);
    let mut canonical_items = vec![seed];
    let mut projection = DisplayProjectionState::from_canonical_window(&canonical_items, 0..1);
    let mut pending = timeline_item(
        "$placeholder:test",
        Some("pending body"),
        "@sender:test",
        false,
    );
    pending.id = TimelineItemId::Transaction {
        transaction_id: "client-transaction".to_owned(),
    };
    pending.send_state = Some(TimelineSendState::Sending);

    let inserted = projection.replace_pending(
        vec![pending.clone()],
        Default::default(),
        &DisplayProjectionContext::bounded_live_edge(),
    );
    assert!(!inserted.is_empty());
    assert_eq!(
        projection.display_items().last().map(|item| &item.id),
        Some(&pending.id)
    );

    pending.id = TimelineItemId::Transaction {
        transaction_id: "sdk-transaction".to_owned(),
    };
    projection.set_pending_inputs(Vec::new(), Default::default());
    let local = project_sdk_batch(
        &mut canonical_items,
        &mut projection,
        &[TimelineDiff::PushBack {
            item: pending.clone(),
        }],
        &DisplayProjectionContext::bounded_live_edge(),
    );
    assert!(
        local
            .display_diffs
            .iter()
            .all(|diff| !matches!(diff, TimelineDiff::Remove { .. } | TimelineDiff::Clear))
    );
    assert_eq!(projection.display_items().len(), 2);
    assert_eq!(projection.display_items()[1].id, pending.id);

    let event_id = "$remote:test";
    let mut sent_fallback = pending;
    sent_fallback.id = TimelineItemId::Event {
        event_id: event_id.to_owned(),
    };
    sent_fallback.send_state = Some(TimelineSendState::Sent);
    let mut canonical_items = vec![timeline_item(
        "$seed:test",
        Some("seed"),
        "@sender:test",
        false,
    )];
    let mut projection = DisplayProjectionState::from_canonical_window(&canonical_items, 0..1);
    projection.replace_pending(
        vec![sent_fallback.clone()],
        ["sdk-transaction".to_owned()].into_iter().collect(),
        &DisplayProjectionContext::bounded_live_edge(),
    );
    let mut remote = sent_fallback;
    remote.body = Some("canonical remote body".to_owned());
    remote.send_state = None;
    projection.set_pending_inputs(Vec::new(), Default::default());
    let converged = project_sdk_batch(
        &mut canonical_items,
        &mut projection,
        &[TimelineDiff::PushBack {
            item: remote.clone(),
        }],
        &DisplayProjectionContext::bounded_live_edge(),
    );
    assert!(
        converged
            .display_diffs
            .iter()
            .all(|diff| !matches!(diff, TimelineDiff::Remove { .. } | TimelineDiff::Clear))
    );
    assert_eq!(projection.display_items().len(), 2);
    assert_eq!(projection.display_items()[1].id, remote.id);
    assert_eq!(projection.display_items()[1].body, remote.body);
    assert_eq!(projection.display_items()[1].send_state, None);

    let mut delayed_local = timeline_item(
        "$delayed-placeholder:test",
        Some("pending body"),
        "@sender:test",
        false,
    );
    delayed_local.id = TimelineItemId::Transaction {
        transaction_id: "sdk-transaction".to_owned(),
    };
    delayed_local.send_state = Some(TimelineSendState::Sending);
    projection.set_pending_inputs(
        Vec::new(),
        ["sdk-transaction".to_owned()].into_iter().collect(),
    );
    project_sdk_batch(
        &mut canonical_items,
        &mut projection,
        &[TimelineDiff::PushBack {
            item: delayed_local,
        }],
        &DisplayProjectionContext::bounded_live_edge(),
    );
    assert_eq!(projection.display_items().len(), 2);
    assert!(projection.display_items().iter().all(|item| {
        !matches!(
            &item.id,
            TimelineItemId::Transaction { transaction_id }
                if transaction_id == "sdk-transaction"
        )
    }));
}

#[test]
fn send_error_reprojects_a_canonical_transaction_with_its_failure_state() {
    let mut transaction = timeline_item(
        "$transaction:test",
        Some("offline body"),
        "@sender:test",
        false,
    );
    transaction.id = TimelineItemId::Transaction {
        transaction_id: "sdk-transaction".to_owned(),
    };
    transaction.send_state = Some(TimelineSendState::Sending);
    let canonical_items = vec![transaction];
    let mut projection = DisplayProjectionState::from_canonical_window(&canonical_items, 0..1);
    let send_statuses = HashMap::from([(
        "sdk-transaction".to_owned(),
        TimelineSendState::NotSent {
            reason: koushi_protocol::event::TimelineSendFailureReason::Recoverable,
        },
    )]);
    let context = DisplayProjectionContext::bounded_live_edge().with_send_states(&send_statuses);

    let diffs = projection.reproject(&context);

    assert!(matches!(diffs.as_slice(), [TimelineDiff::Set { .. }]));
    assert_eq!(
        projection.display_items()[0].send_state,
        Some(TimelineSendState::NotSent {
            reason: koushi_protocol::event::TimelineSendFailureReason::Recoverable,
        })
    );
}

#[test]
fn sdk_canonical_indices_project_to_bounded_display_and_converge_local_echo() {
    let mut canonical_items = synthetic_projection_items(9_039);
    let mut transaction = timeline_item(
        "$transaction-placeholder:test",
        Some("synthetic local echo"),
        "@sender:test",
        false,
    );
    transaction.id = TimelineItemId::Transaction {
        transaction_id: "transaction:test".to_owned(),
    };
    canonical_items.push(transaction);

    let window_start = canonical_items.len() - ROOM_REPLAY_INITIAL_ITEMS_MAX;
    let mut projection = DisplayProjectionState::from_canonical_window(
        &canonical_items,
        window_start..canonical_items.len(),
    );
    let mut desktop_model = projection.display_items().to_vec();
    let confirmed = timeline_item(
        "$confirmed:test",
        Some("synthetic confirmed event"),
        "@sender:test",
        false,
    );

    for canonical_diffs in [
        vec![TimelineDiff::Set {
            index: 9_039,
            item: confirmed.clone(),
        }],
        vec![
            TimelineDiff::Remove { index: 9_039 },
            TimelineDiff::PushBack {
                item: confirmed.clone(),
            },
        ],
    ] {
        let projected = project_sdk_batch(
            &mut canonical_items,
            &mut projection,
            &canonical_diffs,
            &DisplayProjectionContext::bounded_live_edge(),
        );
        apply_timeline_diffs_to_items(&mut desktop_model, &projected.display_diffs);

        assert!(!projected.used_reset_fallback);
        assert_eq!(desktop_model, projection.display_items());
        assert!(
            projection
                .display_items()
                .iter()
                .all(|item| !matches!(item.id, TimelineItemId::Transaction { .. }))
        );
        assert_eq!(
            projection
                .display_items()
                .iter()
                .filter(|item| timeline_item_event_id(item) == Some("$confirmed:test"))
                .count(),
            1
        );
    }
}

fn synthetic_projection_items(count: usize) -> Vec<TimelineItem> {
    (0..count)
        .map(|index| {
            timeline_item(
                &format!("$canonical-{index}:test"),
                Some("synthetic"),
                "@sender:test",
                false,
            )
        })
        .collect()
}

fn historical_display_projection_context() -> DisplayProjectionContext {
    DisplayProjectionContext {
        own_avatar: None,
        room_window: false,
        viewport: TimelineViewportObservation::default(),
        max_live_edge_items: None,
        include_append: true,
        project_thread_roots: true,
        thread_root_order: TimelineThreadRootOrder::RootEvent,
        thread_roots: Vec::new(),
        send_states: Default::default(),
    }
}

fn deep_display_projection_fixture() -> (Vec<TimelineItem>, DisplayProjectionState) {
    let canonical_items = synthetic_projection_items(9_040);
    let start = canonical_items.len() - ROOM_REPLAY_INITIAL_ITEMS_MAX;
    let state = DisplayProjectionState::from_canonical_window(
        &canonical_items,
        start..canonical_items.len(),
    );
    (canonical_items, state)
}

fn additive_display_payload_visit_bound(batch_len: usize) -> usize {
    ROOM_REPLAY_INITIAL_ITEMS_MAX
        .saturating_add(batch_len)
        .saturating_mul(2)
}

fn expected_log_display_structural_visit_bound(
    represented_width: usize,
    batch_len: usize,
) -> usize {
    let represented_nodes = represented_width
        .saturating_add(batch_len.saturating_mul(3))
        .saturating_add(2);
    let expected_log =
        usize::BITS.saturating_sub(represented_nodes.max(1).leading_zeros()) as usize;
    represented_width
        .saturating_mul(4)
        .saturating_add(
            batch_len
                .saturating_mul(expected_log.max(1))
                .saturating_mul(48),
        )
        .saturating_add(256)
}

fn assert_display_projection_converges(
    display_before: Vec<TimelineItem>,
    projection: &DisplayProjectionBatch,
) {
    let mut desktop_model = display_before;
    apply_timeline_diffs_to_items(&mut desktop_model, &projection.display_diffs);
    assert_eq!(desktop_model, projection.display_after);
}

fn displayed(item: &TimelineItem) -> TimelineItem {
    super::decorate_event_item(item).expect("test item must be displayable")
}

#[test]
fn display_projection_retains_duplicate_identity_until_its_last_owner_is_removed() {
    let first_owner = timeline_item("$duplicate:test", Some("first"), "@sender:test", false);
    let neighbor = timeline_item("$neighbor:test", Some("neighbor"), "@sender:test", false);
    let second_owner = timeline_item("$duplicate:test", Some("second"), "@sender:test", false);
    let mut canonical_items = vec![first_owner, neighbor.clone(), second_owner.clone()];
    let mut state =
        DisplayProjectionState::from_canonical_window(&canonical_items, 0..canonical_items.len());
    let display_before = state.display_items().to_vec();

    let projection = project_sdk_batch(
        &mut canonical_items,
        &mut state,
        &[TimelineDiff::Remove { index: 0 }],
        &historical_display_projection_context(),
    );

    assert!(!projection.used_reset_fallback);
    assert_display_projection_converges(display_before, &projection);
    assert_eq!(
        state.display_items(),
        &[displayed(&neighbor), displayed(&second_owner)]
    );
    assert_eq!(
        state
            .display_items()
            .iter()
            .filter(|item| timeline_item_event_id(item) == Some("$duplicate:test"))
            .count(),
        1
    );
}

#[test]
fn display_projection_media_duplicate_keeps_indexed_confirmation_in_display_space() {
    let owner = timeline_media_item(
        "$media-owner:test",
        "@sender:test",
        None,
        1,
        "owner.png",
        TimelineMediaKind::Image,
    );
    let duplicate = timeline_media_item(
        "$media-owner:test",
        "@sender:test",
        None,
        2,
        "duplicate.png",
        TimelineMediaKind::Image,
    );
    let neighbor = timeline_item("$neighbor:test", Some("neighbor"), "@sender:test", false);
    let mut transaction = timeline_media_item(
        "$transaction-placeholder:test",
        "@sender:test",
        None,
        3,
        "upload.png",
        TimelineMediaKind::Image,
    );
    transaction.id = TimelineItemId::Transaction {
        transaction_id: "media-transaction:test".to_owned(),
    };
    let confirmed = timeline_media_item(
        "$confirmed-media:test",
        "@sender:test",
        None,
        4,
        "confirmed.png",
        TimelineMediaKind::Image,
    );
    let mut canonical_items = vec![owner.clone(), neighbor.clone(), transaction];
    let mut state =
        DisplayProjectionState::from_canonical_window(&canonical_items, 0..canonical_items.len());
    let display_before = state.display_items().to_vec();

    let projection = project_sdk_batch(
        &mut canonical_items,
        &mut state,
        &[
            TimelineDiff::Insert {
                index: 1,
                item: duplicate,
            },
            TimelineDiff::Set {
                index: 3,
                item: confirmed.clone(),
            },
        ],
        &historical_display_projection_context(),
    );

    assert_display_projection_converges(display_before, &projection);
    assert_eq!(
        state.display_items(),
        &[
            displayed(&owner),
            displayed(&neighbor),
            displayed(&confirmed)
        ]
    );
    assert_eq!(
        state
            .display_items()
            .iter()
            .filter(|item| timeline_item_event_id(item) == Some("$media-owner:test"))
            .count(),
        1
    );
    assert!(
        state
            .display_items()
            .iter()
            .all(|item| !matches!(item.id, TimelineItemId::Transaction { .. }))
    );
    assert_eq!(
        state
            .display_items()
            .last()
            .and_then(|item| item.media.as_ref())
            .map(|media| media.filename.as_str()),
        Some("confirmed.png")
    );
}

#[test]
fn display_projection_ignores_out_of_window_index_mutations() {
    let mut canonical_items = synthetic_projection_items(200);
    let mut state = DisplayProjectionState::from_canonical_window(&canonical_items, 50..100);
    let display_before = state.display_items().to_vec();
    let replacement = timeline_item(
        "$replacement:test",
        Some("replacement"),
        "@sender:test",
        false,
    );
    let inserted = timeline_item("$inserted:test", Some("inserted"), "@sender:test", false);

    let projection = project_sdk_batch(
        &mut canonical_items,
        &mut state,
        &[
            TimelineDiff::Set {
                index: 10,
                item: replacement,
            },
            TimelineDiff::Remove { index: 10 },
            TimelineDiff::Insert {
                index: 10,
                item: inserted,
            },
            TimelineDiff::Truncate { length: 150 },
        ],
        &historical_display_projection_context(),
    );

    assert!(!projection.used_reset_fallback);
    assert_display_projection_converges(display_before.clone(), &projection);
    assert_eq!(projection.display_after, display_before);
}

#[test]
fn display_projection_includes_boundary_adjacent_insert() {
    let mut canonical_items = synthetic_projection_items(200);
    let mut state = DisplayProjectionState::from_canonical_window(&canonical_items, 50..100);
    let display_before = state.display_items().to_vec();
    let boundary = timeline_item("$boundary:test", Some("boundary"), "@sender:test", false);

    let projection = project_sdk_batch(
        &mut canonical_items,
        &mut state,
        &[TimelineDiff::Insert {
            index: 50,
            item: boundary.clone(),
        }],
        &historical_display_projection_context(),
    );

    assert!(!projection.used_reset_fallback);
    assert_display_projection_converges(display_before, &projection);
    assert_eq!(state.display_items().first(), Some(&displayed(&boundary)));
}

#[test]
fn display_projection_live_edge_push_back_stays_bounded() {
    let mut canonical_items = synthetic_projection_items(200);
    let mut state = DisplayProjectionState::from_canonical_window(&canonical_items, 80..200);
    let display_before = state.display_items().to_vec();
    let live = timeline_item("$live:test", Some("live"), "@sender:test", false);

    let projection = project_sdk_batch(
        &mut canonical_items,
        &mut state,
        &[TimelineDiff::PushBack { item: live.clone() }],
        &DisplayProjectionContext::bounded_live_edge(),
    );

    assert!(!projection.used_reset_fallback);
    assert_display_projection_converges(display_before, &projection);
    assert_eq!(state.display_items().len(), ROOM_REPLAY_INITIAL_ITEMS_MAX);
    assert_eq!(state.display_items().last(), Some(&displayed(&live)));
    assert_eq!(
        state
            .display_items()
            .first()
            .and_then(timeline_item_event_id),
        Some("$canonical-81:test")
    );
}

#[test]
fn display_projection_live_edge_backfill_fills_an_underfilled_window() {
    // A short room is at the bottom and near the top at once, so its backward
    // page arrives under the bounded live-edge context. Core reports that page
    // as an expected prepend; dropping it leaves the desktop request epoch open.
    let mut canonical_items = synthetic_projection_items(12);
    let mut state = DisplayProjectionState::from_canonical_window(&canonical_items, 0..12);
    let display_before = state.display_items().to_vec();
    let diffs = (0..50)
        .map(|index| TimelineDiff::PushFront {
            item: timeline_item(
                &format!("$older-{index}:test"),
                Some("older"),
                "@sender:test",
                false,
            ),
        })
        .collect::<Vec<_>>();

    let projection = project_sdk_batch(
        &mut canonical_items,
        &mut state,
        &diffs,
        &DisplayProjectionContext::bounded_live_edge(),
    );

    assert!(!projection.used_reset_fallback);
    assert_display_projection_converges(display_before, &projection);
    assert_eq!(canonical_items.len(), 62);
    assert_eq!(state.display_items().len(), 62);
    assert_eq!(
        state
            .display_items()
            .first()
            .and_then(timeline_item_event_id),
        Some("$older-49:test")
    );
}

#[test]
fn display_projection_first_page_does_not_depend_on_viewport_observation_order() {
    // The first `ObserveViewport` and the first backward page race to the actor.
    // The page is projected under the historical context when it wins and under
    // the bounded live-edge context when it loses; both must agree.
    let page = (0..50)
        .map(|index| TimelineDiff::PushFront {
            item: timeline_item(
                &format!("$older-{index}:test"),
                Some("older"),
                "@sender:test",
                false,
            ),
        })
        .collect::<Vec<_>>();
    let project = |context: &DisplayProjectionContext| {
        let mut canonical_items = synthetic_projection_items(12);
        let mut state = DisplayProjectionState::from_canonical_window(&canonical_items, 0..12);
        let projection = project_sdk_batch(&mut canonical_items, &mut state, &page, context);
        (projection.display_diffs, state.display_items().to_vec())
    };

    let page_first = project(&historical_display_projection_context());
    let observation_first = project(&DisplayProjectionContext::bounded_live_edge());

    assert_eq!(page_first, observation_first);
    assert!(
        observation_first.0.iter().any(|diff| matches!(
            diff,
            TimelineDiff::PushFront { .. }
                | TimelineDiff::Insert { index: 0, .. }
                | TimelineDiff::Reset { .. }
        )),
        "the desktop request epoch settles on a projected front insertion"
    );
}

#[test]
fn display_projection_live_edge_backfill_stays_bounded_and_contiguous() {
    let mut canonical_items = synthetic_projection_items(100);
    let mut state = DisplayProjectionState::from_canonical_window(&canonical_items, 0..100);
    let display_before = state.display_items().to_vec();
    let diffs = (0..50)
        .map(|index| TimelineDiff::PushFront {
            item: timeline_item(
                &format!("$older-{index}:test"),
                Some("older"),
                "@sender:test",
                false,
            ),
        })
        .collect::<Vec<_>>();

    let projection = project_sdk_batch(
        &mut canonical_items,
        &mut state,
        &diffs,
        &DisplayProjectionContext::bounded_live_edge(),
    );

    assert!(!projection.used_reset_fallback);
    assert_display_projection_converges(display_before, &projection);
    assert_eq!(state.display_items().len(), ROOM_REPLAY_INITIAL_ITEMS_MAX);
    // The window is the contiguous canonical suffix: 20 of the older page, then
    // the original 100 rows. A page behind an already trimmed prefix stays out.
    assert_eq!(
        state
            .display_items()
            .first()
            .and_then(timeline_item_event_id),
        Some("$older-19:test")
    );
    assert_eq!(
        state
            .display_items()
            .get(20)
            .and_then(timeline_item_event_id),
        Some("$canonical-0:test")
    );
}

#[test]
fn display_projection_payload_work_does_not_rescan_window_per_prepend() {
    let (mut canonical_items, mut state) = deep_display_projection_fixture();
    let diffs = (0..512)
        .map(|index| TimelineDiff::PushFront {
            item: timeline_item(
                &format!("$older-{index}:test"),
                Some("older"),
                "@sender:test",
                false,
            ),
        })
        .collect::<Vec<_>>();

    let projection = project_sdk_batch(
        &mut canonical_items,
        &mut state,
        &diffs,
        &historical_display_projection_context(),
    );

    assert!(!projection.used_reset_fallback);
    assert!(
        projection.display_payload_visits <= additive_display_payload_visit_bound(diffs.len()),
        "visible payload work must stay within binding plus materialization passes"
    );
}

#[test]
fn display_projection_payload_work_does_not_rescan_window_per_indexed_diff() {
    let (mut canonical_items, mut state) = deep_display_projection_fixture();
    let mut diffs = Vec::new();
    for index in 0..128 {
        diffs.extend([
            TimelineDiff::Set {
                index: 10,
                item: timeline_item(
                    &format!("$outside-set-{index}:test"),
                    Some("outside"),
                    "@sender:test",
                    false,
                ),
            },
            TimelineDiff::Remove { index: 10 },
            TimelineDiff::Insert {
                index: 10,
                item: timeline_item(
                    &format!("$outside-insert-{index}:test"),
                    Some("outside"),
                    "@sender:test",
                    false,
                ),
            },
        ]);
    }
    let display_before = state.display_items().to_vec();

    let projection = project_sdk_batch(
        &mut canonical_items,
        &mut state,
        &diffs,
        &historical_display_projection_context(),
    );

    assert!(!projection.used_reset_fallback);
    assert_eq!(projection.display_after, display_before);
    assert!(
        projection.display_payload_visits <= additive_display_payload_visit_bound(diffs.len()),
        "indexed diffs must not rescan all visible payloads per operation"
    );
}

#[test]
fn sparse_indexed_structural_envelope_is_independent_of_canonical_history_length() {
    let represented_width = 256;
    let batch_len = 256;
    let measure = |canonical_len: usize| {
        let mut canonical_items = synthetic_projection_items(canonical_len);
        let start = canonical_len - represented_width;
        let mut state = DisplayProjectionState::from_canonical_window(
            &canonical_items,
            start..canonical_items.len(),
        );
        let diffs = (0..batch_len)
            .map(|serial| {
                let hidden_width = canonical_len - represented_width;
                TimelineDiff::Set {
                    index: 1 + (serial * 7_919) % hidden_width.saturating_sub(1),
                    item: timeline_item(
                        &format!("$sparse-set-{serial}:test"),
                        Some("sparse"),
                        "@sender:test",
                        false,
                    ),
                }
            })
            .collect::<Vec<_>>();
        let projection = project_sdk_batch(
            &mut canonical_items,
            &mut state,
            &diffs,
            &historical_display_projection_context(),
        );
        assert!(!projection.used_reset_fallback);
        projection.structural_node_visits
    };
    let bound = expected_log_display_structural_visit_bound(represented_width, batch_len);

    for visits in [measure(4_096), measure(65_536)] {
        assert!(
            visits <= bound,
            "structural work must be bounded by represented W and B, not canonical N"
        );
    }
}

#[test]
fn display_projection_front_insertion_requires_adjacency_to_the_displayed_window() {
    // #1443: a bounded live-edge window trims the older canonical prefix. A
    // later PushFront (the SDK timeline start or an older page) must not jump
    // that hidden prefix, so the display stays a contiguous canonical run.
    let mut canonical_items = synthetic_projection_items(328);
    let mut state = DisplayProjectionState::from_canonical_window(&canonical_items, 208..328);
    assert_eq!(state.display_items().len(), ROOM_REPLAY_INITIAL_ITEMS_MAX);
    let display_before = state.display_items().to_vec();
    let older = timeline_item("$older:test", Some("older"), "@sender:test", false);

    let projection = project_sdk_batch(
        &mut canonical_items,
        &mut state,
        &[TimelineDiff::PushFront {
            item: older.clone(),
        }],
        &historical_display_projection_context(),
    );

    assert!(!projection.used_reset_fallback);
    assert_display_projection_converges(display_before.clone(), &projection);
    assert_eq!(state.display_items(), display_before.as_slice());
    assert!(
        state
            .display_items()
            .iter()
            .all(|item| timeline_item_event_id(item) != Some("$older:test")),
        "a front insertion behind the hidden prefix must stay undisplayed"
    );
}

#[test]
fn display_projection_front_insertion_joins_an_adjacent_displayed_window() {
    let mut canonical_items = synthetic_projection_items(ROOM_REPLAY_INITIAL_ITEMS_MAX);
    let mut state = DisplayProjectionState::from_canonical_window(
        &canonical_items,
        0..ROOM_REPLAY_INITIAL_ITEMS_MAX,
    );
    let older = timeline_item("$older:test", Some("older"), "@sender:test", false);

    let projection = project_sdk_batch(
        &mut canonical_items,
        &mut state,
        &[TimelineDiff::PushFront {
            item: older.clone(),
        }],
        &historical_display_projection_context(),
    );

    assert!(!projection.used_reset_fallback);
    assert_eq!(state.display_items().first(), Some(&displayed(&older)));
    assert_eq!(
        state.display_items().len(),
        ROOM_REPLAY_INITIAL_ITEMS_MAX + 1
    );
}

#[test]
fn rematerialize_window_reaches_the_hidden_prefix_as_prepends() {
    // #1443: leaving the live edge re-materializes the trimmed canonical prefix
    // in order, as incremental prepends, without dropping pending sends.
    let canonical_items = synthetic_projection_items(328);
    let mut state = DisplayProjectionState::from_canonical_window(&canonical_items, 208..328);
    assert_eq!(state.first_visible_canonical_index(), Some(208));

    let mut pending = timeline_item("$pending:test", Some("pending"), "@sender:test", false);
    pending.id = TimelineItemId::Transaction {
        transaction_id: "client-transaction".to_owned(),
    };
    pending.send_state = Some(TimelineSendState::Sending);
    state.replace_pending(
        vec![pending.clone()],
        Default::default(),
        &historical_display_projection_context(),
    );
    let display_before = state.display_items().to_vec();

    let diffs = state.rematerialize_window(
        &canonical_items,
        0..canonical_items.len(),
        &historical_display_projection_context(),
    );

    assert_eq!(state.first_visible_canonical_index(), Some(0));
    assert_eq!(state.display_items().len(), canonical_items.len() + 1);
    assert!(
        state
            .display_items()
            .iter()
            .any(|item| item.id == pending.id),
        "a pending send must survive re-materializing the window"
    );
    let mut desktop_model = display_before;
    apply_timeline_diffs_to_items(&mut desktop_model, &diffs);
    assert_eq!(desktop_model, state.display_items());
    assert!(
        diffs
            .iter()
            .all(|diff| matches!(diff, TimelineDiff::Insert { .. })),
        "the prefix expansion must be emitted as incremental prepends, not a reset"
    );
    assert!(
        diffs
            .iter()
            .any(|diff| matches!(diff, TimelineDiff::Insert { index: 0, .. }))
    );
}

#[test]
fn leaving_the_live_edge_makes_a_later_timeline_start_visible() {
    // #1443 end-to-end at the projection boundary: the bounded live-edge window,
    // the viewport leaving the bottom, then the SDK timeline start arriving.
    let mut canonical_items = synthetic_projection_items(328);
    let mut state = DisplayProjectionState::from_canonical_window(&canonical_items, 208..328);
    let _ = state.rematerialize_window(
        &canonical_items,
        0..canonical_items.len(),
        &historical_display_projection_context(),
    );
    assert_eq!(state.first_visible_canonical_index(), Some(0));

    let mut start = timeline_item("$start:test", None, "@sender:test", false);
    start.id = TimelineItemId::Synthetic {
        synthetic_id: "timeline-start".to_owned(),
    };
    let projection = project_sdk_batch(
        &mut canonical_items,
        &mut state,
        &[TimelineDiff::PushFront {
            item: start.clone(),
        }],
        &historical_display_projection_context(),
    );

    assert!(!projection.used_reset_fallback);
    assert_eq!(state.display_items()[0].id, start.id);
    assert_eq!(state.display_items().len(), canonical_items.len());
}

#[test]
fn display_projection_clear_and_reset_replace_authoritative_display() {
    let mut canonical_items = vec![
        timeline_item("$one:test", Some("one"), "@sender:test", false),
        timeline_item("$two:test", Some("two"), "@sender:test", false),
    ];
    let mut state =
        DisplayProjectionState::from_canonical_window(&canonical_items, 0..canonical_items.len());
    let clear_before = state.display_items().to_vec();
    let cleared = project_sdk_batch(
        &mut canonical_items,
        &mut state,
        &[TimelineDiff::Clear],
        &historical_display_projection_context(),
    );
    assert!(!cleared.used_reset_fallback);
    assert_display_projection_converges(clear_before, &cleared);
    assert!(state.display_items().is_empty());

    let reset_items = vec![
        timeline_item("$reset-one:test", Some("one"), "@sender:test", false),
        timeline_item("$reset-two:test", Some("two"), "@sender:test", false),
    ];
    let reset_before = state.display_items().to_vec();
    let reset = project_sdk_batch(
        &mut canonical_items,
        &mut state,
        &[TimelineDiff::Reset {
            items: reset_items.clone(),
        }],
        &historical_display_projection_context(),
    );
    assert!(!reset.used_reset_fallback);
    assert_display_projection_converges(reset_before, &reset);
    assert_eq!(
        state.display_items(),
        reset_items.iter().map(displayed).collect::<Vec<_>>()
    );
}

#[test]
fn display_projection_invalid_translation_uses_validated_reset_fallback() {
    let mut canonical_items = vec![timeline_item(
        "$one:test",
        Some("one"),
        "@sender:test",
        false,
    )];
    let mut state = DisplayProjectionState::from_canonical_window(&canonical_items, 0..1);
    let display_before = state.display_items().to_vec();

    let projection = project_sdk_batch(
        &mut canonical_items,
        &mut state,
        &[TimelineDiff::Remove { index: 9 }],
        &historical_display_projection_context(),
    );

    assert!(projection.used_reset_fallback);
    assert!(matches!(
        projection.display_diffs.as_slice(),
        [TimelineDiff::Reset { items }] if items == &projection.display_after
    ));
    assert_display_projection_converges(display_before, &projection);
}

#[tokio::test]
async fn sdk_batch_generation_fence_rejects_activity_and_state_together() {
    let key = room_key();
    let (generations, stale_generation, _current_generation) =
        replacement_generation_fixture(&key).await;
    let mut canonical_items = vec![timeline_item(
        "$before:test",
        Some("before"),
        "@sender:test",
        false,
    )];
    let canonical_before = canonical_items.clone();
    let mut state = DisplayProjectionState::from_canonical_window(&canonical_items, 0..1);
    let state_before = state.clone();
    let (action_tx, mut action_rx) = mpsc::channel(1);

    let committed = commit_sdk_batch_for_generation(
        &generations,
        &key,
        stale_generation,
        &mut canonical_items,
        &mut state,
        &[TimelineDiff::PushBack {
            item: timeline_item("$stale:test", Some("stale"), "@sender:test", false),
        }],
        &historical_display_projection_context(),
        |_lease, _projected, _canonical, _display| {
            action_tx
                .try_send(vec![AppAction::ActivityRowsObserved { rows: Vec::new() }])
                .expect("current batch publication");
        },
    );

    assert!(committed.is_none());
    assert_eq!(canonical_items, canonical_before);
    assert_eq!(state, state_before);
    assert!(matches!(
        action_rx.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
}

#[test]
fn room_latest_reply_projection_emits_one_stable_root_and_suppresses_reply() {
    let key = room_key();
    let before = timeline_item("$before:test", Some("before"), "@a:test", false);
    let mut root = timeline_item("$root:test", Some("root"), "@a:test", false);
    root.timestamp_ms = Some(100);
    let between = timeline_item("$between:test", Some("between"), "@a:test", false);
    let mut reply = timeline_item("$reply:test", Some("reply"), "@b:test", false);
    reply.thread_root = Some("$root:test".to_owned());
    reply.timestamp_ms = Some(400);
    let after = timeline_item("$after:test", Some("after"), "@a:test", false);
    let canonical = vec![before, root.clone(), between, reply, after];
    let mut state = DisplayProjectionState::from_canonical_window(&canonical, 0..canonical.len());
    let context =
        DisplayProjectionContext::for_timeline(&key.kind, &TimelineViewportObservation::default())
            .with_thread_roots(
                TimelineThreadRootOrder::LatestReply,
                vec![crate::threads_list::ThreadRootDisplayData {
                    root_event_id: "$root:test".to_owned(),
                    unread: 0,
                    activity_event_id: "$reply:test".to_owned(),
                    activity_timestamp_ms: Some(400),
                    item: Some(root),
                    aggregate: crate::threads_list::AuthoritativeThreadAggregate {
                        reply_count: 1,
                        latest_event_id: Some("$reply:test".to_owned()),
                        latest_sender: Some("@b:test".to_owned()),
                        latest_sender_label: Some("B".to_owned()),
                        latest_body_preview: Some("reply".to_owned()),
                        latest_timestamp_ms: Some(400),
                    },
                    pending: false,
                    failure_kind: None,
                }],
            );

    state.reproject(&context);
    let rows = state.display_items();
    assert_eq!(rows.len(), 4);
    assert_eq!(
        rows.iter()
            .filter_map(|item| item.display_metadata.as_ref())
            .filter(|metadata| metadata.row_id == "thread-root:$root:test")
            .count(),
        1
    );
    let projected_root = rows
        .iter()
        .find(|item| {
            item.display_metadata
                .as_ref()
                .is_some_and(|metadata| metadata.row_id == "thread-root:$root:test")
        })
        .expect("projected root");
    let metadata = projected_root.display_metadata.as_ref().unwrap();
    assert_eq!(metadata.content_event_id.as_deref(), Some("$root:test"));
    assert_eq!(metadata.activity_event_id.as_deref(), Some("$reply:test"));
    assert!(rows.iter().all(|item| {
        !matches!(&item.id, TimelineItemId::Event { event_id } if event_id == "$reply:test")
    }));
}

#[test]
fn reset_push_and_reordered_batches_converge_without_root_disappearance() {
    let key = room_key();
    let root = timeline_item("$root:test", Some("root"), "@a:test", false);
    let mut reply = timeline_item("$reply:test", Some("reply"), "@b:test", false);
    reply.thread_root = Some("$root:test".to_owned());
    reply.timestamp_ms = Some(400);
    let root_data = crate::threads_list::ThreadRootDisplayData {
        root_event_id: "$root:test".to_owned(),
        unread: 0,
        activity_event_id: "$reply:test".to_owned(),
        activity_timestamp_ms: Some(400),
        item: Some(root.clone()),
        aggregate: crate::threads_list::AuthoritativeThreadAggregate {
            reply_count: 1,
            latest_event_id: Some("$reply:test".to_owned()),
            latest_sender: None,
            latest_sender_label: None,
            latest_body_preview: Some("reply".to_owned()),
            latest_timestamp_ms: Some(400),
        },
        pending: false,
        failure_kind: None,
    };
    let cases = [
        vec![vec![TimelineDiff::Reset {
            items: vec![root.clone(), reply.clone()],
        }]],
        vec![
            vec![TimelineDiff::PushBack { item: root.clone() }],
            vec![TimelineDiff::PushBack {
                item: reply.clone(),
            }],
        ],
        vec![
            vec![TimelineDiff::Reset {
                items: vec![reply.clone()],
            }],
            vec![TimelineDiff::PushFront { item: root.clone() }],
        ],
    ];
    let mut final_rows = Vec::new();
    for batches in cases {
        let mut canonical = Vec::new();
        let mut state = DisplayProjectionState::from_canonical_window(&canonical, 0..0);
        let context = DisplayProjectionContext::for_timeline(
            &key.kind,
            &TimelineViewportObservation::default(),
        )
        .with_thread_roots(
            TimelineThreadRootOrder::LatestReply,
            vec![root_data.clone()],
        );
        for batch in batches {
            project_sdk_batch(&mut canonical, &mut state, &batch, &context);
            let present = state.display_items().iter().any(|item| {
                item.display_metadata
                    .as_ref()
                    .is_some_and(|metadata| metadata.row_id == "thread-root:$root:test")
            });
            assert!(
                present,
                "a retained root must be present in every projection"
            );
        }
        final_rows.push(
            state
                .display_items()
                .iter()
                .map(super::timeline_item_render_id)
                .collect::<Vec<_>>(),
        );
    }
    assert!(final_rows.windows(2).all(|pair| pair[0] == pair[1]));
    assert_eq!(final_rows[0], ["thread-root:$root:test"]);
}

#[test]
fn latest_reply_keeps_retained_root_visible_after_root_leaves_window() {
    let key = room_key();
    let root = timeline_item("$root:test", Some("root"), "@a:test", false);
    let mut reply = timeline_item("$reply:test", Some("reply"), "@b:test", false);
    reply.thread_root = Some("$root:test".to_owned());
    reply.timestamp_ms = Some(400);
    let context =
        DisplayProjectionContext::for_timeline(&key.kind, &TimelineViewportObservation::default())
            .with_thread_roots(
                TimelineThreadRootOrder::LatestReply,
                vec![crate::threads_list::ThreadRootDisplayData {
                    root_event_id: "$root:test".to_owned(),
                    unread: 0,
                    activity_event_id: "$reply:test".to_owned(),
                    activity_timestamp_ms: Some(400),
                    item: Some(root.clone()),
                    aggregate: crate::threads_list::AuthoritativeThreadAggregate {
                        reply_count: 1,
                        latest_event_id: Some("$reply:test".to_owned()),
                        latest_sender: Some("@b:test".to_owned()),
                        latest_sender_label: Some("B".to_owned()),
                        latest_body_preview: Some("reply".to_owned()),
                        latest_timestamp_ms: Some(400),
                    },
                    pending: false,
                    failure_kind: None,
                }],
            );
    let mut canonical = vec![root, reply];
    let mut state = DisplayProjectionState::from_canonical_window(&canonical, 0..2);
    state.reproject(&context);
    assert_eq!(
        state
            .display_items()
            .iter()
            .map(super::timeline_item_render_id)
            .collect::<Vec<_>>(),
        ["thread-root:$root:test"]
    );

    project_sdk_batch(
        &mut canonical,
        &mut state,
        &[TimelineDiff::Remove { index: 0 }],
        &context,
    );
    assert_eq!(
        state
            .display_items()
            .iter()
            .map(super::timeline_item_render_id)
            .collect::<Vec<_>>(),
        ["thread-root:$root:test"]
    );
    let projected_root = &state.display_items()[0];
    assert_eq!(timeline_item_event_id(projected_root), Some("$root:test"));
    assert_eq!(
        projected_root
            .display_metadata
            .as_ref()
            .and_then(|metadata| metadata.activity_event_id.as_deref()),
        Some("$reply:test")
    );
}

#[test]
fn thread_timeline_preserves_ordinary_reply_rows_even_when_room_roots_exist() {
    let key = thread_key();
    let mut reply = timeline_item("$reply:test", Some("reply"), "@b:test", false);
    reply.thread_root = Some("$root:test".to_owned());
    let canonical = vec![reply.clone()];
    let mut state = DisplayProjectionState::from_canonical_window(&canonical, 0..1);
    let context =
        DisplayProjectionContext::for_timeline(&key.kind, &TimelineViewportObservation::default())
            .with_thread_roots(
                TimelineThreadRootOrder::LatestReply,
                vec![crate::threads_list::ThreadRootDisplayData {
                    root_event_id: "$root:test".to_owned(),
                    unread: 0,
                    activity_event_id: "$reply:test".to_owned(),
                    activity_timestamp_ms: Some(1),
                    item: None,
                    aggregate: crate::threads_list::AuthoritativeThreadAggregate::default(),
                    pending: true,
                    failure_kind: None,
                }],
            );
    state.reproject(&context);
    assert_eq!(state.display_items().len(), 1);
    assert_eq!(
        timeline_item_event_id(&state.display_items()[0]),
        Some("$reply:test")
    );
}

#[test]
fn metadata_only_thread_activity_change_emits_one_stable_set() {
    let key = room_key();
    let root = timeline_item("$root:test", Some("root"), "@a:test", false);
    let canonical = vec![root.clone()];
    let mut state = DisplayProjectionState::from_canonical_window(&canonical, 0..1);
    let display_data = |timestamp| crate::threads_list::ThreadRootDisplayData {
        root_event_id: "$root:test".to_owned(),
        unread: 0,
        activity_event_id: "$reply:test".to_owned(),
        activity_timestamp_ms: Some(timestamp),
        item: Some(root.clone()),
        aggregate: crate::threads_list::AuthoritativeThreadAggregate {
            reply_count: 1,
            latest_event_id: Some("$reply:test".to_owned()),
            latest_sender: None,
            latest_sender_label: None,
            latest_body_preview: Some("reply".to_owned()),
            latest_timestamp_ms: Some(timestamp),
        },
        pending: false,
        failure_kind: None,
    };
    let context = |timestamp| {
        DisplayProjectionContext::for_timeline(&key.kind, &TimelineViewportObservation::default())
            .with_thread_roots(
                TimelineThreadRootOrder::LatestReply,
                vec![display_data(timestamp)],
            )
    };
    state.reproject(&context(400));
    let diffs = state.reproject(&context(401));
    assert!(matches!(
        diffs.as_slice(),
        [TimelineDiff::Set { index: 0, item }]
            if item.display_metadata.as_ref().is_some_and(|metadata|
                metadata.row_id == "thread-root:$root:test"
                    && metadata.display_timestamp_ms == Some(401))
    ));
}

#[test]
fn display_diff_application_normalizes_duplicate_render_identities() {
    let mut before = timeline_item("$before:test", Some("before"), "@a:test", false);
    before.timestamp_ms = Some(200);
    let mut latest_reply = timeline_item("$latest:test", Some("reply"), "@b:test", false);
    latest_reply.timestamp_ms = Some(400);
    latest_reply.thread_root = Some("$known-root:test".to_owned());
    let mut root = timeline_item("$known-root:test", Some("root"), "@a:test", false);
    root.timestamp_ms = None;
    let mut transaction = timeline_item(
        "$transaction-placeholder:test",
        Some("txn"),
        "@a:test",
        false,
    );
    transaction.id = TimelineItemId::Transaction {
        transaction_id: "local-1".to_owned(),
    };
    transaction.timestamp_ms = Some(450);
    let mut synthetic = timeline_item(
        "$synthetic-placeholder:test",
        Some("synthetic"),
        "@a:test",
        false,
    );
    synthetic.id = TimelineItemId::Synthetic {
        synthetic_id: "divider-1".to_owned(),
    };
    synthetic.timestamp_ms = Some(500);
    let mut display_items = vec![
        before.clone(),
        latest_reply.clone(),
        root.clone(),
        transaction.clone(),
        synthetic.clone(),
    ];

    // Overlapping scrollback must not add a second event/transaction/
    // synthetic row, regardless of the Push or Insert operation.
    apply_timeline_diffs_to_display_items(
        &mut display_items,
        &[
            TimelineDiff::PushFront {
                item: latest_reply.clone(),
            },
            TimelineDiff::PushBack {
                item: transaction.clone(),
            },
            TimelineDiff::Insert {
                index: 1,
                item: synthetic.clone(),
            },
            TimelineDiff::PushBack { item: root.clone() },
        ],
    );
    assert_eq!(display_items.len(), 5);

    // A Set for an overlapping Core slot updates its already-rendered row
    // without replacing/moving the item currently at the raw index.
    let mut updated_latest_reply = latest_reply.clone();
    updated_latest_reply.body = Some("updated reply".to_owned());
    apply_timeline_diffs_to_display_items(
        &mut display_items,
        &[TimelineDiff::Set {
            index: 0,
            item: updated_latest_reply.clone(),
        }],
    );
    assert_eq!(
        timeline_item_event_id(&display_items[0]),
        Some("$before:test")
    );
    assert_eq!(
        display_items
            .iter()
            .find(|item| timeline_item_event_id(item) == Some("$latest:test"))
            .and_then(|item| item.body.as_deref()),
        Some("updated reply")
    );

    // Remove and Reset use the normalized sequence as the webview does;
    // Reset keeps the first occurrence of each render identity.
    apply_timeline_diffs_to_display_items(&mut display_items, &[TimelineDiff::Remove { index: 0 }]);
    assert_eq!(
        timeline_item_event_id(&display_items[0]),
        Some("$latest:test")
    );
    apply_timeline_diffs_to_display_items(
        &mut display_items,
        &[TimelineDiff::Reset {
            items: vec![
                latest_reply.clone(),
                updated_latest_reply,
                root.clone(),
                root,
                transaction.clone(),
                transaction,
                synthetic.clone(),
                synthetic,
            ],
        }],
    );
    assert_eq!(display_items.len(), 4);

    // Truncate and Clear operate on the same normalized sequence, so stale
    // IDs cannot survive in the display mirror.
    apply_timeline_diffs_to_display_items(
        &mut display_items,
        &[TimelineDiff::Truncate { length: 1 }],
    );
    assert_eq!(display_items.len(), 1);
    assert_eq!(
        timeline_item_event_id(&display_items[0]),
        Some("$latest:test")
    );
    apply_timeline_diffs_to_display_items(&mut display_items, &[TimelineDiff::Clear]);
    assert!(display_items.is_empty());
}

#[test]
fn thread_replies_do_not_evict_the_ordinary_rows_from_the_live_edge_window() {
    // #873: the room live-edge window was sized in canonical items, so a run of
    // suppressed thread replies filled it and the ordinary history drained away
    // one row per reply until only the thread root remained.
    let mut canonical_items = synthetic_projection_items(8);
    let root_event_id = "$canonical-0:test";
    let mut state =
        DisplayProjectionState::from_canonical_window(&canonical_items, 0..canonical_items.len());
    let context = DisplayProjectionContext::bounded_live_edge();

    for index in 0..(ROOM_REPLAY_INITIAL_ITEMS_MAX + 10) {
        let mut reply = timeline_item(
            &format!("$reply-{index}:test"),
            Some("reply"),
            "@sender:test",
            false,
        );
        reply.thread_root = Some(root_event_id.to_owned());
        project_sdk_batch(
            &mut canonical_items,
            &mut state,
            &[TimelineDiff::PushBack { item: reply }],
            &context,
        );
    }

    let visible = state
        .display_items()
        .iter()
        .filter_map(timeline_item_event_id)
        .collect::<Vec<_>>();
    for index in 0..8 {
        let ordinary = format!("$canonical-{index}:test");
        assert!(
            visible.iter().any(|event_id| event_id == &ordinary),
            "ordinary row {ordinary} was evicted by thread replies: {visible:?}"
        );
    }
    assert!(
        !visible
            .iter()
            .any(|event_id| event_id.starts_with("$reply-")),
        "thread replies must not render as room rows: {visible:?}"
    );
}

#[test]
fn reset_window_counts_displayed_rows_not_canonical_items() {
    // #873: a Reset rebuilds the window from the canonical tail. The same rule
    // has to hold there, or a resumed room loses its history on arrival.
    let mut items = synthetic_projection_items(8);
    for index in 0..(ROOM_REPLAY_INITIAL_ITEMS_MAX + 10) {
        let mut reply = timeline_item(
            &format!("$reply-{index}:test"),
            Some("reply"),
            "@sender:test",
            false,
        );
        reply.thread_root = Some("$canonical-0:test".to_owned());
        items.push(reply);
    }
    let start = super::live_edge_window_start(&items, ROOM_REPLAY_INITIAL_ITEMS_MAX);

    assert_eq!(start, 0, "every ordinary row is inside the window");
}

#[test]
fn live_edge_window_retains_one_reply_slot_per_root() {
    // #873: replies stay in the window only as far as LatestReply placement
    // needs them — the newest canonical index per root. The bounded window must
    // not grow with the thread, or protecting the ordinary rows above would just
    // move the memory and per-batch cost into the reply tail.
    let mut canonical_items = synthetic_projection_items(8);
    let mut state =
        DisplayProjectionState::from_canonical_window(&canonical_items, 0..canonical_items.len());
    let context = DisplayProjectionContext::bounded_live_edge();

    for index in 0..(ROOM_REPLAY_INITIAL_ITEMS_MAX * 3) {
        let mut reply = timeline_item(
            &format!("$reply-{index}:test"),
            Some("reply"),
            "@sender:test",
            false,
        );
        reply.thread_root = Some("$canonical-0:test".to_owned());
        project_sdk_batch(
            &mut canonical_items,
            &mut state,
            &[TimelineDiff::PushBack { item: reply }],
            &context,
        );
    }

    let reply_slots = state
        .slots
        .iter()
        .filter(|slot| slot.item.thread_root.is_some())
        .count();
    assert_eq!(
        reply_slots, 1,
        "only the newest reply of a root stays in the window"
    );
    // Eight ordinary rows (one of them the thread root) and the retained reply.
    assert_eq!(state.slots.len(), 9);
}

#[test]
fn thread_reply_items_survive_room_order_setting_toggle() {
    let root = timeline_item("$root:test", Some("root"), "@other:test", false);
    let mut items = vec![root];
    for index in 0..6 {
        let mut reply = timeline_item(
            &format!("$reply-{index}:test"),
            Some("reply"),
            "@other:test",
            false,
        );
        reply.thread_root = Some("$root:test".to_owned());
        items.push(reply);
    }
    let mut projection = DisplayProjectionState::from_canonical_window(&items, 0..items.len());
    let mut model = projection.display_items().to_vec();
    for order in [
        TimelineThreadRootOrder::LatestReply,
        TimelineThreadRootOrder::RootEvent,
        TimelineThreadRootOrder::LatestReply,
    ] {
        let context = DisplayProjectionContext::for_timeline(
            &thread_key().kind,
            &TimelineViewportObservation::default(),
        )
        .with_thread_roots(order, Vec::new());
        let diffs = projection.reproject(&context);
        apply_timeline_diffs_to_items(&mut model, &diffs);
        assert_eq!(
            model.iter().map(|item| &item.id).collect::<Vec<_>>(),
            items.iter().map(|item| &item.id).collect::<Vec<_>>()
        );
    }
}

#[test]
fn edited_thread_root_keeps_latest_document_through_service_and_display() {
    let mut service = crate::threads_list::ThreadRootProjectionService::default();
    let mut root = timeline_item(
        "$root:example.test",
        Some("original"),
        "@alice:example.test",
        false,
    );
    root.thread_summary = Some(koushi_protocol::event::ThreadSummaryDto {
        reply_count: 1,
        unread_count: 0,
        latest_event_id: Some("$reply:example.test".into()),
        latest_sender: Some("@bob:example.test".into()),
        latest_sender_label: None,
        latest_body_preview: Some("reply".into()),
        latest_timestamp_ms: Some(2),
    });
    for body in ["original", "first edit", "second edit"] {
        root.actions.editable_document = Some(koushi_state::ComposerDocument::new(vec![
            koushi_state::ComposerInline::Text { text: body.into() },
        ]));
        service.seed_canonical_root("!room:example.test", &root);
        let data = service.display_data_for_room("!room:example.test");
        assert_eq!(data.len(), 1);
        let stored = data[0].item.as_ref().expect("seeded root copy");
        // In the window the row renders the live root; outside it, the
        // service's copy. Both carry the latest revision.
        for content in [&root, stored] {
            let display =
                super::root_display_item(&data[0], content, "$reply:example.test".into(), Some(2));
            assert_eq!(
                display.actions.editable_document.unwrap().plain_body(),
                body
            );
        }
    }
}

fn live_receipt(user_id: &str) -> koushi_state::LiveReadReceipt {
    koushi_state::LiveReadReceipt {
        user_id: user_id.to_owned(),
        display_name: None,
        original_display_label: String::new(),
        avatar: None,
        timestamp_ms: None,
    }
}

/// #1783: the renderer reads a row's readers under its `content_event_id`, and
/// the row that represents a hidden thread reply is the moved root, so a receipt
/// on the reply is published under the root. Ordinary rows keep their own id and
/// readers of both the root and its suppressed activity land on the one row.
#[test]
fn hidden_thread_reply_receipts_are_keyed_by_the_row_that_represents_them() {
    let key = room_key();
    let root = timeline_item("$root:test", Some("root"), "@a:test", false);
    let after = timeline_item("$after:test", Some("after"), "@a:test", false);
    let mut reply = timeline_item("$reply:test", Some("reply"), "@b:test", false);
    reply.thread_root = Some("$root:test".to_owned());
    reply.timestamp_ms = Some(400);
    let canonical = vec![root.clone(), reply, after];
    let mut state = DisplayProjectionState::from_canonical_window(&canonical, 0..3);
    let context =
        DisplayProjectionContext::for_timeline(&key.kind, &TimelineViewportObservation::default())
            .with_thread_roots(
                TimelineThreadRootOrder::LatestReply,
                vec![crate::threads_list::ThreadRootDisplayData {
                    root_event_id: "$root:test".to_owned(),
                    unread: 0,
                    activity_event_id: "$reply:test".to_owned(),
                    activity_timestamp_ms: Some(400),
                    item: Some(root),
                    aggregate: crate::threads_list::AuthoritativeThreadAggregate {
                        reply_count: 1,
                        latest_event_id: Some("$reply:test".to_owned()),
                        latest_sender: Some("@b:test".to_owned()),
                        latest_sender_label: None,
                        latest_body_preview: Some("reply".to_owned()),
                        latest_timestamp_ms: Some(400),
                    },
                    pending: false,
                    failure_kind: None,
                }],
            );
    state.reproject(&context);

    let receipts = state.receipts_by_representing_row(vec![
        koushi_state::LiveEventReceipts {
            event_id: "$reply:test".to_owned(),
            receipts: vec![live_receipt("@reader:test")],
        },
        koushi_state::LiveEventReceipts {
            event_id: "$after:test".to_owned(),
            receipts: vec![live_receipt("@other:test")],
        },
        koushi_state::LiveEventReceipts {
            event_id: "$root:test".to_owned(),
            receipts: vec![live_receipt("@third:test")],
        },
    ]);

    assert_eq!(
        receipts
            .iter()
            .map(|entry| entry.event_id.as_str())
            .collect::<Vec<_>>(),
        ["$after:test", "$root:test"]
    );
    assert_eq!(
        receipts[1]
            .receipts
            .iter()
            .map(|receipt| receipt.user_id.as_str())
            .collect::<Vec<_>>(),
        ["@reader:test", "@third:test"]
    );
}

/// #1255: a thread timeline draws the reply as its own row, so its scoped
/// receipts stay keyed by the reply.
#[test]
fn thread_timeline_keeps_reply_receipts_under_the_reply() {
    let key = thread_key();
    let mut reply = timeline_item("$reply:test", Some("reply"), "@b:test", false);
    reply.thread_root = Some("$root:test".to_owned());
    let canonical = vec![reply];
    let mut state = DisplayProjectionState::from_canonical_window(&canonical, 0..1);
    state.reproject(&DisplayProjectionContext::for_timeline(
        &key.kind,
        &TimelineViewportObservation::default(),
    ));

    let receipts = state.receipts_by_representing_row(vec![koushi_state::LiveEventReceipts {
        event_id: "$reply:test".to_owned(),
        receipts: vec![live_receipt("@reader:test")],
    }]);

    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].event_id, "$reply:test");
}

/// #2267: a receipt whose row is hidden by the display policy ("Hide deleted
/// messages", or an ignored sender) must be published under the nearest earlier
/// row that is actually drawn. The renderer reads a row's readers under its
/// `content_event_id` and never looks a hidden row up, so a receipt left keyed
/// by a hidden event is drawn on no row at all.
fn hidden_row_fixture(
    hide_redacted: bool,
    ignored_user_ids: &std::collections::BTreeSet<String>,
) -> DisplayProjectionState {
    let key = room_key();
    let before = timeline_item("$before:test", Some("before"), "@a:test", false);
    let mut redacted = timeline_item("$redacted:test", None, "@a:test", false);
    redacted.is_redacted = true;
    redacted.timestamp_ms = Some(2);
    let mut ignored = timeline_item("$ignored:test", Some("ignored"), "@muted:test", false);
    ignored.timestamp_ms = Some(3);
    let mut after = timeline_item("$after:test", Some("after"), "@a:test", false);
    after.timestamp_ms = Some(4);
    let mut canonical = vec![before, redacted, ignored, after];
    for item in &mut canonical {
        super::super::item_projection::apply_timeline_item_visibility(
            item,
            hide_redacted,
            ignored_user_ids,
            true,
        );
    }
    let mut state = DisplayProjectionState::from_canonical_window(&canonical, 0..canonical.len());
    state.reproject(&DisplayProjectionContext::for_timeline(
        &key.kind,
        &TimelineViewportObservation::default(),
    ));
    state
}

fn published_rows(
    state: &DisplayProjectionState,
    receipts: Vec<koushi_state::LiveEventReceipts>,
) -> Vec<(String, Vec<String>)> {
    state
        .receipts_by_representing_row(receipts)
        .into_iter()
        .map(|entry| {
            (
                entry.event_id,
                entry
                    .receipts
                    .into_iter()
                    .map(|receipt| receipt.user_id)
                    .collect(),
            )
        })
        .collect()
}

#[test]
fn redacted_row_hidden_by_the_setting_publishes_its_readers_on_the_earlier_row() {
    let state = hidden_row_fixture(true, &std::collections::BTreeSet::new());
    assert!(
        state
            .display_items()
            .iter()
            .any(|item| matches!(&item.id, TimelineItemId::Event { event_id } if event_id == "$redacted:test")
                && item.is_hidden),
        "the fixture hides the redacted row"
    );

    let rows = published_rows(
        &state,
        vec![koushi_state::LiveEventReceipts {
            event_id: "$redacted:test".to_owned(),
            receipts: vec![live_receipt("@carol:test"), live_receipt("@dave:test")],
        }],
    );

    assert_eq!(
        rows,
        vec![(
            "$before:test".to_owned(),
            vec!["@carol:test".to_owned(), "@dave:test".to_owned()]
        )]
    );
}

#[test]
fn ignored_sender_row_publishes_its_readers_on_the_earlier_row() {
    let ignored = std::collections::BTreeSet::from(["@muted:test".to_owned()]);
    let state = hidden_row_fixture(false, &ignored);

    let rows = published_rows(
        &state,
        vec![koushi_state::LiveEventReceipts {
            event_id: "$ignored:test".to_owned(),
            receipts: vec![live_receipt("@carol:test")],
        }],
    );

    assert_eq!(
        rows,
        vec![("$redacted:test".to_owned(), vec!["@carol:test".to_owned()])],
        "the nearest earlier drawn row of the ignored row is the redacted placeholder"
    );
}

#[test]
fn turning_the_setting_off_draws_the_placeholder_row_and_it_carries_its_readers() {
    let key = room_key();
    let mut canonical = vec![
        timeline_item("$before:test", Some("before"), "@a:test", false),
        timeline_item("$redacted:test", None, "@a:test", false),
    ];
    canonical[1].is_redacted = true;
    super::super::item_projection::apply_timeline_item_visibility(
        &mut canonical[1],
        false,
        &std::collections::BTreeSet::new(),
        true,
    );
    let mut state = DisplayProjectionState::from_canonical_window(&canonical, 0..canonical.len());
    state.reproject(&DisplayProjectionContext::for_timeline(
        &key.kind,
        &TimelineViewportObservation::default(),
    ));
    assert!(
        state
            .display_items()
            .iter()
            .any(|item| matches!(&item.id, TimelineItemId::Event { event_id } if event_id == "$redacted:test")
                && !item.is_hidden),
        "the placeholder row is drawn when the setting is off"
    );

    let rows = published_rows(
        &state,
        vec![koushi_state::LiveEventReceipts {
            event_id: "$redacted:test".to_owned(),
            receipts: vec![live_receipt("@carol:test")],
        }],
    );

    assert_eq!(
        rows,
        vec![("$redacted:test".to_owned(), vec!["@carol:test".to_owned()])],
        "the placeholder row keeps its own readers"
    );
}

#[test]
fn re_keying_hidden_rows_neither_duplicates_nor_drops_a_reader() {
    let state = hidden_row_fixture(
        true,
        &std::collections::BTreeSet::from(["@muted:test".to_owned()]),
    );
    let rows = published_rows(
        &state,
        vec![
            koushi_state::LiveEventReceipts {
                event_id: "$before:test".to_owned(),
                receipts: vec![live_receipt("@bob:test")],
            },
            koushi_state::LiveEventReceipts {
                event_id: "$redacted:test".to_owned(),
                receipts: vec![live_receipt("@carol:test")],
            },
            koushi_state::LiveEventReceipts {
                event_id: "$ignored:test".to_owned(),
                receipts: vec![live_receipt("@dave:test")],
            },
            koushi_state::LiveEventReceipts {
                event_id: "$after:test".to_owned(),
                receipts: vec![live_receipt("@erin:test")],
            },
        ],
    );

    let mut readers = rows
        .iter()
        .flat_map(|(_, readers)| readers.iter().cloned())
        .collect::<Vec<_>>();
    readers.sort();
    assert_eq!(
        readers,
        vec![
            "@bob:test".to_owned(),
            "@carol:test".to_owned(),
            "@dave:test".to_owned(),
            "@erin:test".to_owned()
        ],
        "every reader is published exactly once"
    );
    assert_eq!(
        rows,
        vec![
            ("$after:test".to_owned(), vec!["@erin:test".to_owned()]),
            (
                "$before:test".to_owned(),
                vec![
                    "@bob:test".to_owned(),
                    "@carol:test".to_owned(),
                    "@dave:test".to_owned()
                ]
            ),
        ]
    );
}

/// #2267: the endpoint set a drawn row publishes covers the hidden rows re-keyed
/// onto it, so a receipt change on any of them republishes the row's whole
/// reader set instead of dropping the others.
#[test]
fn a_drawn_row_covers_the_hidden_rows_re_keyed_onto_it() {
    let state = hidden_row_fixture(
        true,
        &std::collections::BTreeSet::from(["@muted:test".to_owned()]),
    );

    assert_eq!(
        state.receipt_row_sources("$before:test"),
        vec![
            "$before:test".to_owned(),
            "$redacted:test".to_owned(),
            "$ignored:test".to_owned()
        ],
        "the drawn row stands for the run of hidden rows below it"
    );
    assert_eq!(
        state.receipt_row_sources("$after:test"),
        vec!["$after:test".to_owned()],
        "a drawn row with no hidden row below it stands for itself only"
    );
    assert_eq!(
        state.receipt_row_sources("$redacted:test"),
        Vec::<String>::new(),
        "a hidden row publishes nothing under its own id"
    );
}
