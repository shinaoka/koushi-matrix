use super::{
    QaVisibleGapCapture, ReconnectPaginationStep, ReconnectPaginationWaiter, ReconnectProjection,
    RoomThreadSummaryObserver, assert_thread_reply_relation, diff_reflects_edit,
    select_visible_gap_for_qa, thread_initial_items_need_paginate_backfill,
    thread_reply_should_repaginate_on_idle, timeline_item_has_thread_summary_reply,
    timeline_item_has_visible_payload, wait_for_room_thread_summary_and_chip_unread,
};
use crate::contracts::{
    reconnect_test_bodies, reconnect_test_items, reconnect_test_request, synthetic_timeline_item,
};
use crate::diagnostics::QaCannedMessagesPage;
use crate::event_wait::{find_timeline_item_with_body, projection_timeline_item};
use crate::registry::{
    QaScenario, QaStage, TIMELINE_RECONNECT_EXPECTED_BODY_COUNT, final_tokens_for_scenario,
    stages_for_scenario,
};
use crate::{
    AccountKey, CoreEvent, PaginationDirection, PaginationState, TimelineDiff, TimelineGapId,
    TimelineGapPosition, TimelineItemId, TimelineKey, TimelineMessageActions,
};
use koushi_protocol::TimelineGeneration;
use koushi_protocol::event::{ThreadSummaryDto, TimelineEvent};

fn key() -> TimelineKey {
    TimelineKey::room(
        AccountKey("fixture:example.invalid".into()),
        "!room:example.invalid",
    )
}

fn pagination_state(
    request_id: Option<koushi_protocol::ids::RequestId>,
    state: PaginationState,
) -> CoreEvent {
    CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
        request_id,
        key: key(),
        direction: PaginationDirection::Backward,
        state,
        prepend_expected: None,
    })
}

fn reconnect_waiter(request_id: koushi_protocol::ids::RequestId) -> ReconnectPaginationWaiter {
    ReconnectPaginationWaiter::with_initial_projection(request_id, 7, TimelineGeneration(10))
}

fn reconnect_initial_event(
    actor_generation: u64,
    generation: u64,
    items: Vec<crate::TimelineItem>,
) -> CoreEvent {
    let request_id = reconnect_test_request(generation);
    CoreEvent::Timeline(TimelineEvent::InitialItems {
        request_id: Some(request_id),
        cause_request_id: Some(request_id),
        key: key(),
        actor_generation,
        generation: TimelineGeneration(generation),
        items,
    })
}

#[test]
fn reconnect_rejects_stale_projection_and_actor_before_applying_items() {
    let mut waiter = reconnect_waiter(reconnect_test_request(1));
    assert!(
        waiter
            .observe(&key(), &reconnect_initial_event(6, 10, vec![]), "test")
            .is_err()
    );
    assert!(
        waiter
            .observe(&key(), &reconnect_initial_event(7, 9, vec![]), "test")
            .is_err()
    );
    let stale_diff = CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
        key: key(),
        generation: TimelineGeneration(9),
        batch_id: koushi_protocol::TimelineBatchId(1),
        diffs: vec![TimelineDiff::Clear],
    });
    assert!(waiter.observe(&key(), &stale_diff, "test").is_err());
}

#[test]
fn reconnect_ignores_old_requests_and_pre_terminal_release() {
    let request = reconnect_test_request(1);
    let mut waiter = reconnect_waiter(request);
    let release = CoreEvent::Timeline(TimelineEvent::GapRepairReleased {
        key: key(),
        actor_generation: 7,
        generation: 4,
    });
    assert_eq!(
        waiter.observe(&key(), &release, "test").unwrap(),
        ReconnectPaginationStep::Wait
    );
    assert_eq!(
        waiter
            .observe(
                &key(),
                &pagination_state(Some(reconnect_test_request(2)), PaginationState::Paginating),
                "test"
            )
            .unwrap(),
        ReconnectPaginationStep::Wait
    );
    assert!(!waiter.saw_paginating());
    waiter
        .observe(
            &key(),
            &pagination_state(Some(request), PaginationState::Idle),
            "test",
        )
        .unwrap();
    assert_eq!(
        waiter.observe(&key(), &release, "test").unwrap(),
        ReconnectPaginationStep::Retry
    );
    assert_eq!(
        waiter.observe(&key(), &release, "test").unwrap(),
        ReconnectPaginationStep::Wait
    );
    let failed = CoreEvent::OperationFailed {
        request_id: request,
        failure: koushi_protocol::CoreFailure::SessionRequired,
    };
    assert!(waiter.observe(&key(), &failed, "test").is_err());
}

#[test]
fn reconnect_front_insertion_is_acceptance_evidence() {
    let request = reconnect_test_request(1);
    let mut waiter = reconnect_waiter(request);
    let insertion = CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
        key: key(),
        generation: TimelineGeneration(10),
        batch_id: koushi_protocol::TimelineBatchId(1),
        diffs: vec![TimelineDiff::PushFront {
            item: reconnect_test_items([0]).remove(0),
        }],
    });
    waiter.observe(&key(), &insertion, "test").unwrap();
    assert_eq!(
        waiter
            .observe(
                &key(),
                &pagination_state(Some(request), PaginationState::Idle),
                "test"
            )
            .unwrap(),
        ReconnectPaginationStep::Terminal
    );
}

#[test]
fn reconnect_initial_projection_rejects_missing_newest_body() {
    let bodies = reconnect_test_bodies();
    let error =
        ReconnectProjection::from_initial(&reconnect_test_items(0..20), &bodies, "reconnect test")
            .err()
            .expect("an initial projection missing newest body 20 must be rejected");

    assert!(error.contains("newest_window_count=false"));
    assert!(!error.contains("synthetic body"));
}

#[test]
fn reconnect_initial_projection_rejects_oldest_present_before_page() {
    let bodies = reconnect_test_bodies();
    let error = ReconnectProjection::from_initial(
        &reconnect_test_items(0..TIMELINE_RECONNECT_EXPECTED_BODY_COUNT),
        &bodies,
        "reconnect test",
    )
    .err()
    .expect("an initial projection containing oldest body 0 must be rejected");

    assert!(error.contains("oldest_count=1"));
    assert!(!error.contains("synthetic body"));
}

#[test]
fn reconnect_initial_projection_requires_mandatory_pagination() {
    let error = ReconnectProjection::from_initial(
        &reconnect_test_items(0..TIMELINE_RECONNECT_EXPECTED_BODY_COUNT),
        &reconnect_test_bodies(),
        "reconnect test",
    )
    .err()
    .expect("the all-21 shortcut fixture must be removed");

    assert!(error.contains("initial projection"));
    assert!(!error.contains("needs no pagination"));
}

#[test]
fn reconnect_pagination_requires_paginating_before_terminal() {
    let request_id = reconnect_test_request(1);
    let mut waiter = reconnect_waiter(request_id);

    assert_eq!(
        waiter
            .observe(
                &key(),
                &pagination_state(Some(request_id), PaginationState::Paginating),
                "reconnect test"
            )
            .expect("Paginating should be accepted"),
        ReconnectPaginationStep::Wait
    );
    assert!(waiter.saw_paginating());

    assert_eq!(
        waiter
            .observe(
                &key(),
                &pagination_state(Some(request_id), PaginationState::Idle),
                "reconnect test"
            )
            .expect("Idle after Paginating should be accepted"),
        ReconnectPaginationStep::Terminal
    );
}

#[test]
fn reconnect_projection_applies_destructive_diffs_exactly_and_rejects_duplicates() {
    let bodies = reconnect_test_bodies();
    let mut projection = ReconnectProjection::from_initial(
        &reconnect_test_items(1..TIMELINE_RECONNECT_EXPECTED_BODY_COUNT),
        &bodies,
        "reconnect test",
    )
    .expect("newest-window initial projection should be valid");
    projection
        .apply_batch(&[TimelineDiff::Remove { index: 0 }], "reconnect test")
        .expect("remove should be applied");
    assert_eq!(projection.missing_indices(), vec![0, 1]);

    let newest_window_first = reconnect_test_items([1]).remove(0);
    projection
        .apply_batch(
            &[TimelineDiff::PushFront {
                item: newest_window_first,
            }],
            "reconnect test",
        )
        .expect("push front should restore the exact newest-window body");
    let first = reconnect_test_items([0]).remove(0);
    projection
        .apply_batch(&[TimelineDiff::PushFront { item: first }], "reconnect test")
        .expect("push front should recover the oldest body");
    assert!(projection.is_complete());

    let duplicate = reconnect_test_items([0]).remove(0);
    let error = projection
        .apply_batch(
            &[TimelineDiff::Set {
                index: 1,
                item: duplicate,
            }],
            "reconnect test",
        )
        .expect_err("a destructive/set diff creating a duplicate must fail");
    assert!(error.contains("duplicate_indices=[0]"));

    projection
        .apply_batch(
            &[
                TimelineDiff::Clear,
                TimelineDiff::Reset {
                    items: reconnect_test_items(0..TIMELINE_RECONNECT_EXPECTED_BODY_COUNT),
                },
            ],
            "reconnect test",
        )
        .expect("clear/reset should rebuild the exact projection");
    assert!(projection.is_complete());
}

#[test]
fn reconnect_busy_idle_is_a_retry_fence_not_failure() {
    let request_id = reconnect_test_request(2);
    let mut waiter = reconnect_waiter(request_id);

    assert_eq!(
        waiter
            .observe(
                &key(),
                &pagination_state(Some(request_id), PaginationState::Idle),
                "reconnect test"
            )
            .expect("gap-repair admission rejection must wait for release"),
        ReconnectPaginationStep::Wait
    );
    assert!(!waiter.saw_paginating());
}

#[test]
fn reconnect_busy_idle_retries_once_after_matching_release() {
    let request_id = reconnect_test_request(3);
    let mut waiter = reconnect_waiter(request_id);

    assert_eq!(
        waiter
            .observe(
                &key(),
                &pagination_state(Some(request_id), PaginationState::Idle),
                "reconnect test"
            )
            .unwrap(),
        ReconnectPaginationStep::Wait
    );
    assert_eq!(
        waiter
            .observe(
                &key(),
                &CoreEvent::Timeline(TimelineEvent::GapPositionsUpdated {
                    key: key(),
                    actor_generation: 7,
                    generation: 4,
                    positions: Vec::new(),
                }),
                "reconnect test",
            )
            .unwrap(),
        ReconnectPaginationStep::Wait
    );
    let error = waiter
        .observe(
            &key(),
            &CoreEvent::Timeline(TimelineEvent::GapRepairReleased {
                key: key(),
                actor_generation: 8,
                generation: 4,
            }),
            "reconnect test",
        )
        .expect_err("a release from a replacement actor must fail explicitly");
    assert!(error.contains("actor generation replaced"));

    let mut waiter = reconnect_waiter(request_id);
    waiter
        .observe(
            &key(),
            &pagination_state(Some(request_id), PaginationState::Idle),
            "reconnect test",
        )
        .unwrap();
    assert_eq!(
        waiter
            .observe(
                &key(),
                &CoreEvent::Timeline(TimelineEvent::GapPositionsUpdated {
                    key: key(),
                    actor_generation: 7,
                    generation: 4,
                    positions: Vec::new(),
                }),
                "reconnect test",
            )
            .unwrap(),
        ReconnectPaginationStep::Wait
    );
    assert_eq!(
        waiter
            .observe(
                &key(),
                &CoreEvent::Timeline(TimelineEvent::GapRepairReleased {
                    key: key(),
                    actor_generation: 7,
                    generation: 3,
                }),
                "reconnect test",
            )
            .unwrap(),
        ReconnectPaginationStep::Wait
    );
    assert_eq!(
        waiter
            .observe(
                &key(),
                &CoreEvent::Timeline(TimelineEvent::GapRepairReleased {
                    key: key(),
                    actor_generation: 7,
                    generation: 4,
                }),
                "reconnect test",
            )
            .unwrap(),
        ReconnectPaginationStep::Retry
    );
    waiter.start_request(reconnect_test_request(4));
    assert_eq!(
        waiter
            .observe(
                &key(),
                &pagination_state(Some(reconnect_test_request(4)), PaginationState::Paginating),
                "reconnect test",
            )
            .unwrap(),
        ReconnectPaginationStep::Wait
    );
    assert_eq!(
        waiter
            .observe(
                &key(),
                &pagination_state(Some(reconnect_test_request(4)), PaginationState::EndReached),
                "reconnect test",
            )
            .unwrap(),
        ReconnectPaginationStep::Terminal
    );
}

#[test]
fn reconnect_duplicate_terminal_does_not_regress_completed_request() {
    let request = reconnect_test_request(1);
    let mut waiter = reconnect_waiter(request);
    waiter
        .observe(
            &key(),
            &pagination_state(Some(request), PaginationState::Paginating),
            "test",
        )
        .unwrap();
    waiter
        .observe(
            &key(),
            &pagination_state(Some(request), PaginationState::EndReached),
            "test",
        )
        .unwrap();
    assert_eq!(
        waiter
            .observe(
                &key(),
                &pagination_state(Some(request), PaginationState::EndReached),
                "test"
            )
            .unwrap(),
        ReconnectPaginationStep::Wait
    );
}

#[test]
fn reconnect_terminal_before_paginating_is_rejected() {
    let request_id = reconnect_test_request(5);
    let mut waiter = reconnect_waiter(request_id);
    let error = waiter
        .observe(
            &key(),
            &pagination_state(Some(request_id), PaginationState::EndReached),
            "reconnect test",
        )
        .expect_err("terminal before Paginating must fail");

    assert!(error.contains("before Paginating"));
}

#[test]
fn reconnect_terminal_can_precede_the_final_diff() {
    let bodies = reconnect_test_bodies();
    let mut projection = ReconnectProjection::from_initial(
        &reconnect_test_items(1..TIMELINE_RECONNECT_EXPECTED_BODY_COUNT),
        &bodies,
        "reconnect test",
    )
    .expect("20-body newest-window initial projection should be valid");
    let request_id = reconnect_test_request(6);
    let mut waiter = reconnect_waiter(request_id);
    assert_eq!(
        waiter
            .observe(
                &key(),
                &pagination_state(Some(request_id), PaginationState::Paginating),
                "reconnect test",
            )
            .unwrap(),
        ReconnectPaginationStep::Wait
    );
    assert_eq!(
        waiter
            .observe(
                &key(),
                &pagination_state(Some(request_id), PaginationState::EndReached),
                "reconnect test",
            )
            .unwrap(),
        ReconnectPaginationStep::Terminal
    );
    projection
        .apply_batch(
            &[TimelineDiff::PushBack {
                item: reconnect_test_items([0]).remove(0),
            }],
            "reconnect test",
        )
        .unwrap();
    assert!(projection.is_complete());
}

#[test]
fn reconnect_projection_rejects_undecipherable_items() {
    let bodies = reconnect_test_bodies();
    let mut items = reconnect_test_items(1..TIMELINE_RECONNECT_EXPECTED_BODY_COUNT);
    items[0].body = Some("Unable to decrypt message".to_owned());
    let error = ReconnectProjection::from_initial(&items, &bodies, "reconnect test")
        .err()
        .expect("UTD must fail closed");

    assert!(error.contains("contains UTD"));
    assert!(!error.contains("synthetic body"));
}

#[test]
fn visible_gap_selector_prefers_internal_gap_and_returns_nearest_event_bounds() {
    let mut synthetic = projection_timeline_item("$synthetic-placeholder:test", false);
    synthetic.id = TimelineItemId::Synthetic {
        synthetic_id: "placeholder".to_owned(),
    };
    let items = vec![
        projection_timeline_item("$far-left:test", false),
        projection_timeline_item("$near-left:test", false),
        synthetic,
        projection_timeline_item("$near-right:test", false),
        projection_timeline_item("$far-right:test", false),
    ];
    let top_row_id = TimelineGapId {
        topology_revision: 10,
        ordinal: 0,
    };
    let bracketed_id = TimelineGapId {
        topology_revision: 10,
        ordinal: 1,
    };

    let selected = select_visible_gap_for_qa(
        &items,
        &[
            TimelineGapPosition {
                id: top_row_id,
                before_item_index: 0,
            },
            TimelineGapPosition {
                id: bracketed_id,
                before_item_index: 3,
            },
        ],
    )
    .expect("an internally bracketed gap should be visible");

    assert_eq!(selected.id, bracketed_id);
    assert_eq!(
        selected.first_visible_event_id.as_deref(),
        Some("$near-left:test")
    );
    assert_eq!(
        selected.last_visible_event_id.as_deref(),
        Some("$near-right:test")
    );
}

#[test]
fn visible_gap_selector_chooses_newest_internal_gap_from_reversed_positions() {
    let items = vec![
        projection_timeline_item("$event-0:test", false),
        projection_timeline_item("$event-1:test", false),
        projection_timeline_item("$event-2:test", false),
        projection_timeline_item("$event-3:test", false),
        projection_timeline_item("$event-4:test", false),
    ];
    let older_gap_id = TimelineGapId {
        topology_revision: 20,
        ordinal: 0,
    };
    let newest_gap_id = TimelineGapId {
        topology_revision: 21,
        ordinal: 1,
    };

    let selected = select_visible_gap_for_qa(
        &items,
        &[
            TimelineGapPosition {
                id: newest_gap_id,
                before_item_index: 4,
            },
            TimelineGapPosition {
                id: older_gap_id,
                before_item_index: 2,
            },
        ],
    )
    .expect("the newest internally bracketed gap should be visible");

    assert_eq!(selected.id, newest_gap_id);
    assert_eq!(
        selected.first_visible_event_id.as_deref(),
        Some("$event-3:test")
    );
    assert_eq!(
        selected.last_visible_event_id.as_deref(),
        Some("$event-4:test")
    );
}

#[test]
fn visible_gap_selector_chooses_newest_top_row_gap_without_event_bounds() {
    let older_gap_id = TimelineGapId {
        topology_revision: 11,
        ordinal: 0,
    };
    let newest_gap_id = TimelineGapId {
        topology_revision: 12,
        ordinal: 1,
    };
    let selected = select_visible_gap_for_qa(
        &[projection_timeline_item("$first:test", false)],
        &[
            TimelineGapPosition {
                id: newest_gap_id,
                before_item_index: 0,
            },
            TimelineGapPosition {
                id: older_gap_id,
                before_item_index: 0,
            },
        ],
    )
    .expect("a top-row gap should support a gap-only viewport");

    assert_eq!(selected.id, newest_gap_id);
    assert_eq!(selected.first_visible_event_id, None);
    assert_eq!(selected.last_visible_event_id, None);
}

#[test]
fn visible_gap_selector_rejects_unbracketed_non_top_gaps_privately() {
    let mut synthetic = projection_timeline_item("$synthetic-placeholder:test", false);
    synthetic.id = TimelineItemId::Synthetic {
        synthetic_id: "placeholder".to_owned(),
    };
    let error = select_visible_gap_for_qa(
        &[projection_timeline_item("$left:test", false), synthetic],
        &[
            TimelineGapPosition {
                id: TimelineGapId {
                    topology_revision: 12,
                    ordinal: 0,
                },
                before_item_index: 1,
            },
            TimelineGapPosition {
                id: TimelineGapId {
                    topology_revision: 12,
                    ordinal: 1,
                },
                before_item_index: 3,
            },
        ],
    )
    .expect_err("offscreen non-top gaps should not be reported as visible");

    assert!(error.contains("item_count=2"));
    assert!(error.contains("position_count=2"));
    assert!(error.contains("min_before_item_index=1"));
    assert!(error.contains("max_before_item_index=3"));
    assert!(!error.contains("$left:test"));
}

#[test]
fn visible_gap_capture_requires_a_post_body_projection() {
    let expected_body = "detached live-tail body";
    let pre_body_items = vec![
        projection_timeline_item("$old-left:test", false),
        projection_timeline_item("$old-right:test", false),
    ];
    let old_gap_id = TimelineGapId {
        topology_revision: 30,
        ordinal: 0,
    };
    let new_gap_id = TimelineGapId {
        topology_revision: 31,
        ordinal: 0,
    };
    let mut capture = QaVisibleGapCapture::default();

    capture
        .observe_items(&pre_body_items, expected_body, "ordering test")
        .unwrap();
    capture
        .observe_gap_positions(
            &pre_body_items,
            7,
            40,
            &[TimelineGapPosition {
                id: old_gap_id,
                before_item_index: 1,
            }],
            "ordering test",
        )
        .unwrap();
    assert!(capture.projected_gap().is_none());

    let mut body_item = projection_timeline_item("$new-right:test", false);
    body_item.body = Some(expected_body.to_owned());
    let post_body_items = vec![projection_timeline_item("$new-left:test", false), body_item];
    capture
        .observe_items(&post_body_items, expected_body, "ordering test")
        .unwrap();
    assert!(capture.projected_gap().is_none());

    capture
        .observe_gap_positions(
            &post_body_items,
            7,
            41,
            &[TimelineGapPosition {
                id: new_gap_id,
                before_item_index: 1,
            }],
            "ordering test",
        )
        .unwrap();
    let (selected, (actor_generation, projection_generation)) = capture
        .projected_gap()
        .expect("the post-body projection should be captured");
    assert_eq!(selected.id, new_gap_id);
    assert_eq!(*actor_generation, 7);
    assert_eq!(*projection_generation, 41);
}

#[test]
fn finds_timeline_item_in_initial_items_by_body_substring() {
    let items = vec![
        koushi_protocol::event::TimelineItem {
            request_state: None,
            id: koushi_protocol::event::TimelineItemId::Synthetic {
                synthetic_id: "skip".to_owned(),
            },
            sender: None,
            sender_label: None,
            sender_avatar: None,
            body: Some("first item".to_owned()),
            notice_i18n: None,
            notice_category: None,
            message_kind: Default::default(),
            spoiler_spans: Vec::new(),
            timestamp_ms: None,
            in_reply_to_event_id: None,
            formatted: None,
            reply_quote: None,
            thread_root: None,
            thread_summary: None,
            media: None,
            poll: None,
            link_previews: None,
            remote_gifs: Vec::new(),
            link_ranges: Vec::new(),
            mentioned_user_ids: Vec::new(),
            mentions_room: false,
            reactions: Vec::new(),
            can_react: false,
            is_redacted: false,
            is_hidden: false,
            can_redact: false,
            is_edited: false,
            can_edit: false,
            actions: TimelineMessageActions::default(),
            send_state: None,
            display_metadata: None,
            unable_to_decrypt: None,
        },
        koushi_protocol::event::TimelineItem {
            request_state: None,
            id: koushi_protocol::event::TimelineItemId::Event {
                event_id: "$thread:test".to_owned(),
            },
            sender: Some("@b:test".to_owned()),
            sender_label: None,
            sender_avatar: None,
            body: Some("Phase 5 QA thread reply from B".to_owned()),
            notice_i18n: None,
            notice_category: None,
            message_kind: Default::default(),
            spoiler_spans: Vec::new(),
            timestamp_ms: None,
            in_reply_to_event_id: Some("$root:test".to_owned()),
            formatted: None,
            reply_quote: None,
            thread_root: None,
            thread_summary: None,
            media: None,
            poll: None,
            link_previews: None,
            remote_gifs: Vec::new(),
            link_ranges: Vec::new(),
            mentioned_user_ids: Vec::new(),
            mentions_room: false,
            reactions: Vec::new(),
            can_react: true,
            is_redacted: false,
            is_hidden: false,
            can_redact: false,
            is_edited: false,
            can_edit: true,
            actions: TimelineMessageActions::default(),
            send_state: None,
            display_metadata: None,
            unable_to_decrypt: None,
        },
    ];

    let item = find_timeline_item_with_body(&items, "thread reply from B")
        .expect("expected to find thread reply in initial items");

    assert_eq!(item.in_reply_to_event_id, Some("$root:test".to_owned()));
    assert_eq!(item.body.as_deref(), Some("Phase 5 QA thread reply from B"));
}

#[test]
fn thread_reply_missing_from_initial_items_requires_paginate_backfill() {
    let initial_items = vec![koushi_protocol::event::TimelineItem {
        request_state: None,
        id: koushi_protocol::event::TimelineItemId::Synthetic {
            synthetic_id: "placeholder".to_owned(),
        },
        sender: None,
        sender_label: None,
        sender_avatar: None,
        body: Some("Phase 5 QA message 1".to_owned()),
        notice_i18n: None,
        notice_category: None,
        message_kind: Default::default(),
        spoiler_spans: Vec::new(),
        timestamp_ms: None,
        in_reply_to_event_id: None,
        formatted: None,
        reply_quote: None,
        thread_root: None,
        thread_summary: None,
        media: None,
        poll: None,
        link_previews: None,
        remote_gifs: Vec::new(),
        link_ranges: Vec::new(),
        mentioned_user_ids: Vec::new(),
        mentions_room: false,
        reactions: Vec::new(),
        can_react: false,
        is_redacted: false,
        is_hidden: false,
        can_redact: false,
        is_edited: false,
        can_edit: false,
        actions: TimelineMessageActions::default(),
        send_state: None,
        display_metadata: None,
        unable_to_decrypt: None,
    }];

    assert!(thread_initial_items_need_paginate_backfill(
        &initial_items,
        "Phase 5 QA thread reply from B"
    ));
}

#[test]
fn thread_reply_present_in_initial_items_does_not_require_backfill() {
    let initial_items = vec![koushi_protocol::event::TimelineItem {
        request_state: None,
        id: koushi_protocol::event::TimelineItemId::Synthetic {
            synthetic_id: "thread-reply".to_owned(),
        },
        sender: Some("@b:test".to_owned()),
        sender_label: None,
        sender_avatar: None,
        body: Some("Phase 5 QA thread reply from B".to_owned()),
        notice_i18n: None,
        notice_category: None,
        message_kind: Default::default(),
        spoiler_spans: Vec::new(),
        timestamp_ms: None,
        in_reply_to_event_id: Some("$root:test".to_owned()),
        formatted: None,
        reply_quote: None,
        thread_root: None,
        thread_summary: None,
        media: None,
        poll: None,
        link_previews: None,
        remote_gifs: Vec::new(),
        link_ranges: Vec::new(),
        mentioned_user_ids: Vec::new(),
        mentions_room: false,
        reactions: Vec::new(),
        can_react: false,
        is_redacted: false,
        is_hidden: false,
        can_redact: false,
        is_edited: false,
        can_edit: false,
        actions: TimelineMessageActions::default(),
        send_state: None,
        display_metadata: None,
        unable_to_decrypt: None,
    }];

    assert!(!thread_initial_items_need_paginate_backfill(
        &initial_items,
        "Phase 5 QA thread reply from B"
    ));
}

#[test]
fn thread_reply_stops_repagination_after_end_reached() {
    assert!(thread_reply_should_repaginate_on_idle(false));
    assert!(!thread_reply_should_repaginate_on_idle(true));
}

#[test]
fn thread_summary_helper_requires_root_item_with_reply_count() {
    let summary = ThreadSummaryDto {
        reply_count: 1,
        unread_count: 0,
        latest_event_id: None,
        latest_sender: None,
        latest_sender_label: None,
        latest_body_preview: None,
        latest_timestamp_ms: None,
    };
    let root = synthetic_timeline_item("$root:test", None, None, None, Some(summary.clone()));
    let no_replies = synthetic_timeline_item(
        "$root:test",
        None,
        None,
        None,
        Some(ThreadSummaryDto {
            reply_count: 0,
            unread_count: 0,
            ..summary.clone()
        }),
    );
    let other_root =
        synthetic_timeline_item("$other:test", None, None, None, Some(summary.clone()));

    assert!(timeline_item_has_thread_summary_reply(&root, "$root:test"));
    assert!(!timeline_item_has_thread_summary_reply(
        &no_replies,
        "$root:test"
    ));
    assert!(!timeline_item_has_thread_summary_reply(
        &other_root,
        "$root:test"
    ));
}

#[test]
fn room_thread_summary_observer_waits_for_late_summary_diff() {
    let mut observer = RoomThreadSummaryObserver::new(
        "Phase 11 QA thread reply from B",
        "$reply:test",
        1,
        "$root:test",
    );
    let root_without_summary =
        synthetic_timeline_item("$root:test", Some("root message"), None, None, None);

    assert!(!observer.observe_items(&[root_without_summary]).unwrap());

    let root_with_summary = synthetic_timeline_item(
        "$root:test",
        Some("root message"),
        None,
        None,
        Some(ThreadSummaryDto {
            reply_count: 1,
            unread_count: 0,
            latest_event_id: None,
            latest_sender: None,
            latest_sender_label: None,
            latest_body_preview: None,
            latest_timestamp_ms: None,
        }),
    );

    assert!(
        !observer
            .observe_diffs(&[TimelineDiff::Set {
                index: 0,
                item: root_with_summary,
            }])
            .unwrap(),
        "the root summary alone is insufficient without Rust display activity metadata"
    );
}

#[test]
fn room_thread_summary_observer_rejects_stale_non_null_summary_until_rust_advances_it() {
    let mut observer =
        RoomThreadSummaryObserver::new("new live reply", "$reply-b:test", 2, "$root:test");
    let stale_root = synthetic_timeline_item(
        "$root:test",
        Some("root message"),
        None,
        None,
        Some(ThreadSummaryDto {
            reply_count: 1,
            unread_count: 0,
            latest_event_id: Some("$reply-a:test".to_owned()),
            latest_sender: None,
            latest_sender_label: None,
            latest_body_preview: Some("old reply".to_owned()),
            latest_timestamp_ms: Some(100),
        }),
    );
    let live_reply = synthetic_timeline_item(
        "$reply-b:test",
        Some("new live reply"),
        Some("$root:test"),
        Some("$root:test"),
        None,
    );
    assert!(!observer.observe_items(&[stale_root]).unwrap());
    assert!(!observer.observe_items(&[live_reply]).unwrap());

    let current_root = synthetic_timeline_item(
        "$root:test",
        Some("root message"),
        None,
        None,
        Some(ThreadSummaryDto {
            reply_count: 2,
            unread_count: 0,
            latest_event_id: Some("$reply-b:test".to_owned()),
            latest_sender: None,
            latest_sender_label: None,
            latest_body_preview: Some("new live reply".to_owned()),
            latest_timestamp_ms: Some(200),
        }),
    );
    assert!(
        observer
            .observe_diffs(&[TimelineDiff::Set {
                index: 0,
                item: current_root,
            }])
            .unwrap()
    );
}

#[test]
fn room_thread_summary_observer_accepts_canonical_thread_reply() {
    let mut observer = RoomThreadSummaryObserver::new(
        "Phase 11 QA thread reply from B",
        "$reply:test",
        1,
        "$root:test",
    );
    let canonical_reply = synthetic_timeline_item(
        "$reply:test",
        Some("Phase 11 QA thread reply from B"),
        Some("$root:test"),
        Some("$root:test"),
        None,
    );

    assert!(!observer.observe_items(&[canonical_reply]).unwrap());
}

#[test]
fn thread_qa_reports_canonical_reply_contract() {
    assert!(
        final_tokens_for_scenario(QaScenario::Thread)
            .contains(&"thread_projection_lifecycle=stable"),
        "the public QA summary must describe the canonical Room stream contract"
    );
}

#[test]
fn thread_relation_helper_requires_thread_root_and_validates_optional_reply_metadata() {
    let valid = synthetic_timeline_item(
        "$reply:test",
        Some("Phase 11 QA thread reply from B"),
        Some("$root:test"),
        Some("$root:test"),
        None,
    );
    let valid_thread_only = synthetic_timeline_item(
        "$reply:test",
        Some("Phase 11 QA thread reply from B"),
        None,
        Some("$root:test"),
        None,
    );
    let mismatched_reply = synthetic_timeline_item(
        "$reply:test",
        Some("Phase 11 QA thread reply from B"),
        Some("$other:test"),
        Some("$root:test"),
        None,
    );
    let missing_thread_root = synthetic_timeline_item(
        "$reply:test",
        Some("Phase 11 QA thread reply from B"),
        Some("$root:test"),
        None,
        None,
    );

    assert_thread_reply_relation(&valid, "$root:test").unwrap();
    assert_thread_reply_relation(&valid_thread_only, "$root:test").unwrap();
    assert!(assert_thread_reply_relation(&mismatched_reply, "$root:test").is_err());
    assert!(assert_thread_reply_relation(&missing_thread_root, "$root:test").is_err());
}

#[test]
fn send_queue_scenario_skips_generic_fixture_stages_and_reports_private_tokens() {
    assert!(QaScenario::SendQueue.should_run_stage(QaStage::Safety));
    assert!(QaScenario::SendQueue.should_run_stage(QaStage::LoginSync));
    assert!(!QaScenario::SendQueue.should_run_stage(QaStage::RoomSpace));
    assert!(!QaScenario::SendQueue.should_run_stage(QaStage::Timeline));
    assert!(QaScenario::SendQueue.should_run_stage(QaStage::SendQueue));
    assert!(!QaScenario::SendQueue.should_run_stage(QaStage::Reply));
    assert!(!QaScenario::SendQueue.should_run_stage(QaStage::EditRedactSearch));
    assert_eq!(
        stages_for_scenario(QaScenario::SendQueue),
        [QaStage::Safety, QaStage::LoginSync, QaStage::SendQueue]
    );

    assert_eq!(
        final_tokens_for_scenario(QaScenario::SendQueue),
        [
            "safety=ok",
            "login_sync=ok",
            "send_fail=ok",
            "resend=ok",
            "cancel_send=ok",
            "fifo=ok",
            "unsent_restart=ok",
            "display_projection_reset_fallbacks=0",
            "restore_cleanup=ok",
        ]
    );
}

#[test]
fn canned_live_tail_messages_page_reproduces_a_gap_before_the_known_latest_event() {
    let body = QaCannedMessagesPage::anchored_silent_gap(
        "$latest:example.invalid".to_owned(),
        "known latest".to_owned(),
        "$missing:example.invalid".to_owned(),
        "missing before latest".to_owned(),
        "$older:example.invalid".to_owned(),
        "@sender:example.invalid".to_owned(),
        "known older anchor".to_owned(),
    )
    .response_body()
    .expect("canned /messages response should serialize");
    let response: serde_json::Value =
        serde_json::from_slice(&body).expect("canned /messages response should be JSON");

    assert_eq!(
        response.get("start").and_then(serde_json::Value::as_str),
        Some("qa-live-tail-start")
    );
    assert!(response.get("end").is_none());
    let ids = response["chunk"]
        .as_array()
        .expect("canned chunk")
        .iter()
        .map(|event| event["event_id"].as_str().expect("event id"))
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        [
            "$latest:example.invalid",
            "$missing:example.invalid",
            "$older:example.invalid",
        ]
    );
}

#[test]
fn timeline_stress_blank_row_detection_rejects_empty_formatted_body() {
    let mut item = synthetic_timeline_item(
        "$formatted-blank:test",
        Some("plain fallback"),
        None,
        None,
        None,
    );
    item.formatted = Some(koushi_protocol::event::TimelineFormattedBody {
        html: "<p><br /></p>".to_owned(),
        plain_text: String::new(),
        code_blocks: Vec::new(),
    });
    item.body = None;

    assert!(
        !timeline_item_has_visible_payload(&item),
        "blank formatted HTML must not satisfy stress_no_blank"
    );
}

#[test]
fn scheduled_send_scenario_runs_after_timeline_and_reports_private_tokens() {
    assert_eq!(
        QaScenario::from_env_value("scheduled_send").unwrap(),
        QaScenario::ScheduledSend
    );
    assert!(QaScenario::ScheduledSend.should_run_stage(QaStage::Safety));
    assert!(QaScenario::ScheduledSend.should_run_stage(QaStage::LoginSync));
    assert!(QaScenario::ScheduledSend.should_run_stage(QaStage::RoomSpace));
    assert!(QaScenario::ScheduledSend.should_run_stage(QaStage::Timeline));
    assert!(QaScenario::ScheduledSend.should_run_stage(QaStage::ScheduledSend));
    assert!(QaScenario::ScheduledSend.suppress_matrix_identifiers());
    assert!(!QaScenario::ScheduledSend.should_run_stage(QaStage::Reply));
    assert!(!QaScenario::ScheduledSend.should_run_stage(QaStage::EditRedactSearch));

    assert_eq!(
        final_tokens_for_scenario(QaScenario::ScheduledSend),
        [
            "safety=ok",
            "login_sync=ok",
            "room_space=ok",
            "timeline=ok",
            "timeline_nav=ok",
            "hide_redacted=ok",
            "scheduled_capability=matches_server",
            "scheduled_create=ok",
            "scheduled_reschedule=ok",
            "scheduled_cancel=ok",
            "scheduled_fire=ok",
            "scheduled_thread_reply=ok",
            "restore_cleanup=ok",
        ]
    );
}

#[test]
fn edit_wait_accepts_the_edited_row_from_a_range_replacement() {
    // #1691: a batch that changes the display range's length replaces the range
    // with Remove + Insert, so the edited row can arrive as an Insert. The same
    // range can be re-inserted with the old body first, and a Set of the event
    // can carry an unrelated change; neither is the edit.
    let edited = synthetic_timeline_item("$msg1", Some("message 1 EDITED"), None, None, None);
    let original = synthetic_timeline_item("$msg1", Some("message 1"), None, None, None);
    let other = synthetic_timeline_item("$msg2", Some("message 1 EDITED"), None, None, None);
    let accepts = |diff: TimelineDiff| diff_reflects_edit(&diff, "$msg1", "EDITED");

    assert!(accepts(TimelineDiff::Insert {
        index: 0,
        item: edited.clone()
    }));
    assert!(accepts(TimelineDiff::PushBack {
        item: edited.clone()
    }));
    assert!(accepts(TimelineDiff::Reset {
        items: vec![original.clone(), edited.clone()]
    }));
    assert!(accepts(TimelineDiff::Set {
        index: 0,
        item: edited
    }));
    assert!(!accepts(TimelineDiff::Insert {
        index: 0,
        item: original.clone()
    }));
    assert!(!accepts(TimelineDiff::Insert {
        index: 0,
        item: other
    }));
    assert!(!accepts(TimelineDiff::Reset {
        items: vec![original.clone()]
    }));
    assert!(!accepts(TimelineDiff::Set {
        index: 0,
        item: original
    }));
    assert!(!accepts(TimelineDiff::Remove { index: 0 }));
}

#[tokio::test(start_paused = true)]
async fn thread_summary_then_chip_unread_observes_settled_root_from_summary_diff() {
    let timeline_key = key();
    let (mut conn, control) = crate::CoreConnection::new_for_testing(16);
    let initial_items = vec![synthetic_timeline_item(
        "$root:test",
        Some("root message"),
        None,
        None,
        None,
    )];

    let updated_root = synthetic_timeline_item(
        "$root:test",
        Some("root message"),
        None,
        None,
        Some(ThreadSummaryDto {
            reply_count: 1,
            unread_count: 1,
            latest_event_id: Some("$reply:test".to_owned()),
            latest_sender: Some("@b:test".to_owned()),
            latest_sender_label: None,
            latest_body_preview: Some("Phase 11 QA thread reply from B".to_owned()),
            latest_timestamp_ms: Some(200),
        }),
    );
    let room_reply = synthetic_timeline_item(
        "$reply:test",
        Some("Phase 11 QA thread reply from B"),
        Some("$root:test"),
        Some("$root:test"),
        None,
    );

    control.send_event(CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
        key: timeline_key.clone(),
        generation: TimelineGeneration(1),
        batch_id: koushi_protocol::TimelineBatchId(1),
        diffs: vec![
            TimelineDiff::Set {
                index: 0,
                item: updated_root,
            },
            TimelineDiff::PushBack { item: room_reply },
        ],
    }));

    let mut summary_callback_ran = false;
    let unread = wait_for_room_thread_summary_and_chip_unread(
        &mut conn,
        &timeline_key,
        &initial_items,
        "Phase 11 QA thread reply from B",
        "$reply:test",
        1,
        "$root:test",
        "wait for A room live thread summary",
        "chip dot after B thread reply",
        |_| summary_callback_ran = true,
    )
    .await
    .expect("chip dot waiter must observe the settled root updated during summary wait");

    assert!(summary_callback_ran);
    assert_eq!(unread, 1);
}

#[tokio::test(start_paused = true)]
async fn thread_summary_then_chip_unread_waits_for_delayed_unread_update() {
    let timeline_key = key();
    let (mut conn, control) = crate::CoreConnection::new_for_testing(16);
    let initial_items = vec![synthetic_timeline_item(
        "$root:test",
        Some("root message"),
        None,
        None,
        None,
    )];

    let root_with_unread = |unread_count| {
        synthetic_timeline_item(
            "$root:test",
            Some("root message"),
            None,
            None,
            Some(ThreadSummaryDto {
                reply_count: 1,
                unread_count,
                latest_event_id: Some("$reply:test".to_owned()),
                latest_sender: Some("@b:test".to_owned()),
                latest_sender_label: None,
                latest_body_preview: Some("Phase 11 QA thread reply from B".to_owned()),
                latest_timestamp_ms: Some(200),
            }),
        )
    };
    let room_reply = synthetic_timeline_item(
        "$reply:test",
        Some("Phase 11 QA thread reply from B"),
        Some("$root:test"),
        Some("$root:test"),
        None,
    );

    // First diff lands summary with unread_count=0; second diff repaints unread_count=1 via Reset.
    control.send_event(CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
        key: timeline_key.clone(),
        generation: TimelineGeneration(1),
        batch_id: koushi_protocol::TimelineBatchId(1),
        diffs: vec![
            TimelineDiff::Set {
                index: 0,
                item: root_with_unread(0),
            },
            TimelineDiff::PushBack {
                item: room_reply.clone(),
            },
        ],
    }));
    control.send_event(CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
        key: timeline_key.clone(),
        generation: TimelineGeneration(1),
        batch_id: koushi_protocol::TimelineBatchId(2),
        diffs: vec![TimelineDiff::Reset {
            items: vec![root_with_unread(1), room_reply],
        }],
    }));

    let unread = wait_for_room_thread_summary_and_chip_unread(
        &mut conn,
        &timeline_key,
        &initial_items,
        "Phase 11 QA thread reply from B",
        "$reply:test",
        1,
        "$root:test",
        "wait for A room live thread summary",
        "chip dot after B thread reply",
        |_| {},
    )
    .await
    .expect("chip dot waiter must still wait for a subsequent unread repaint when summary had 0");

    assert_eq!(unread, 1);
}

#[tokio::test(start_paused = true)]
async fn scheduled_send_fire_timeout_emits_allowlisted_diagnostic_with_counters() {
    use koushi_protocol::state_update::VersionedAppStateSnapshot;
    use koushi_state::{AppState, ScheduledSendCapability, ScheduledSendHandle, ScheduledSendItem};

    let timeline_key = key();
    let (mut conn, control) = crate::CoreConnection::new_for_testing(16);
    let mut state = AppState::default();
    state.timeline.scheduled_send_capability = ScheduledSendCapability::LocalFallback;
    state.timeline.scheduled_sends = vec![ScheduledSendItem {
        scheduled_id: "sched-private-id-1".to_owned(),
        room_id: "!private-room:example.invalid".to_owned(),
        thread_root_event_id: None,
        body: "secret scheduled fire body".to_owned(),
        send_at_ms: 1000,
        handle: ScheduledSendHandle::Local,
        is_dispatching: false,
    }];
    control.send_snapshot(VersionedAppStateSnapshot {
        generation: 1,
        state: state.clone(),
    });
    // Item leaves queue, but timeline never observes the message.
    state.timeline.scheduled_sends.clear();
    control.send_snapshot(VersionedAppStateSnapshot {
        generation: 2,
        state,
    });
    control.send_event(crate::contracts::qa_state_delta_event());

    let mut diagnostic = None;
    let error = super::wait_for_scheduled_send_fired_with_diagnostic(
        &mut conn,
        &timeline_key,
        "sched-private-id-1",
        "secret scheduled fire body",
        "scheduled_send fire",
        |line| diagnostic = Some(line.to_owned()),
    )
    .await
    .expect_err("timeout arm must fail");

    assert!(error.contains("timed out"), "{error}");
    let line = diagnostic.expect("timeout arm must emit scheduled_send_fire_failure diagnostic");
    assert_eq!(
        line,
        "scheduled_send_fire_failure arm=timeout queue_removed=true timeline_observed=false skipped=0 capability=local_fallback failure_kind=none"
    );
    assert!(!line.contains("secret") && !line.contains("sched-private"));
}

#[tokio::test(start_paused = true)]
async fn scheduled_send_fire_timeout_does_not_reset_on_periodic_state_deltas() {
    use koushi_protocol::state_update::VersionedAppStateSnapshot;
    use koushi_state::{AppState, ScheduledSendCapability, ScheduledSendHandle, ScheduledSendItem};

    let timeline_key = key();
    let (mut conn, control) = crate::CoreConnection::new_for_testing(16);
    let mut state = AppState::default();
    state.timeline.scheduled_send_capability = ScheduledSendCapability::ServerDelayedEvents;
    state.timeline.scheduled_sends = vec![ScheduledSendItem {
        scheduled_id: "sched-server-1".to_owned(),
        room_id: "!private-room:example.invalid".to_owned(),
        thread_root_event_id: None,
        body: "secret scheduled fire body".to_owned(),
        send_at_ms: 1000,
        handle: ScheduledSendHandle::Server {
            delay_id: "delay-1".to_owned(),
        },
        is_dispatching: false,
    }];
    control.send_snapshot(VersionedAppStateSnapshot {
        generation: 1,
        state,
    });

    // Simulate 10 s server-recheck deferral StateDeltas arriving indefinitely.
    let ticker = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(10));
        loop {
            interval.tick().await;
            control.send_event(crate::contracts::qa_state_delta_event());
        }
    });

    let started = tokio::time::Instant::now();
    let mut diagnostic = None;
    let error = super::wait_for_scheduled_send_fired_with_diagnostic(
        &mut conn,
        &timeline_key,
        "sched-server-1",
        "secret scheduled fire body",
        "scheduled_send fire",
        |line| diagnostic = Some(line.to_owned()),
    )
    .await
    .expect_err("periodic StateDelta events must not extend the fire deadline");
    let elapsed = started.elapsed();
    ticker.abort();

    assert_eq!(elapsed, crate::registry::EVENT_TIMEOUT);
    assert!(error.contains("timed out"), "{error}");
    assert_eq!(
        diagnostic.as_deref(),
        Some(
            "scheduled_send_fire_failure arm=timeout queue_removed=false timeline_observed=false skipped=0 capability=server_delayed_events failure_kind=none"
        )
    );
}

#[tokio::test(start_paused = true)]
async fn scheduled_send_fire_lagged_emits_allowlisted_diagnostic_with_skipped_count() {
    use koushi_protocol::state_update::VersionedAppStateSnapshot;
    use koushi_state::{AppState, ScheduledSendCapability, ScheduledSendHandle, ScheduledSendItem};

    let timeline_key = key();
    let (mut conn, control) = crate::CoreConnection::new_for_testing(2);
    let mut state = AppState::default();
    state.timeline.scheduled_send_capability = ScheduledSendCapability::LocalFallback;
    state.timeline.scheduled_sends = vec![ScheduledSendItem {
        scheduled_id: "sched-private-id-2".to_owned(),
        room_id: "!private-room:example.invalid".to_owned(),
        thread_root_event_id: None,
        body: "secret scheduled fire body".to_owned(),
        send_at_ms: 1000,
        handle: ScheduledSendHandle::Local,
        is_dispatching: false,
    }];
    control.send_snapshot(VersionedAppStateSnapshot {
        generation: 1,
        state,
    });
    // Overflow capacity-2 broadcast channel so recv_event returns EventStreamLag { skipped: 2 }.
    for _ in 0..4 {
        control.send_event(CoreEvent::Sync(crate::SyncEvent::Running));
    }

    let mut diagnostic = None;
    let error = super::wait_for_scheduled_send_fired_with_diagnostic(
        &mut conn,
        &timeline_key,
        "sched-private-id-2",
        "secret scheduled fire body",
        "scheduled_send fire",
        |line| diagnostic = Some(line.to_owned()),
    )
    .await
    .expect_err("lagged arm must fail");

    assert!(error.contains("lagged"), "{error}");
    let line = diagnostic.expect("lagged arm must emit scheduled_send_fire_failure diagnostic");
    assert_eq!(
        line,
        "scheduled_send_fire_failure arm=lagged queue_removed=false timeline_observed=false skipped=2 capability=local_fallback failure_kind=none"
    );
}

#[tokio::test(start_paused = true)]
async fn scheduled_send_fire_internal_dispatch_failure_emits_allowlisted_diagnostic() {
    use koushi_protocol::failure::{CoreFailure, TimelineFailureKind};
    use koushi_protocol::ids::{RequestId, RuntimeConnectionId};
    use koushi_protocol::state_update::VersionedAppStateSnapshot;
    use koushi_state::{AppState, ScheduledSendCapability, ScheduledSendHandle, ScheduledSendItem};

    let timeline_key = key();
    let (mut conn, control) = crate::CoreConnection::new_for_testing(16);
    let mut state = AppState::default();
    state.timeline.scheduled_send_capability = ScheduledSendCapability::LocalFallback;
    state.timeline.scheduled_sends = vec![ScheduledSendItem {
        scheduled_id: "sched-private-id-3".to_owned(),
        room_id: "!private-room:example.invalid".to_owned(),
        thread_root_event_id: None,
        body: "secret scheduled fire body".to_owned(),
        send_at_ms: 1000,
        handle: ScheduledSendHandle::Local,
        is_dispatching: false,
    }];
    control.send_snapshot(VersionedAppStateSnapshot {
        generation: 1,
        state,
    });
    control.send_event(CoreEvent::OperationFailed {
        request_id: RequestId {
            connection_id: RuntimeConnectionId(0),
            sequence: 7,
        },
        failure: CoreFailure::TimelineOperationFailed {
            kind: TimelineFailureKind::Sdk,
        },
    });

    let mut diagnostic = None;
    let error = super::wait_for_scheduled_send_fired_with_diagnostic(
        &mut conn,
        &timeline_key,
        "sched-private-id-3",
        "secret scheduled fire body",
        "scheduled_send fire",
        |line| diagnostic = Some(line.to_owned()),
    )
    .await
    .expect_err("internal dispatch failure arm must fail");

    assert!(
        error.contains("internal scheduled-send dispatch failed"),
        "{error}"
    );
    let line =
        diagnostic.expect("internal dispatch failure arm must emit diagnostic before returning");
    assert_eq!(
        line,
        "scheduled_send_fire_failure arm=internal_dispatch_failed queue_removed=false timeline_observed=false skipped=0 capability=local_fallback failure_kind=timeline_sdk"
    );
}

#[tokio::test(start_paused = true)]
async fn unsubscribe_timeline_for_qa_is_idempotent_on_already_released_key() {
    use koushi_protocol::command::{CoreCommand, TimelineCommand};

    let timeline_key = key();
    let (mut conn, mut control) = crate::CoreConnection::new_for_testing(8);
    let server = tokio::spawn(async move {
        let mut unsubscribed = Vec::new();
        while let Some(command) = control.recv_command().await {
            if let CoreCommand::Timeline(TimelineCommand::Unsubscribe { key, .. }) = command {
                unsubscribed.push(key);
            }
        }
        unsubscribed
    });

    super::unsubscribe_timeline_for_qa(&mut conn, &timeline_key, "first release")
        .await
        .expect("first unsubscribe should succeed");
    super::unsubscribe_timeline_for_qa(&mut conn, &timeline_key, "second release")
        .await
        .expect("second unsubscribe on an already-released key should remain idempotent");
    drop(conn);

    assert_eq!(
        server.await.unwrap(),
        vec![timeline_key.clone(), timeline_key]
    );
}

#[tokio::test(start_paused = true)]
async fn scheduled_send_fire_waiter_enforces_total_deadline_across_periodic_state_deltas() {
    use koushi_protocol::state_update::VersionedAppStateSnapshot;
    use koushi_state::{AppState, ScheduledSendCapability, ScheduledSendHandle, ScheduledSendItem};

    let timeline_key = key();
    let (mut conn, control) = crate::CoreConnection::new_for_testing(16);
    let mut state = AppState::default();
    state.timeline.scheduled_send_capability = ScheduledSendCapability::ServerDelayedEvents;
    state.timeline.scheduled_sends = vec![ScheduledSendItem {
        scheduled_id: "sched-periodic-delta-1".to_owned(),
        room_id: "!room:example.invalid".to_owned(),
        thread_root_event_id: None,
        body: "synthetic periodic delta fire body".to_owned(),
        send_at_ms: 1000,
        handle: ScheduledSendHandle::Server {
            delay_id: "delay-periodic-1".to_owned(),
        },
        is_dispatching: false,
    }];
    control.send_snapshot(VersionedAppStateSnapshot {
        generation: 1,
        state,
    });

    // Mirror Core's 10 s server recheck defer loop: a periodic StateDelta
    // shorter than EVENT_TIMEOUT must not reset the waiter's deadline forever.
    let delta_sender = tokio::spawn(async move {
        let _control = control;
        for _ in 0..8 {
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
            _control.send_event(crate::contracts::qa_state_delta_event());
        }
    });

    let mut diagnostic = None;
    let bounded = tokio::time::timeout(
        crate::registry::EVENT_TIMEOUT + std::time::Duration::from_secs(5),
        super::wait_for_scheduled_send_fired_with_diagnostic(
            &mut conn,
            &timeline_key,
            "sched-periodic-delta-1",
            "synthetic periodic delta fire body",
            "scheduled_send fire",
            |line| diagnostic = Some(line.to_owned()),
        ),
    )
    .await;
    delta_sender.abort();

    let error = bounded
        .expect("waiter must enforce a single EVENT_TIMEOUT deadline across periodic StateDeltas")
        .expect_err("timeout arm must fail");
    assert!(error.contains("timed out"), "{error}");
    assert_eq!(
        diagnostic.as_deref(),
        Some(
            "scheduled_send_fire_failure arm=timeout queue_removed=false timeline_observed=false skipped=0 capability=server_delayed_events failure_kind=none"
        )
    );
}

#[tokio::test(start_paused = true)]
async fn scheduled_send_create_wait_preserves_early_timeline_diff_for_fire_waiter() {
    use koushi_protocol::state_update::VersionedAppStateSnapshot;
    use koushi_state::{AppState, ScheduledSendCapability, ScheduledSendHandle, ScheduledSendItem};

    let timeline_key = key();
    let (mut conn, control) = crate::CoreConnection::new_for_testing(16);
    let mut state = AppState::default();
    state.timeline.scheduled_send_capability = ScheduledSendCapability::LocalFallback;
    control.send_snapshot(VersionedAppStateSnapshot {
        generation: 1,
        state: state.clone(),
    });

    // The fired timeline diff arrives while the create waiter is still waiting
    // for the queued scheduled-send state delta (early 250 ms fire under load).
    let sender_key = timeline_key.clone();
    let mut queued_state = state.clone();
    queued_state.timeline.scheduled_sends = vec![ScheduledSendItem {
        scheduled_id: "sched-early-1".to_owned(),
        room_id: "!room:example.invalid".to_owned(),
        thread_root_event_id: None,
        body: "early fire body".to_owned(),
        send_at_ms: 1000,
        handle: ScheduledSendHandle::Local,
        is_dispatching: false,
    }];
    let retired_state = state;
    let emitter = tokio::spawn(async move {
        tokio::task::yield_now().await;
        control.send_event(CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
            key: sender_key,
            generation: TimelineGeneration(1),
            batch_id: koushi_protocol::TimelineBatchId(1),
            diffs: vec![TimelineDiff::PushBack {
                item: synthetic_timeline_item(
                    "$early-fire:example.invalid",
                    Some("early fire body"),
                    None,
                    None,
                    None,
                ),
            }],
        }));
        tokio::task::yield_now().await;
        control.send_snapshot(VersionedAppStateSnapshot {
            generation: 2,
            state: queued_state,
        });
        control.send_event(crate::contracts::qa_state_delta_event());
        control
    });

    let (created, timeline_observed) = super::wait_for_scheduled_send_count_observing_timeline(
        &mut conn,
        &timeline_key,
        1,
        "early fire body",
        "scheduled_send fire create",
    )
    .await
    .expect("create waiter must observe the queued item");
    let control = emitter.await.unwrap();
    assert_eq!(created.timeline.scheduled_sends.len(), 1);
    assert!(
        timeline_observed,
        "early timeline diff arriving during create wait must be preserved"
    );

    // Queue now retires with no second timeline diff; fire waiter must complete immediately.
    control.send_snapshot(VersionedAppStateSnapshot {
        generation: 3,
        state: retired_state,
    });
    control.send_event(crate::contracts::qa_state_delta_event());

    super::wait_for_scheduled_send_fired_with_initial_observation(
        &mut conn,
        &timeline_key,
        "sched-early-1",
        "early fire body",
        timeline_observed,
        "scheduled_send fire",
        |_| panic!("preserved early timeline diff must not trigger failure diagnostic"),
    )
    .await
    .expect("fire waiter must complete once queue retires when diff arrived during create wait");
}
