use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch, event_id, user_id};
use matrix_sdk_ui::timeline::thread_list_service::{ThreadListItemEvent, ThreadRelationAggregate};
use matrix_sdk_ui::timeline::{Profile, TimelineDetails};
use tokio::sync::{mpsc, oneshot};

use koushi_protocol::event::{
    ThreadSummaryDto, TimelineItem, TimelineItemId, TimelineMessageActions,
};

use super::{
    ActiveSubscription, AggregateRefreshCause, AuthoritativeThreadAggregate, OperationFailureKind,
    SubscriptionTasks, THREAD_SUMMARY_PROJECTION_MAX_ROOTS, ThreadRootProjectionActivity,
    ThreadRootProjectionCompletion, ThreadRootProjectionDecision,
    ThreadRootProjectionRefreshResult, ThreadRootProjectionService,
    authoritative_thread_aggregate_from_sdk, window_thread_roots,
};
use koushi_state::ThreadRootAttention;

fn attention(unread: u32, highlight: u32) -> ThreadRootAttention {
    ThreadRootAttention { unread, highlight }
}

fn pending_task(settled: oneshot::Sender<()>) -> crate::executor::JoinHandle<()> {
    crate::executor::spawn(async move {
        let _settled = settled;
        std::future::pending::<()>().await;
    })
}

fn pending_subscription() -> (ActiveSubscription, [oneshot::Receiver<()>; 3]) {
    let (item_settled_tx, item_settled_rx) = oneshot::channel::<()>();
    let (pagination_settled_tx, pagination_settled_rx) = oneshot::channel::<()>();
    let (update_settled_tx, update_settled_rx) = oneshot::channel::<()>();
    let (pagination_request_tx, _pagination_request_rx) = mpsc::channel(1);
    let (pagination_failure_tx, _pagination_failure_rx) = mpsc::channel(1);
    (
        ActiveSubscription {
            services: BTreeMap::new(),
            pagination_request_tx,
            pagination_failure_tx,
            tasks: SubscriptionTasks::new(vec![
                pending_task(item_settled_tx),
                pending_task(pagination_settled_tx),
                pending_task(update_settled_tx),
            ]),
        },
        [item_settled_rx, pagination_settled_rx, update_settled_rx],
    )
}

async fn assert_tasks_settled(tasks: [oneshot::Receiver<()>; 3]) {
    for settled in tasks {
        // Liveness bound: an owned task that is never settled stays pending.
        let _ = crate::executor::timeout(Duration::from_secs(60), settled)
            .await
            .expect("every owned subscription task must settle");
    }
}

#[tokio::test]
async fn active_subscription_shutdown_settles_every_owned_task() {
    let (active, tasks) = pending_subscription();
    active.shutdown().await;
    assert_tasks_settled(tasks).await;
}

#[tokio::test]
async fn active_subscription_drop_aborts_every_owned_task() {
    let (active, tasks) = pending_subscription();
    drop(active);
    assert_tasks_settled(tasks).await;
}

fn test_timeline_item(event_id: &str) -> TimelineItem {
    TimelineItem {
        request_state: None,
        id: TimelineItemId::Event {
            event_id: event_id.to_owned(),
        },
        sender: None,
        sender_label: None,
        sender_avatar: None,
        body: Some("old root".to_owned()),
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
        unable_to_decrypt: None,
        actions: TimelineMessageActions::default(),
        send_state: None,
        display_metadata: None,
    }
}

fn canonical_timeline_item(event_id: &str, summary: ThreadSummaryDto) -> TimelineItem {
    let mut item = test_timeline_item(event_id);
    item.thread_summary = Some(summary);
    item
}

#[test]
fn thread_summary_projection_service_is_bounded_to_120_roots_per_room() {
    let mut service = ThreadRootProjectionService::default();
    for index in 0..THREAD_SUMMARY_PROJECTION_MAX_ROOTS {
        let activity = ThreadRootProjectionActivity {
            activity_preview_formulas: Vec::new(),
            room_id: "!room:example.invalid".to_owned(),
            root_event_id: format!("$root-{index}:example.invalid"),
            activity_event_id: format!("$reply-{index}:example.invalid"),
            activity_timestamp_ms: Some(index as u64),
            activity_sender: None,
            activity_sender_label: None,
            activity_body_preview: None,
        };
        assert!(matches!(
            service.observe(activity),
            ThreadRootProjectionDecision::StartFetch(_)
        ));
    }
    let extra = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$root-extra:example.invalid".to_owned(),
        activity_event_id: "$reply-extra:example.invalid".to_owned(),
        activity_timestamp_ms: Some(121),
        activity_sender: None,
        activity_sender_label: None,
        activity_body_preview: None,
    };
    assert_eq!(
        service.observe(extra),
        ThreadRootProjectionDecision::Retired
    );
    assert_eq!(
        service.active_activities("!room:example.invalid").len(),
        THREAD_SUMMARY_PROJECTION_MAX_ROOTS
    );
}

#[test]
fn sdk_aggregate_adapter_preserves_exact_count_and_latest_fields() {
    let aggregate = ThreadRelationAggregate {
        latest_event: Some(ThreadListItemEvent {
            event_id: event_id!("$reply:example.invalid").to_owned(),
            timestamp: MilliSecondsSinceUnixEpoch(matrix_sdk::ruma::UInt::new_saturating(42)),
            sender: user_id!("@sender:example.invalid").to_owned(),
            is_own: false,
            sender_profile: TimelineDetails::Ready(Profile {
                display_name: Some("Sender".to_owned()),
                ..Profile::default()
            }),
            content: None,
        }),
        num_replies: u32::MAX,
    };
    assert_eq!(
        authoritative_thread_aggregate_from_sdk(&aggregate),
        super::AuthoritativeThreadAggregate {
            latest_preview_formulas: Vec::new(),
            reply_count: u32::MAX,
            latest_event_id: Some("$reply:example.invalid".to_owned()),
            latest_sender: Some("@sender:example.invalid".to_owned()),
            latest_sender_label: Some("Sender".to_owned()),
            latest_body_preview: None,
            latest_timestamp_ms: Some(42),
        }
    );
}

#[test]
fn thread_root_projection_service_emits_one_bounded_fetch_and_never_retries_terminal_failure() {
    let mut service = ThreadRootProjectionService::default();
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$old-root:example.invalid".to_owned(),
        activity_event_id: "$latest-reply:example.invalid".to_owned(),
        activity_timestamp_ms: Some(1_700_000_100_000),
        activity_sender: Some("@user-b:example.invalid".to_owned()),
        activity_sender_label: Some("User B".to_owned()),
        activity_body_preview: Some("Latest preview".to_owned()),
    };

    assert_eq!(
        service.observe(activity.clone()),
        ThreadRootProjectionDecision::StartFetch(activity.clone())
    );
    assert_eq!(
        service.observe(activity.clone()),
        ThreadRootProjectionDecision::Existing(
            service
                .attempts
                .get(&(activity.room_id.clone(), activity.root_event_id.clone()))
                .expect("pending record")
                .clone()
        )
    );

    service.mark_failed(&activity, OperationFailureKind::NotFound);
    assert!(
        !service.has_pending_attempt(&activity),
        "failed hydration is terminal and must not be retried"
    );
    assert_eq!(
        service.observe(activity),
        ThreadRootProjectionDecision::Existing(
            service
                .attempts
                .get(&(
                    "!room:example.invalid".to_owned(),
                    "$old-root:example.invalid".to_owned()
                ))
                .expect("failed record")
                .clone()
        ),
        "a failed root projection is terminal and must not loop"
    );
}

#[test]
fn newer_activity_rehydrates_a_transient_root_failure_but_not_a_withheld_root() {
    for (failure_kind, expect_rehydrate) in [
        (OperationFailureKind::Network, true),
        (OperationFailureKind::Timeout, true),
        (OperationFailureKind::NotFound, false),
        (OperationFailureKind::Forbidden, false),
    ] {
        let mut service = ThreadRootProjectionService::default();
        let activity = ThreadRootProjectionActivity {
            activity_preview_formulas: Vec::new(),
            room_id: "!room:example.invalid".to_owned(),
            root_event_id: "$root:example.invalid".to_owned(),
            activity_event_id: "$reply-1:example.invalid".to_owned(),
            activity_timestamp_ms: Some(100),
            activity_sender: None,
            activity_sender_label: None,
            activity_body_preview: None,
        };
        assert!(matches!(
            service.observe(activity.clone()),
            ThreadRootProjectionDecision::StartFetch(_)
        ));
        service.mark_failed(&activity, failure_kind);

        let newer = ThreadRootProjectionActivity {
            activity_event_id: "$reply-2:example.invalid".to_owned(),
            activity_timestamp_ms: Some(200),
            ..activity.clone()
        };
        assert!(matches!(
            service.observe(newer.clone()),
            ThreadRootProjectionDecision::ActivityUpdated(_)
        ));
        let refresh = service
            .schedule_aggregate_refresh(
                &newer,
                AggregateRefreshCause::SelectedActivity,
                true,
                false,
            )
            .expect("newer activity schedules an aggregate refresh");
        assert_eq!(
            refresh.hydrate_root, expect_rehydrate,
            "{failure_kind:?}: only a transient failure rehydrates on newer activity"
        );
        assert_eq!(service.has_pending_attempt(&newer), expect_rehydrate);
    }
}

#[test]
fn aggregate_refresh_is_pending_for_dto_but_not_hydration_dedupe() {
    let mut service = ThreadRootProjectionService::default();
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$root:example.invalid".to_owned(),
        activity_event_id: "$reply:example.invalid".to_owned(),
        activity_timestamp_ms: Some(100),
        activity_sender: None,
        activity_sender_label: None,
        activity_body_preview: None,
    };
    assert!(matches!(
        service.observe(activity.clone()),
        ThreadRootProjectionDecision::StartFetch(_)
    ));
    let refresh = service
        .schedule_aggregate_refresh(
            &activity,
            AggregateRefreshCause::InitialHydration,
            true,
            false,
        )
        .expect("aggregate refresh");
    service
        .mark_ready(&activity, test_timeline_item(&activity.root_event_id), None)
        .expect("hydration terminal");

    let record = service
        .attempts
        .get(&(activity.room_id.clone(), activity.root_event_id.clone()))
        .expect("retained aggregate refresh");
    assert!(
        record.is_pending(),
        "DTO state stays pending during aggregation"
    );
    assert_eq!(record.pending_refresh(), Some(refresh));
    assert!(
        !service.has_pending_attempt(&activity),
        "an aggregate worker must not be mistaken for a hydration attempt"
    );
}

#[test]
fn active_failed_root_survives_recreated_actor_and_empty_window_reconciliation() {
    let shared = Arc::new(Mutex::new(ThreadRootProjectionService::default()));
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$old-root:example.invalid".to_owned(),
        activity_event_id: "$latest-reply:example.invalid".to_owned(),
        activity_timestamp_ms: Some(1_700_000_100_000),
        activity_sender: Some("@user-b:example.invalid".to_owned()),
        activity_sender_label: Some("User B".to_owned()),
        activity_body_preview: Some("Latest preview".to_owned()),
    };

    // First Room actor starts and fails the sole bounded attempt.
    {
        let mut service = shared.lock().expect("test service lock");
        assert!(matches!(
            service.observe(activity.clone()),
            ThreadRootProjectionDecision::StartFetch(_)
        ));
        service.mark_failed(&activity, OperationFailureKind::NotFound);
        service.reconcile_room_visibility(
            &activity.room_id,
            &HashSet::from([activity.root_event_id.clone()]),
        );
    }

    // SyncStarted replaces the Room actor, but it must consult the same
    // Room-scoped service and emit the retained terminal record instead of
    // issuing a second load_or_fetch_event.
    {
        let mut replacement_actor_service = shared.lock().expect("test service lock");
        let decision = replacement_actor_service.observe(activity.clone());
        assert!(matches!(
            decision,
            ThreadRootProjectionDecision::Existing(record)
                if record.failure_kind() == Some(OperationFailureKind::NotFound)
        ));
    }

    // A bounded empty window is only dormant visibility. The retained
    // terminal remains available to a replacement actor.
    {
        let mut service = shared.lock().expect("test service lock");
        service.reconcile_room_visibility(&activity.room_id, &HashSet::new());
        assert!(matches!(
            service.observe(activity),
            ThreadRootProjectionDecision::Existing(record)
                if record.failure_kind() == Some(OperationFailureKind::NotFound)
        ));
    }
}

#[test]
fn active_failed_root_updates_to_newest_reply_without_starting_a_second_fetch() {
    let mut service = ThreadRootProjectionService::default();
    let first_activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$old-root:example.invalid".to_owned(),
        activity_event_id: "$first-reply:example.invalid".to_owned(),
        activity_timestamp_ms: Some(1_700_000_100_000),
        activity_sender: Some("@user-a:example.invalid".to_owned()),
        activity_sender_label: Some("User A".to_owned()),
        activity_body_preview: Some("First preview".to_owned()),
    };
    assert!(matches!(
        service.observe(first_activity.clone()),
        ThreadRootProjectionDecision::StartFetch(_)
    ));
    service.reconcile_room_visibility(
        &first_activity.room_id,
        &HashSet::from([first_activity.root_event_id.clone()]),
    );
    service.mark_failed(&first_activity, OperationFailureKind::NotFound);

    let newest_activity = ThreadRootProjectionActivity {
        activity_event_id: "$newest-reply:example.invalid".to_owned(),
        activity_timestamp_ms: Some(1_700_000_200_000),
        activity_sender: Some("@user-b:example.invalid".to_owned()),
        activity_sender_label: Some("User B".to_owned()),
        activity_body_preview: Some("Newest preview".to_owned()),
        ..first_activity
    };

    assert!(matches!(
        service.observe(newest_activity),
        ThreadRootProjectionDecision::ActivityUpdated(record)
            if record.failure_kind() == Some(OperationFailureKind::NotFound)
                && record.activity.activity_event_id == "$newest-reply:example.invalid"
    ));
}

#[test]
fn same_reply_identity_edit_advances_activity_revision_boundary() {
    let existing = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$root:example.invalid".to_owned(),
        activity_event_id: "$reply:example.invalid".to_owned(),
        activity_timestamp_ms: Some(100),
        activity_sender: Some("@sender:example.invalid".to_owned()),
        activity_sender_label: Some("Sender".to_owned()),
        activity_body_preview: Some("old".to_owned()),
    };
    let edited = ThreadRootProjectionActivity {
        activity_body_preview: Some("edited".to_owned()),
        ..existing.clone()
    };

    assert!(
        super::activity_is_newer(&edited, &existing),
        "same-ID/same-timestamp effective edits must advance activity fencing"
    );
}

#[test]
fn canonical_sdk_summary_is_provisional_until_live_observation_or_refresh() {
    let mut service = ThreadRootProjectionService::default();
    service.seed_canonical_root(
        "!room:example.invalid",
        &canonical_timeline_item(
            "$root:example.invalid",
            ThreadSummaryDto {
                latest_preview_formulas: Vec::new(),
                reply_count: 1,
                unread_count: 0,
                latest_event_id: Some("$reply-a:example.invalid".to_owned()),
                latest_sender: Some("@a:example.invalid".to_owned()),
                latest_sender_label: Some("A".to_owned()),
                latest_body_preview: Some("A".to_owned()),
                latest_timestamp_ms: Some(100),
            },
        ),
    );
    let activity_b = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$root:example.invalid".to_owned(),
        activity_event_id: "$reply-b:example.invalid".to_owned(),
        activity_timestamp_ms: Some(200),
        activity_sender: Some("@b:example.invalid".to_owned()),
        activity_sender_label: Some("B".to_owned()),
        activity_body_preview: Some("B".to_owned()),
    };
    service.seed_canonical_root(
        "!room:example.invalid",
        &canonical_timeline_item(
            "$root:example.invalid",
            ThreadSummaryDto {
                latest_preview_formulas: Vec::new(),
                reply_count: 1,
                unread_count: 0,
                latest_event_id: Some(activity_b.activity_event_id.clone()),
                latest_sender: activity_b.activity_sender.clone(),
                latest_sender_label: activity_b.activity_sender_label.clone(),
                latest_body_preview: activity_b.activity_body_preview.clone(),
                latest_timestamp_ms: activity_b.activity_timestamp_ms,
            },
        ),
    );
    let provisional = service
        .current_aggregate("!room:example.invalid", "$root:example.invalid")
        .expect("retained accepted aggregate");
    assert_eq!(provisional.reply_count, 1);
    assert_eq!(
        provisional.latest_event_id.as_deref(),
        Some("$reply-a:example.invalid")
    );
    assert!(matches!(
        service.observe_live_activity(activity_b.clone()),
        ThreadRootProjectionDecision::ActivityUpdated(_)
    ));
    let live = service
        .current_aggregate("!room:example.invalid", "$root:example.invalid")
        .expect("live floor");
    assert_eq!(live.reply_count, 2);
    assert_eq!(
        live.latest_event_id.as_deref(),
        Some("$reply-b:example.invalid")
    );
    let refresh = service
        .schedule_aggregate_refresh_with_canonical_root(
            &activity_b,
            AggregateRefreshCause::SelectedActivity,
            true,
            true,
            false,
        )
        .expect("live aggregate refresh");
    let completion = service.complete_refresh(
        &refresh,
        Ok(ThreadRootProjectionRefreshResult::Aggregate(
            AuthoritativeThreadAggregate {
                latest_preview_formulas: Vec::new(),
                reply_count: 1,
                latest_event_id: Some("$reply-a:example.invalid".to_owned()),
                latest_sender: Some("@a:example.invalid".to_owned()),
                latest_sender_label: Some("A".to_owned()),
                latest_body_preview: Some("A".to_owned()),
                latest_timestamp_ms: Some(100),
            },
        )),
    );
    assert!(matches!(
        completion,
        ThreadRootProjectionCompletion::Updated(record)
            if record.aggregate.reply_count == 2
                && record.aggregate.latest_event_id.as_deref()
                    == Some("$reply-b:example.invalid")
    ));
}

#[test]
fn live_observation_does_not_recount_an_activity_already_in_exact_aggregate() {
    let mut service = ThreadRootProjectionService::default();
    let activity_a = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$root:example.invalid".to_owned(),
        activity_event_id: "$reply-a:example.invalid".to_owned(),
        activity_timestamp_ms: Some(100),
        activity_sender: Some("@a:example.invalid".to_owned()),
        activity_sender_label: Some("A".to_owned()),
        activity_body_preview: Some("A".to_owned()),
    };
    assert!(matches!(
        service.observe(activity_a.clone()),
        ThreadRootProjectionDecision::StartFetch(_)
    ));
    let refresh_a = service
        .schedule_aggregate_refresh(
            &activity_a,
            AggregateRefreshCause::InitialHydration,
            true,
            false,
        )
        .expect("initial aggregate refresh");
    let activity_b = ThreadRootProjectionActivity {
        activity_event_id: "$reply-b:example.invalid".to_owned(),
        activity_timestamp_ms: Some(200),
        activity_sender: Some("@b:example.invalid".to_owned()),
        activity_sender_label: Some("B".to_owned()),
        activity_body_preview: Some("B".to_owned()),
        ..activity_a
    };
    assert!(matches!(
        service.complete_refresh(
            &refresh_a,
            Ok(ThreadRootProjectionRefreshResult::Aggregate(
                AuthoritativeThreadAggregate {
                    latest_preview_formulas: Vec::new(),
                    reply_count: 2,
                    latest_event_id: Some(activity_b.activity_event_id.clone()),
                    latest_sender: activity_b.activity_sender.clone(),
                    latest_sender_label: activity_b.activity_sender_label.clone(),
                    latest_body_preview: activity_b.activity_body_preview.clone(),
                    latest_timestamp_ms: activity_b.activity_timestamp_ms,
                },
            )),
        ),
        ThreadRootProjectionCompletion::Updated(_)
    ));
    assert!(matches!(
        service.observe_live_activity(activity_b.clone()),
        ThreadRootProjectionDecision::ActivityUpdated(_)
    ));
    let aggregate = service
        .current_aggregate("!room:example.invalid", "$root:example.invalid")
        .expect("accepted aggregate");
    assert_eq!(aggregate.reply_count, 2);
    assert_eq!(
        aggregate.latest_event_id.as_deref(),
        Some("$reply-b:example.invalid")
    );
}

#[test]
fn newer_live_activity_floors_a_lagging_sdk_aggregate_without_double_counting() {
    let mut service = ThreadRootProjectionService::default();
    let activity_a = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$root:example.invalid".to_owned(),
        activity_event_id: "$reply-a:example.invalid".to_owned(),
        activity_timestamp_ms: Some(100),
        activity_sender: Some("@a:example.invalid".to_owned()),
        activity_sender_label: Some("A".to_owned()),
        activity_body_preview: Some("A".to_owned()),
    };
    assert!(matches!(
        service.observe(activity_a.clone()),
        ThreadRootProjectionDecision::StartFetch(_)
    ));
    let refresh_a = service
        .schedule_aggregate_refresh(
            &activity_a,
            AggregateRefreshCause::InitialHydration,
            true,
            false,
        )
        .expect("initial aggregate refresh");
    assert!(matches!(
        service.complete_refresh(
            &refresh_a,
            Ok(ThreadRootProjectionRefreshResult::Aggregate(
                super::AuthoritativeThreadAggregate {
                    latest_preview_formulas: Vec::new(),
                    reply_count: 1,
                    latest_event_id: Some(activity_a.activity_event_id.clone()),
                    latest_sender: activity_a.activity_sender.clone(),
                    latest_sender_label: activity_a.activity_sender_label.clone(),
                    latest_body_preview: activity_a.activity_body_preview.clone(),
                    latest_timestamp_ms: activity_a.activity_timestamp_ms,
                }
            )),
        ),
        super::ThreadRootProjectionCompletion::Updated(_)
    ));

    let activity_b = ThreadRootProjectionActivity {
        activity_event_id: "$reply-b:example.invalid".to_owned(),
        activity_timestamp_ms: Some(200),
        activity_sender: Some("@b:example.invalid".to_owned()),
        activity_sender_label: Some("B".to_owned()),
        activity_body_preview: Some("B".to_owned()),
        ..activity_a.clone()
    };
    assert!(matches!(
        service.observe(activity_b.clone()),
        ThreadRootProjectionDecision::ActivityUpdated(_)
    ));
    let refresh_b = service
        .schedule_aggregate_refresh(
            &activity_b,
            AggregateRefreshCause::SelectedActivity,
            true,
            false,
        )
        .expect("live aggregate refresh");
    let completion = service.complete_refresh(
        &refresh_b,
        Ok(ThreadRootProjectionRefreshResult::Aggregate(
            super::AuthoritativeThreadAggregate {
                latest_preview_formulas: Vec::new(),
                reply_count: 1,
                latest_event_id: Some(activity_a.activity_event_id),
                latest_sender: activity_a.activity_sender,
                latest_sender_label: activity_a.activity_sender_label,
                latest_body_preview: activity_a.activity_body_preview,
                latest_timestamp_ms: activity_a.activity_timestamp_ms,
            },
        )),
    );
    assert!(matches!(
        completion,
        super::ThreadRootProjectionCompletion::Updated(record)
            if record.aggregate.reply_count == 2
                && record.aggregate.latest_event_id.as_deref()
                    == Some("$reply-b:example.invalid")
    ));
}

#[test]
fn older_bundled_summary_rolls_back_only_after_event_cache_confirmation() {
    let mut service = ThreadRootProjectionService::default();
    let summary_a = ThreadSummaryDto {
        latest_preview_formulas: Vec::new(),
        reply_count: 1,
        unread_count: 0,
        latest_event_id: Some("$reply-a:example.invalid".to_owned()),
        latest_sender: Some("@a:example.invalid".to_owned()),
        latest_sender_label: Some("A".to_owned()),
        latest_body_preview: Some("A".to_owned()),
        latest_timestamp_ms: Some(100),
    };
    service.seed_canonical_root(
        "!room:example.invalid",
        &canonical_timeline_item("$root:example.invalid", summary_a.clone()),
    );
    let activity_b = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$root:example.invalid".to_owned(),
        activity_event_id: "$reply-b:example.invalid".to_owned(),
        activity_timestamp_ms: Some(200),
        activity_sender: Some("@b:example.invalid".to_owned()),
        activity_sender_label: Some("B".to_owned()),
        activity_body_preview: Some("B".to_owned()),
    };
    service.seed_canonical_root(
        "!room:example.invalid",
        &canonical_timeline_item(
            "$root:example.invalid",
            ThreadSummaryDto {
                latest_preview_formulas: Vec::new(),
                reply_count: 1,
                unread_count: 0,
                latest_event_id: Some(activity_b.activity_event_id.clone()),
                latest_sender: activity_b.activity_sender.clone(),
                latest_sender_label: activity_b.activity_sender_label.clone(),
                latest_body_preview: activity_b.activity_body_preview.clone(),
                latest_timestamp_ms: activity_b.activity_timestamp_ms,
            },
        ),
    );
    assert!(matches!(
        service.observe_live_activity(activity_b.clone()),
        ThreadRootProjectionDecision::ActivityUpdated(_)
    ));
    assert_eq!(
        service
            .current_aggregate("!room:example.invalid", "$root:example.invalid")
            .expect("live summary")
            .reply_count,
        2
    );

    // The older bundled root alone is not enough to regress B.
    service.seed_canonical_root(
        "!room:example.invalid",
        &canonical_timeline_item("$root:example.invalid", summary_a.clone()),
    );
    assert_eq!(
        service
            .current_aggregate("!room:example.invalid", "$root:example.invalid")
            .expect("retained live summary")
            .latest_event_id
            .as_deref(),
        Some("$reply-b:example.invalid")
    );
    let refresh = service
        .schedule_aggregate_refresh_with_canonical_root(
            &activity_b,
            AggregateRefreshCause::CanonicalBatch,
            true,
            true,
            false,
        )
        .expect("rollback confirmation refresh");
    let completion = service.complete_refresh(
        &refresh,
        Ok(ThreadRootProjectionRefreshResult::Aggregate(
            AuthoritativeThreadAggregate {
                latest_preview_formulas: Vec::new(),
                reply_count: summary_a.reply_count,
                latest_event_id: summary_a.latest_event_id,
                latest_sender: summary_a.latest_sender,
                latest_sender_label: summary_a.latest_sender_label,
                latest_body_preview: summary_a.latest_body_preview,
                latest_timestamp_ms: summary_a.latest_timestamp_ms,
            },
        )),
    );
    assert!(matches!(
        completion,
        ThreadRootProjectionCompletion::Updated(record)
            if record.aggregate.reply_count == 1
                && record.aggregate.latest_event_id.as_deref()
                    == Some("$reply-a:example.invalid")
    ));
}

#[test]
fn redaction_retires_live_floor_and_restores_exact_sdk_aggregate() {
    let mut service = ThreadRootProjectionService::default();
    let activity_a = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$root:example.invalid".to_owned(),
        activity_event_id: "$reply-a:example.invalid".to_owned(),
        activity_timestamp_ms: Some(100),
        activity_sender: Some("@a:example.invalid".to_owned()),
        activity_sender_label: Some("A".to_owned()),
        activity_body_preview: Some("A".to_owned()),
    };
    assert!(matches!(
        service.observe(activity_a.clone()),
        ThreadRootProjectionDecision::StartFetch(_)
    ));
    let initial = service
        .schedule_aggregate_refresh(
            &activity_a,
            AggregateRefreshCause::InitialHydration,
            true,
            false,
        )
        .expect("initial aggregate refresh");
    service.complete_refresh(
        &initial,
        Ok(ThreadRootProjectionRefreshResult::Aggregate(
            AuthoritativeThreadAggregate {
                latest_preview_formulas: Vec::new(),
                reply_count: 1,
                latest_event_id: Some(activity_a.activity_event_id.clone()),
                latest_sender: activity_a.activity_sender.clone(),
                latest_sender_label: activity_a.activity_sender_label.clone(),
                latest_body_preview: activity_a.activity_body_preview.clone(),
                latest_timestamp_ms: activity_a.activity_timestamp_ms,
            },
        )),
    );

    let activity_b = ThreadRootProjectionActivity {
        activity_event_id: "$reply-b:example.invalid".to_owned(),
        activity_timestamp_ms: Some(200),
        activity_sender: Some("@b:example.invalid".to_owned()),
        activity_sender_label: Some("B".to_owned()),
        activity_body_preview: Some("B".to_owned()),
        ..activity_a.clone()
    };
    assert!(matches!(
        service.observe(activity_b.clone()),
        ThreadRootProjectionDecision::ActivityUpdated(_)
    ));
    let refresh_b = service
        .schedule_aggregate_refresh(
            &activity_b,
            AggregateRefreshCause::SelectedActivity,
            true,
            false,
        )
        .expect("live aggregate refresh");
    service.complete_refresh(
        &refresh_b,
        Ok(ThreadRootProjectionRefreshResult::Aggregate(
            AuthoritativeThreadAggregate {
                latest_preview_formulas: Vec::new(),
                reply_count: 2,
                latest_event_id: Some(activity_b.activity_event_id.clone()),
                latest_sender: activity_b.activity_sender.clone(),
                latest_sender_label: activity_b.activity_sender_label.clone(),
                latest_body_preview: activity_b.activity_body_preview.clone(),
                latest_timestamp_ms: activity_b.activity_timestamp_ms,
            },
        )),
    );

    let older_edit = ThreadRootProjectionActivity {
        activity_body_preview: Some("A edited".to_owned()),
        ..activity_a.clone()
    };
    assert!(matches!(
        service.observe_live_activity(older_edit.clone()),
        ThreadRootProjectionDecision::Existing(_)
    ));

    assert!(service.invalidate_live_activity(
        &activity_b.room_id,
        &activity_b.root_event_id,
        &activity_b.activity_event_id,
    ));
    let removal = service
        .schedule_aggregate_refresh(&activity_b, AggregateRefreshCause::Removal, true, false)
        .expect("redaction aggregate refresh");
    assert!(matches!(
        service.complete_refresh(
            &removal,
            Ok(ThreadRootProjectionRefreshResult::Aggregate(
                AuthoritativeThreadAggregate {
                    latest_preview_formulas: Vec::new(),
                    reply_count: 1,
                    latest_event_id: Some(activity_a.activity_event_id.clone()),
                    latest_sender: activity_a.activity_sender.clone(),
                    latest_sender_label: activity_a.activity_sender_label.clone(),
                    latest_body_preview: activity_a.activity_body_preview.clone(),
                    latest_timestamp_ms: activity_a.activity_timestamp_ms,
                },
            )),
        ),
        ThreadRootProjectionCompletion::Updated(_)
    ));
    assert_eq!(
        service
            .current_aggregate(&activity_a.room_id, &activity_a.root_event_id)
            .expect("restored aggregate")
            .latest_event_id
            .as_deref(),
        Some("$reply-a:example.invalid")
    );
    assert!(matches!(
        service.observe_live_activity(older_edit),
        ThreadRootProjectionDecision::ActivityUpdated(_)
    ));
}

#[test]
fn aggregate_refresh_reconciles_count_two_to_one_to_zero() {
    let mut service = ThreadRootProjectionService::default();
    let activity_b = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$root:example.invalid".to_owned(),
        activity_event_id: "$reply-b:example.invalid".to_owned(),
        activity_timestamp_ms: Some(200),
        activity_sender: Some("@b:example.invalid".to_owned()),
        activity_sender_label: Some("B".to_owned()),
        activity_body_preview: Some("B".to_owned()),
    };
    assert!(matches!(
        service.observe(activity_b.clone()),
        ThreadRootProjectionDecision::StartFetch(_)
    ));
    let refresh = service
        .schedule_aggregate_refresh(
            &activity_b,
            AggregateRefreshCause::InitialHydration,
            true,
            false,
        )
        .expect("initial aggregate refresh");
    assert!(matches!(
        service.complete_refresh(
            &refresh,
            Ok(ThreadRootProjectionRefreshResult::Aggregate(
                super::AuthoritativeThreadAggregate {
                    latest_preview_formulas: Vec::new(),
                    reply_count: 2,
                    latest_event_id: Some("$reply-b:example.invalid".to_owned()),
                    latest_sender: Some("@b:example.invalid".to_owned()),
                    latest_sender_label: Some("B".to_owned()),
                    latest_body_preview: Some("B".to_owned()),
                    latest_timestamp_ms: Some(200),
                }
            )),
        ),
        super::ThreadRootProjectionCompletion::Updated(_)
    ));

    let activity_a = ThreadRootProjectionActivity {
        activity_event_id: "$reply-a:example.invalid".to_owned(),
        activity_timestamp_ms: Some(100),
        activity_sender: Some("@a:example.invalid".to_owned()),
        activity_sender_label: Some("A".to_owned()),
        activity_body_preview: Some("A".to_owned()),
        ..activity_b.clone()
    };
    assert!(service.invalidate_live_activity(
        &activity_b.room_id,
        &activity_b.root_event_id,
        &activity_b.activity_event_id,
    ));
    assert!(matches!(
        service.observe(activity_a.clone()),
        ThreadRootProjectionDecision::ActivityUpdated(_)
    ));
    let refresh = service
        .schedule_aggregate_refresh(
            &activity_a,
            AggregateRefreshCause::SelectedActivity,
            true,
            false,
        )
        .expect("changed activity aggregate refresh");
    let completion = service.complete_refresh(
        &refresh,
        Ok(ThreadRootProjectionRefreshResult::Aggregate(
            super::AuthoritativeThreadAggregate {
                latest_preview_formulas: Vec::new(),
                reply_count: 1,
                latest_event_id: Some("$reply-a:example.invalid".to_owned()),
                latest_sender: Some("@a:example.invalid".to_owned()),
                latest_sender_label: Some("A".to_owned()),
                latest_body_preview: Some("A".to_owned()),
                latest_timestamp_ms: Some(100),
            },
        )),
    );
    assert!(
        matches!(completion, super::ThreadRootProjectionCompletion::Updated(record)
        if record.aggregate.reply_count == 1
            && record.aggregate.latest_event_id.as_deref() == Some("$reply-a:example.invalid"))
    );

    service.reconcile_room_visibility(&activity_a.room_id, &HashSet::new());
    assert!(service.invalidate_live_activity(
        &activity_a.room_id,
        &activity_a.root_event_id,
        &activity_a.activity_event_id,
    ));
    let refresh = service
        .schedule_aggregate_refresh(&activity_a, AggregateRefreshCause::Removal, false, false)
        .expect("disappeared root aggregate refresh");
    assert!(matches!(
        service.complete_refresh(
            &refresh,
            Ok(ThreadRootProjectionRefreshResult::Aggregate(
                super::AuthoritativeThreadAggregate::default()
            )),
        ),
        super::ThreadRootProjectionCompletion::Cleared(cleared)
            if cleared.root_event_id == activity_a.root_event_id
    ));
    assert!(
        service
            .terminal_record(&activity_a.room_id, &activity_a.root_event_id)
            .is_none(),
        "authoritative aggregate zero explicitly clears the retained root"
    );
}

#[test]
fn hydrated_zero_count_for_inactive_root_retains_the_root_snapshot() {
    let mut service = ThreadRootProjectionService::default();
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$root:example.invalid".to_owned(),
        activity_event_id: "$reply:example.invalid".to_owned(),
        activity_timestamp_ms: Some(100),
        activity_sender: None,
        activity_sender_label: None,
        activity_body_preview: None,
    };
    assert!(matches!(
        service.observe(activity.clone()),
        ThreadRootProjectionDecision::StartFetch(_)
    ));
    let refresh = service
        .schedule_aggregate_refresh(&activity, AggregateRefreshCause::Removal, false, false)
        .expect("inactive hydration refresh");

    assert!(matches!(
        service.complete_refresh(
            &refresh,
            Ok(ThreadRootProjectionRefreshResult::Hydrated {
                item: test_timeline_item(&activity.root_event_id),
                aggregate: super::AuthoritativeThreadAggregate::default(),
                root_edit_event_id: None,
            }),
        ),
        super::ThreadRootProjectionCompletion::Updated(record)
            if record.activity == activity && record.item().is_some()
    ));
    assert!(
        service
            .terminal_record(&activity.room_id, &activity.root_event_id)
            .is_some(),
        "a hydrated dormant root remains retained"
    );
}

#[test]
fn aggregate_refresh_ignores_stale_completion_and_retires_exhausted_serials() {
    let mut service = ThreadRootProjectionService::default();
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$root:example.invalid".to_owned(),
        activity_event_id: "$reply:example.invalid".to_owned(),
        activity_timestamp_ms: Some(100),
        activity_sender: None,
        activity_sender_label: None,
        activity_body_preview: None,
    };
    assert!(matches!(
        service.observe(activity.clone()),
        ThreadRootProjectionDecision::StartFetch(_)
    ));
    let first = service
        .schedule_aggregate_refresh(
            &activity,
            AggregateRefreshCause::CanonicalBatch,
            true,
            false,
        )
        .expect("first refresh");
    let second = service
        .schedule_aggregate_refresh(
            &activity,
            AggregateRefreshCause::CanonicalBatch,
            true,
            false,
        )
        .expect("newer refresh");
    assert!(matches!(
        service.complete_refresh(
            &first,
            Ok(ThreadRootProjectionRefreshResult::Aggregate(
                super::AuthoritativeThreadAggregate {
                    reply_count: 9,
                    ..Default::default()
                }
            )),
        ),
        super::ThreadRootProjectionCompletion::Ignored
    ));
    assert!(matches!(
        service.complete_refresh(
            &second,
            Err(OperationFailureKind::Network),
        ),
        super::ThreadRootProjectionCompletion::Updated(record)
            if record.failure_kind() == Some(OperationFailureKind::Network)
    ));

    let record = service
        .attempts
        .get_mut(&(activity.room_id.clone(), activity.root_event_id.clone()))
        .expect("record");
    record.activity_revision = u64::MAX;
    assert!(matches!(
        service.observe(ThreadRootProjectionActivity {
            activity_event_id: "$new-reply:example.invalid".to_owned(),
            activity_timestamp_ms: Some(200),
            ..activity.clone()
        }),
        ThreadRootProjectionDecision::Retired
    ));
    assert!(
        service
            .schedule_aggregate_refresh(
                &activity,
                AggregateRefreshCause::CanonicalBatch,
                true,
                true,
            )
            .is_none()
    );
}

#[test]
fn disappeared_aggregate_error_clears_the_retained_record() {
    let mut service = ThreadRootProjectionService::default();
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$root:example.invalid".to_owned(),
        activity_event_id: "$reply:example.invalid".to_owned(),
        activity_timestamp_ms: Some(100),
        activity_sender: None,
        activity_sender_label: None,
        activity_body_preview: None,
    };
    assert!(matches!(
        service.observe(activity.clone()),
        ThreadRootProjectionDecision::StartFetch(_)
    ));
    let initial = service
        .schedule_aggregate_refresh(
            &activity,
            AggregateRefreshCause::InitialHydration,
            true,
            false,
        )
        .expect("initial refresh");
    let _ = service.complete_refresh(
        &initial,
        Ok(ThreadRootProjectionRefreshResult::Aggregate(
            super::AuthoritativeThreadAggregate {
                reply_count: 2,
                ..Default::default()
            },
        )),
    );
    service.reconcile_room_visibility(&activity.room_id, &HashSet::new());
    let disappeared = service
        .schedule_aggregate_refresh(&activity, AggregateRefreshCause::Removal, false, false)
        .expect("disappearance refresh");
    assert!(matches!(
        service.complete_refresh(&disappeared, Err(OperationFailureKind::Sdk)),
        super::ThreadRootProjectionCompletion::Updated(record)
            if record.failure_kind() == Some(OperationFailureKind::Sdk)
    ));
}

#[test]
fn reconciliation_moves_ready_and_failed_records_to_the_remaining_older_reply_without_fetching() {
    for failure_kind in [None, Some(OperationFailureKind::NotFound)] {
        let mut service = ThreadRootProjectionService::default();
        let newer = ThreadRootProjectionActivity {
            activity_preview_formulas: Vec::new(),
            room_id: "!room:example.invalid".to_owned(),
            root_event_id: "$old-root:example.invalid".to_owned(),
            activity_event_id: "$newer-reply:example.invalid".to_owned(),
            activity_timestamp_ms: Some(200),
            activity_sender: None,
            activity_sender_label: None,
            activity_body_preview: None,
        };
        let older = ThreadRootProjectionActivity {
            activity_event_id: "$older-reply:example.invalid".to_owned(),
            activity_timestamp_ms: Some(100),
            ..newer.clone()
        };
        assert!(matches!(
            service.observe(newer.clone()),
            ThreadRootProjectionDecision::StartFetch(_)
        ));
        service.reconcile_room_activities(
            &newer.room_id,
            &HashMap::from([(newer.root_event_id.clone(), newer.clone())]),
        );
        match failure_kind {
            Some(failure_kind) => {
                service.mark_failed(&newer, failure_kind);
            }
            None => {
                service.mark_ready(&newer, test_timeline_item(&newer.root_event_id), None);
            }
        }

        // An explicit redaction/removal authorizes the representative to
        // move backward; ordinary bounded-window disappearance does not.
        assert!(service.invalidate_live_activity(
            &newer.room_id,
            &newer.root_event_id,
            &newer.activity_event_id,
        ));
        service.reconcile_room_activities(
            &older.room_id,
            &HashMap::from([(older.root_event_id.clone(), older.clone())]),
        );
        assert!(matches!(
            service.observe(older.clone()),
            ThreadRootProjectionDecision::Existing(record)
                if record.activity == older
                    && record.failure_kind() == failure_kind
                    && (failure_kind.is_some() || record.item().is_some())
        ));
    }
}

#[test]
fn clearing_an_unsubscribed_room_allows_a_later_room_actor_to_start_a_fresh_attempt() {
    let mut service = ThreadRootProjectionService::default();
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$old-root:example.invalid".to_owned(),
        activity_event_id: "$reply:example.invalid".to_owned(),
        activity_timestamp_ms: Some(100),
        activity_sender: None,
        activity_sender_label: None,
        activity_body_preview: None,
    };
    assert!(matches!(
        service.observe(activity.clone()),
        ThreadRootProjectionDecision::StartFetch(_)
    ));
    assert_eq!(service.clear_room(&activity.room_id).len(), 1);
    assert!(matches!(
        service.observe(activity),
        ThreadRootProjectionDecision::StartFetch(_)
    ));
}

#[test]
fn a_confirmed_leave_forgets_thread_unread_and_its_refresh_signature() {
    let room = "!room:example.invalid";
    let root = "$root:test";
    let items = [canonical_timeline_item(
        root,
        ThreadSummaryDto {
            latest_preview_formulas: Vec::new(),
            reply_count: 1,
            unread_count: 0,
            latest_event_id: Some("$reply:test".to_owned()),
            latest_sender: None,
            latest_sender_label: None,
            latest_body_preview: None,
            latest_timestamp_ms: Some(1),
        },
    )];
    let mut service = ThreadRootProjectionService::default();
    let candidate = service.roots_needing_unread_refresh(room, &items);
    assert_eq!(candidate.len(), 1);
    service.apply_thread_unread(room, root, candidate[0].1.clone(), attention(3, 0));
    assert!(
        service
            .roots_needing_unread_refresh(room, &items)
            .is_empty()
    );

    service.clear_room(room);
    // Switching rooms retains the unread term and avoids a redundant fetch.
    assert_eq!(service.thread_unread_for(room, root).unread, 3);
    assert!(
        service
            .roots_needing_unread_refresh(room, &items)
            .is_empty()
    );

    service.forget_room_attention(room);
    assert_eq!(service.thread_unread_for(room, root).unread, 0);
    assert_eq!(service.roots_needing_unread_refresh(room, &items).len(), 1);
}

#[test]
fn dormant_terminal_completion_retains_core_record_until_room_clear() {
    let mut service = ThreadRootProjectionService::default();
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$old-root:example.invalid".to_owned(),
        activity_event_id: "$latest-reply:example.invalid".to_owned(),
        activity_timestamp_ms: Some(1_700_000_100_000),
        activity_sender: None,
        activity_sender_label: None,
        activity_body_preview: None,
    };
    assert!(matches!(
        service.observe(activity.clone()),
        ThreadRootProjectionDecision::StartFetch(_)
    ));
    service.reconcile_room_visibility(&activity.room_id, &HashSet::new());

    let completed = service
        .mark_failed(&activity, OperationFailureKind::NotFound)
        .expect("the terminal result must remain available after activity leaves");
    assert_eq!(
        completed.failure_kind(),
        Some(OperationFailureKind::NotFound)
    );
    assert!(matches!(
        service.observe(activity.clone()),
        ThreadRootProjectionDecision::Existing(record)
            if record.failure_kind() == Some(OperationFailureKind::NotFound)
    ));
    assert_eq!(service.clear_room(&activity.room_id).len(), 1);
}

#[test]
fn ready_snapshot_remains_reemittable_after_temporary_canonical_root_overlap() {
    let mut service = ThreadRootProjectionService::default();
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$old-root:example.invalid".to_owned(),
        activity_event_id: "$latest-reply:example.invalid".to_owned(),
        activity_timestamp_ms: Some(1_700_000_100_000),
        activity_sender: None,
        activity_sender_label: None,
        activity_body_preview: None,
    };
    assert!(matches!(
        service.observe(activity.clone()),
        ThreadRootProjectionDecision::StartFetch(_)
    ));
    service.reconcile_room_visibility(
        &activity.room_id,
        &HashSet::from([activity.root_event_id.clone()]),
    );
    let item = TimelineItem {
        request_state: None,
        id: TimelineItemId::Event {
            event_id: activity.root_event_id.clone(),
        },
        sender: None,
        sender_label: None,
        sender_avatar: None,
        body: Some("old root".to_owned()),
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
        unable_to_decrypt: None,
        actions: TimelineMessageActions::default(),
        send_state: None,
        display_metadata: None,
    };
    service
        .mark_ready(&activity, item, None)
        .expect("the reply remains active even while its root is canonical");

    assert!(matches!(
        service.observe(activity),
        ThreadRootProjectionDecision::Existing(record) if record.item().is_some()
    ));
}

/// #1259: the SDK thread cache's unread value is stored per root and only re-read
/// when the room-side summary identity changes.
#[test]
fn thread_unread_is_gated_on_the_room_side_summary_identity() {
    let mut service = ThreadRootProjectionService::default();
    let room = "!room:test";
    let summary_item = |latest: &str, replies: u32| {
        canonical_timeline_item(
            "$root:test",
            ThreadSummaryDto {
                latest_preview_formulas: Vec::new(),
                reply_count: replies,
                unread_count: 0,
                latest_event_id: Some(latest.to_owned()),
                latest_sender: None,
                latest_sender_label: None,
                latest_body_preview: None,
                latest_timestamp_ms: Some(1),
            },
        )
    };

    // First sight of the root: its thread cache is read once.
    let stale = service.roots_needing_unread_refresh(room, &[summary_item("$reply:test", 1)]);
    assert_eq!(stale.len(), 1);
    assert_eq!(stale[0].0, "$root:test");
    service.apply_thread_unread(room, "$root:test", stale[0].1.clone(), attention(1, 0));
    assert_eq!(
        service.thread_unread_for(room, "$root:test"),
        attention(1, 0)
    );
    assert!(service.has_tracked_unread_root(room));
    // A read in a thread outside the current room window must still recheck
    // that root, or its room badge can remain stuck indefinitely.
    assert_eq!(
        service.roots_forced_unread_refresh(room, &[]),
        vec![("$root:test".to_owned(), stale[0].1.clone())]
    );

    // An unchanged summary never re-reads the cache...
    assert!(
        service
            .roots_needing_unread_refresh(room, &[summary_item("$reply:test", 1)])
            .is_empty()
    );
    // ...while a newer summary does.
    assert_eq!(
        service
            .roots_needing_unread_refresh(room, &[summary_item("$newer:test", 2)])
            .len(),
        1
    );

    // A read clears the stored value.
    service.apply_thread_unread(
        room,
        "$root:test",
        "$newer:test:2".to_owned(),
        attention(0, 0),
    );
    assert_eq!(
        service.thread_unread_for(room, "$root:test"),
        attention(0, 0)
    );
    assert!(!service.has_tracked_unread_root(room));
    // The window enumerates exactly the roots a refresh would read.
    assert_eq!(
        window_thread_roots(&[summary_item("$newer:test", 2)]).len(),
        1
    );
}

/// #1634/#1636: the SDK learns a thread's receipts after the room summary shows the
/// reply, so a first read can legitimately return 0. A root whose latest reply is from
/// someone else but whose stored unread is still 0 is "awaiting a receipt" and must
/// keep being rechecked; a read, an own reply or a non-zero value must not.
#[test]
fn a_foreign_reply_with_zero_stored_unread_awaits_the_thread_receipt() {
    let mut service = ThreadRootProjectionService::default();
    let room = "!room:test";
    let item = |sender: Option<&str>| {
        canonical_timeline_item(
            "$root:test",
            ThreadSummaryDto {
                latest_preview_formulas: Vec::new(),
                reply_count: 1,
                unread_count: 0,
                latest_event_id: Some("$reply:test".to_owned()),
                latest_sender: sender.map(str::to_owned),
                latest_sender_label: None,
                latest_body_preview: None,
                latest_timestamp_ms: Some(1),
            },
        )
    };
    let me = Some("@me:test");
    let foreign = [item(Some("@b:test"))];
    // First read raced the receipt and stored 0.
    service.apply_thread_unread(
        room,
        "$root:test",
        "$reply:test:1".to_owned(),
        attention(0, 0),
    );
    assert!(service.has_root_awaiting_thread_receipt(room, &foreign, me));
    assert!(!service.has_root_awaiting_thread_receipt(room, &[item(Some("@me:test"))], me));
    assert!(!service.has_root_awaiting_thread_receipt(room, &[item(None)], me));
    // Once the receipt arrives the root no longer awaits.
    service.apply_thread_unread(
        room,
        "$root:test",
        "$reply:test:1".to_owned(),
        attention(1, 0),
    );
    assert!(!service.has_root_awaiting_thread_receipt(room, &foreign, me));
}

fn reply_quote(event_id: &str, state: koushi_state::ReplyQuoteState) -> koushi_state::ReplyQuote {
    koushi_state::ReplyQuote {
        event_id: event_id.to_owned(),
        sender: None,
        sender_label: None,
        body_preview: None,
        formatted: None,
        mentioned_user_ids: Vec::new(),
        media: None,
        permalink: None,
        can_open: false,
        state,
    }
}

/// A refetched root is projected from the raw event again, so its quote
/// restarts as `Loading`. The retained copy must keep the quote the room actor
/// already resolved for the same original instead of regressing the row.
#[test]
fn a_refetched_root_keeps_the_reply_quote_already_resolved_for_it() {
    use koushi_state::ReplyQuoteState;

    let mut service = ThreadRootProjectionService::default();
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: "!room:example.invalid".to_owned(),
        root_event_id: "$root:example.invalid".to_owned(),
        activity_event_id: "$reply:example.invalid".to_owned(),
        activity_timestamp_ms: Some(100),
        activity_sender: None,
        activity_sender_label: None,
        activity_body_preview: None,
    };
    assert!(matches!(
        service.observe(activity.clone()),
        ThreadRootProjectionDecision::StartFetch(_)
    ));
    let mut fetched = test_timeline_item(&activity.root_event_id);
    fetched.reply_quote = Some(reply_quote(
        "$original:example.invalid",
        ReplyQuoteState::Loading,
    ));
    let retained_quote = |service: &ThreadRootProjectionService| {
        service
            .attempts
            .get(&(activity.room_id.clone(), activity.root_event_id.clone()))
            .and_then(|record| record.item())
            .and_then(|item| item.reply_quote.clone())
            .expect("the retained root carries a quote")
    };

    service
        .mark_ready(&activity, fetched.clone(), None)
        .expect("first fetch");
    assert_eq!(retained_quote(&service).state, ReplyQuoteState::Loading);
    // The room actor resolves the retained copy.
    for item in service.root_items_mut(&activity.room_id) {
        item.reply_quote = Some(reply_quote(
            "$original:example.invalid",
            ReplyQuoteState::Ready,
        ));
    }

    service
        .mark_ready(&activity, fetched.clone(), None)
        .expect("refetch");
    assert_eq!(retained_quote(&service).state, ReplyQuoteState::Ready);

    let refresh = service
        .schedule_aggregate_refresh(&activity, AggregateRefreshCause::Removal, false, false)
        .expect("hydrating aggregate refresh");
    service.complete_refresh(
        &refresh,
        Ok(ThreadRootProjectionRefreshResult::Hydrated {
            item: fetched.clone(),
            aggregate: AuthoritativeThreadAggregate {
                reply_count: 1,
                latest_event_id: Some(activity.activity_event_id.clone()),
                ..AuthoritativeThreadAggregate::default()
            },
            root_edit_event_id: None,
        }),
    );
    assert_eq!(retained_quote(&service).state, ReplyQuoteState::Ready);

    // An edit that retargets the reply is a different quote: nothing to keep.
    fetched.reply_quote = Some(reply_quote(
        "$other:example.invalid",
        ReplyQuoteState::Loading,
    ));
    service
        .mark_ready(&activity, fetched, None)
        .expect("retargeted");
    let quote = retained_quote(&service);
    assert_eq!(quote.event_id, "$other:example.invalid");
    assert_eq!(quote.state, ReplyQuoteState::Loading);
}

#[test]
fn sender_label_falls_back_to_the_matrix_account_name() {
    // #2215: the Threads-list row is another people-facing label surface. A
    // member who never set a display name must not become "Unknown user".
    let profile = TimelineDetails::Ready(Profile::default());
    assert_eq!(
        super::sender_label(
            &koushi_state::ProfileState::default(),
            "!room:example.invalid",
            &profile,
            "@builder-bot:example.invalid",
            None,
        ),
        Some("builder-bot".to_owned())
    );
}

/// #1634: in a long room the root of a fresh thread is outside the room window and
/// is only tracked as a hydrated record. The unread refresh set, the forced set and
/// the awaiting-receipt check must all see it, and an in-window copy must not be
/// listed twice.
#[test]
fn an_off_window_hydrated_root_is_in_the_unread_root_set() {
    let mut service = ThreadRootProjectionService::default();
    let room = "!room:test";
    let item = canonical_timeline_item(
        "$root:test",
        ThreadSummaryDto {
            latest_preview_formulas: Vec::new(),
            reply_count: 1,
            unread_count: 0,
            latest_event_id: Some("$reply:test".to_owned()),
            latest_sender: Some("@b:test".to_owned()),
            latest_sender_label: None,
            latest_body_preview: None,
            latest_timestamp_ms: Some(1),
        },
    );
    service.seed_canonical_root(room, &item);
    let me = Some("@me:test");

    // The window is empty: the root is off-window.
    let expected = vec![("$root:test".to_owned(), "$reply:test:1".to_owned())];
    assert_eq!(service.roots_needing_unread_refresh(room, &[]), expected);
    assert_eq!(service.roots_forced_unread_refresh(room, &[]), expected);
    assert!(service.has_root_awaiting_thread_receipt(room, &[], me));
    assert!(
        service
            .roots_needing_unread_refresh("!other:test", &[])
            .is_empty()
    );

    // Present in the window too, it is listed once.
    assert_eq!(
        service.roots_needing_unread_refresh(room, std::slice::from_ref(&item)),
        expected
    );
}

/// A stale bundled root or an older/empty aggregate refresh must not regress
/// the SDK's latest reply below the accepted aggregate, or the room timeline
/// could never acknowledge the real latest reply.
#[test]
fn stale_summaries_and_refreshes_keep_the_sdk_latest_reply() {
    let room = "!room:example.invalid";
    let root = "$root:example.invalid";
    let summary = |id: &str, reply_count: u32, ts: u64| ThreadSummaryDto {
        latest_preview_formulas: Vec::new(),
        reply_count,
        unread_count: 0,
        latest_event_id: Some(id.to_owned()),
        latest_sender: None,
        latest_sender_label: None,
        latest_body_preview: None,
        latest_timestamp_ms: Some(ts),
    };
    let latest = "$reply-b:example.invalid";
    let older = "$reply-a:example.invalid";
    let mut service = ThreadRootProjectionService::default();
    service.seed_canonical_root(
        room,
        &canonical_timeline_item(root, summary(latest, 2, 200)),
    );
    assert!(service.can_observe_latest_reply(room, root, latest));

    // Older bundled roots, with the same count or a provisional lower count.
    for reply_count in [2, 1] {
        service.seed_canonical_root(
            room,
            &canonical_timeline_item(root, summary(older, reply_count, 100)),
        );
        assert!(
            service.can_observe_latest_reply(room, root, latest),
            "an older bundled root (count {reply_count}) regressed the latest reply"
        );
    }

    // A refresh whose aggregate is older, or names no latest event.
    let activity = ThreadRootProjectionActivity {
        activity_preview_formulas: Vec::new(),
        room_id: room.to_owned(),
        root_event_id: root.to_owned(),
        activity_event_id: latest.to_owned(),
        activity_timestamp_ms: Some(200),
        activity_sender: None,
        activity_sender_label: None,
        activity_body_preview: None,
    };
    for latest_event_id in [Some(older.to_owned()), None] {
        let refresh = service
            .schedule_aggregate_refresh_with_canonical_root(
                &activity,
                AggregateRefreshCause::CanonicalBatch,
                true,
                true,
                false,
            )
            .expect("aggregate refresh");
        service.complete_refresh(
            &refresh,
            Ok(ThreadRootProjectionRefreshResult::Aggregate(
                AuthoritativeThreadAggregate {
                    latest_preview_formulas: Vec::new(),
                    reply_count: 2,
                    latest_timestamp_ms: latest_event_id.as_ref().map(|_| 100),
                    latest_event_id,
                    latest_sender: None,
                    latest_sender_label: None,
                    latest_body_preview: None,
                },
            )),
        );
        assert!(
            service.can_observe_latest_reply(room, root, latest),
            "a stale aggregate refresh regressed the latest reply"
        );
    }
}

#[tokio::test]
async fn threads_list_actor_resolves_sender_labels_from_profile_state() {
    use koushi_protocol::event::{CoreEvent, ThreadsListEvent};
    use koushi_protocol::ids::{RequestId, RuntimeConnectionId};
    use koushi_protocol::state_update::VersionedAppStateSnapshot;
    use koushi_state::{
        AppAction, AppState, SessionAuthenticationMethod, SessionInfo, SessionState,
        ThreadsListScope, UserProfile,
    };
    use matrix_sdk::ruma::room_id;
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk_test::event_factory::EventFactory;
    use tokio::sync::{broadcast, watch};

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!room:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    let bob = user_id!("@bob:example.invalid");
    let root_id = event_id!("$root:example.invalid");
    let reply_id = event_id!("$reply:example.invalid");

    let reply_event = EventFactory::new()
        .room(room_id)
        .sender(bob)
        .text_msg("Reply in thread")
        .event_id(reply_id)
        .into_raw_sync()
        .cast_unchecked();
    let thread_root = EventFactory::new()
        .room(room_id)
        .sender(alice)
        .text_msg("Thread root")
        .event_id(root_id)
        .with_bundled_thread_summary(reply_event, 1, false)
        .into_raw();

    server
        .mock_room_threads()
        .ok(vec![thread_root], None)
        .mock_once()
        .mount()
        .await;
    let _room = server.sync_joined_room(&client, room_id).await;

    let session = Arc::new(koushi_sdk::MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: server.uri(),
            user_id: "@viewer:example.invalid".to_owned(),
            device_id: "VIEWER".to_owned(),
            authentication_method: SessionAuthenticationMethod::Password,
        },
    ));

    let mut state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: server.uri(),
            user_id: "@viewer:example.invalid".to_owned(),
            device_id: "VIEWER".to_owned(),
            authentication_method: SessionAuthenticationMethod::Password,
        }),
        ..AppState::default()
    };
    state
        .profile
        .local_aliases
        .insert(alice.to_string(), "Alice Alias".to_owned());
    state.profile.users.insert(
        bob.to_string(),
        UserProfile {
            user_id: bob.to_string(),
            display_name: Some("Bob Global".to_owned()),
            display_label: "Bob Global".to_owned(),
            original_display_label: "Bob Global".to_owned(),
            mention_search_terms: Vec::new(),
            avatar: None,
        },
    );
    state
        .profile
        .room_users
        .entry(room_id.to_string())
        .or_default()
        .insert(
            bob.to_string(),
            UserProfile {
                user_id: bob.to_string(),
                display_name: Some("Bob in Room".to_owned()),
                display_label: "Bob in Room".to_owned(),
                original_display_label: "Bob in Room".to_owned(),
                mention_search_terms: Vec::new(),
                avatar: None,
            },
        );
    let (_snapshot_tx, snapshot_rx) = watch::channel(VersionedAppStateSnapshot {
        generation: 1,
        state,
    });

    let (action_tx, mut action_rx) = mpsc::channel(16);
    let (event_tx, mut event_rx) = broadcast::channel(16);
    let actor = super::ThreadsListActor::spawn(session, action_tx, event_tx, snapshot_rx);

    let request_id = RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: 1,
    };
    assert!(
        actor
            .open(
                request_id,
                ThreadsListScope::Room {
                    room_id: room_id.to_string(),
                },
                vec![room_id.to_string()],
            )
            .await
    );

    let actions = crate::executor::timeout(Duration::from_secs(10), action_rx.recv())
        .await
        .expect("timed out waiting for ThreadsListOpened action")
        .expect("action channel closed");
    let action_items = match actions.as_slice() {
        [AppAction::ThreadsListOpened { items, .. }] => items,
        other => panic!("expected ThreadsListOpened action, got {other:?}"),
    };
    assert_eq!(action_items.len(), 1);
    assert_eq!(
        action_items[0].root_sender_label.as_deref(),
        Some("Alice Alias")
    );
    assert_eq!(
        action_items[0].latest_sender_label.as_deref(),
        Some("Bob in Room")
    );

    let event = crate::executor::timeout(Duration::from_secs(10), event_rx.recv())
        .await
        .expect("timed out waiting for ThreadsListEvent::Opened")
        .expect("event channel closed");
    let event_items = match event {
        CoreEvent::ThreadsList(ThreadsListEvent::Opened { items, .. }) => items,
        other => panic!("expected ThreadsListEvent::Opened, got {other:?}"),
    };
    assert_eq!(event_items.len(), 1);
    assert_eq!(
        event_items[0].root_sender_label.as_deref(),
        Some("Alice Alias")
    );
    assert_eq!(
        event_items[0].latest_sender_label.as_deref(),
        Some("Bob in Room")
    );

    assert!(actor.shutdown().await);
}

/// #2795: the scheduled recheck only rereads roots that are still outstanding
/// (nonzero unread/highlight or a raced zero receipt), never settled window
/// roots. A targeted thread read finds one root's candidate by identity.
#[test]
fn outstanding_unread_refresh_and_targeted_candidate_follow_root_identity() {
    let mut service = ThreadRootProjectionService::default();
    let room = "!room:test";
    let summary_item = |root: &str, sender: &str| {
        canonical_timeline_item(
            root,
            ThreadSummaryDto {
                latest_preview_formulas: Vec::new(),
                reply_count: 1,
                unread_count: 0,
                latest_event_id: Some(format!("$reply-{root}:test")),
                latest_sender: Some(sender.to_owned()),
                latest_sender_label: None,
                latest_body_preview: Some("reply".to_owned()),
                latest_timestamp_ms: Some(1),
            },
        )
    };
    let awaiting = summary_item("$awaiting:test", "@b:test");
    let settled = summary_item("$settled:test", "@me:test");
    let unread = summary_item("$unread:test", "@b:test");
    let items = [awaiting.clone(), settled.clone(), unread.clone()];
    let me = Some("@me:test");

    for item in &items {
        service.seed_canonical_root(room, item);
        let TimelineItemId::Event { event_id } = &item.id else {
            panic!("event item")
        };
        let candidate = service
            .unread_refresh_candidate_for_root(room, event_id, Some(item))
            .expect("window candidate");
        let attention = if event_id == "$unread:test" {
            attention(2, 0)
        } else {
            attention(0, 0)
        };
        service.apply_thread_unread_with_sender(
            room,
            event_id,
            candidate.1,
            attention,
            candidate.2,
        );
    }

    let outstanding = service.roots_outstanding_unread_refresh_with_sender(room, &items, me);
    let roots = outstanding
        .iter()
        .map(|(root, _, _)| root.as_str())
        .collect::<Vec<_>>();
    assert_eq!(roots, vec!["$awaiting:test", "$unread:test"]);
    assert!(service.has_stored_root_awaiting_thread_receipt(room, me));
    // Canonical roots can have unread observations even without a summary attempt.
    service
        .attempts
        .remove(&(room.to_owned(), "$awaiting:test".to_owned()));
    assert!(service.has_stored_root_awaiting_thread_receipt(room, me));

    // A targeted read for the settled root reads only that root.
    let target = service
        .unread_refresh_candidate_for_root(room, "$settled:test", Some(&settled))
        .expect("targeted candidate");
    assert_eq!(target.0, "$settled:test");

    service.apply_thread_unread_with_sender(
        room,
        "$awaiting:test",
        target.1,
        attention(1, 0),
        Some("@b:test".to_owned()),
    );
    assert!(!service.has_stored_root_awaiting_thread_receipt(room, me));
    let outstanding = service.roots_outstanding_unread_refresh(room, &items, me);
    assert_eq!(
        outstanding
            .iter()
            .map(|(root, _)| root.as_str())
            .collect::<Vec<_>>(),
        vec!["$awaiting:test", "$unread:test"]
    );
}
