use koushi_protocol::event::{TimelineDiff, TimelineItem};

use super::{Observed, PaginationDirection, ProjectionMirror, require_unpaginated_premise};
use crate::event_wait::projection_timeline_item;

fn row(body: &str) -> TimelineItem {
    let mut item = projection_timeline_item(body, false);
    item.body = Some(body.to_owned());
    item
}

/// The newest row can already be projected when the paginating loop starts
/// (it arrives with `InitialItems` or an earlier page): no later diff names it.
#[test]
fn a_row_delivered_by_initial_items_counts_as_projected() {
    let mut mirror = ProjectionMirror::default();
    mirror.reset_to(&[row("a"), row("newest")]);
    assert!(mirror.contains("newest"));
}

#[test]
fn a_diff_applied_to_the_mirror_projects_its_row() {
    let mut mirror = ProjectionMirror::default();
    mirror.reset_to(&[row("a")]);
    mirror.apply(&TimelineDiff::PushBack {
        item: row("newest"),
    });
    assert!(mirror.contains("newest"));
    mirror.apply(&TimelineDiff::Set {
        index: 1,
        item: row("edited"),
    });
    assert!(!mirror.contains("newest") && mirror.contains("edited"));
    mirror.apply(&TimelineDiff::Remove { index: 0 });
    assert!(!mirror.contains("a"));
    mirror.apply(&TimelineDiff::Truncate { length: 0 });
    assert!(!mirror.contains("edited"));
}

#[test]
fn reset_and_clear_replace_the_projection() {
    let mut mirror = ProjectionMirror::default();
    mirror.apply(&TimelineDiff::Reset {
        items: vec![row("x"), row("y")],
    });
    assert!(mirror.contains("y"));
    mirror.apply(&TimelineDiff::Clear);
    assert!(!mirror.contains("y"));
}

fn observed(direction: PaginationDirection) -> Observed<'static> {
    Observed::new(direction, "anchor")
}

#[test]
fn forward_accepts_a_seeded_row() {
    let mut o = observed(PaginationDirection::Forward);
    o.reset_to(&[row("a"), row("anchor")]);
    assert!(o.projected);
}

#[test]
fn forward_accepts_a_reset_holding_the_row() {
    let mut o = observed(PaginationDirection::Forward);
    o.apply_diffs(&[TimelineDiff::Reset {
        items: vec![row("anchor")],
    }]);
    assert!(o.projected);
}

#[test]
fn backward_rejects_a_seeded_row() {
    let mut o = observed(PaginationDirection::Backward);
    o.reset_to(&[row("anchor"), row("b")]);
    assert!(o.mirror.contains("anchor"));
    assert!(!o.projected);
}

#[test]
fn backward_rejects_a_reset_replaying_the_row() {
    let mut o = observed(PaginationDirection::Backward);
    o.apply_diffs(&[TimelineDiff::Reset {
        items: vec![row("anchor")],
    }]);
    assert!(!o.projected);
}

#[test]
fn backward_rejects_a_set_or_push_back_of_the_row() {
    let mut o = observed(PaginationDirection::Backward);
    o.apply_diffs(&[
        TimelineDiff::PushBack { item: row("x") },
        TimelineDiff::Set {
            index: 0,
            item: row("anchor"),
        },
        TimelineDiff::PushBack {
            item: row("anchor"),
        },
    ]);
    assert!(!o.projected);
}

#[test]
fn backward_rejects_diff_before_any_accepted_page() {
    let mut o = observed(PaginationDirection::Backward);
    o.apply_diffs(&[TimelineDiff::PushFront {
        item: row("anchor"),
    }]);
    assert!(o.contaminated_before_pagination);
    assert!(!o.projected);
    assert_eq!(o.target_origin_page, None);
}

#[test]
fn backward_accepts_a_page_that_adds_the_row() {
    let mut o = observed(PaginationDirection::Backward);
    o.on_page_accepted();
    o.apply_diffs(&[TimelineDiff::PushFront {
        item: row("anchor"),
    }]);
    assert!(o.projected);
    assert_eq!(o.target_origin_page, Some(1));
    assert!(!o.contaminated_before_pagination);
    let mut o = observed(PaginationDirection::Backward);
    o.on_page_accepted();
    o.on_page_accepted();
    o.apply_diffs(&[TimelineDiff::Insert {
        index: 0,
        item: row("anchor"),
    }]);
    assert!(o.projected);
    assert_eq!(o.target_origin_page, Some(2));
}

/// Forward: the EndReached gate reads the final projection, so a row that was
/// projected and then removed must not count (the flag is not sticky).
fn forward_with_row() -> Observed<'static> {
    let mut o = observed(PaginationDirection::Forward);
    o.reset_to(&[row("a"), row("anchor")]);
    assert!(o.projected);
    o
}

#[test]
fn forward_reset_without_the_row_unprojects_it() {
    let mut o = forward_with_row();
    o.apply_diffs(&[TimelineDiff::Reset {
        items: vec![row("a")],
    }]);
    assert!(!o.projected);
}

#[test]
fn forward_remove_of_the_row_unprojects_it() {
    let mut o = forward_with_row();
    o.apply_diffs(&[TimelineDiff::Remove { index: 1 }]);
    assert!(!o.projected);
}

#[test]
fn forward_truncate_past_the_row_unprojects_it() {
    let mut o = forward_with_row();
    o.apply_diffs(&[TimelineDiff::Truncate { length: 1 }]);
    assert!(!o.projected);
}

#[test]
fn forward_row_removed_then_re_added_is_projected_again() {
    let mut o = forward_with_row();
    o.apply_diffs(&[TimelineDiff::Remove { index: 1 }]);
    o.apply_diffs(&[TimelineDiff::PushBack {
        item: row("anchor"),
    }]);
    assert!(o.projected);
}

/// Backward: a page's add stays proof; removals never invent or revoke the
/// diff-add rule, and a removal alone does not project anything.
#[test]
fn backward_removals_never_project_the_row() {
    let mut o = observed(PaginationDirection::Backward);
    o.reset_to(&[row("anchor"), row("b")]);
    o.apply_diffs(&[
        TimelineDiff::Remove { index: 1 },
        TimelineDiff::Truncate { length: 0 },
        TimelineDiff::Reset {
            items: vec![row("anchor")],
        },
    ]);
    assert!(!o.projected);
}

#[test]
fn backward_add_then_remove_keeps_the_page_proof() {
    let mut o = observed(PaginationDirection::Backward);
    o.on_page_accepted();
    o.apply_diffs(&[TimelineDiff::PushFront {
        item: row("anchor"),
    }]);
    o.apply_diffs(&[TimelineDiff::Remove { index: 0 }]);
    assert!(o.projected);
    assert_eq!(o.target_origin_page, Some(1));
}

/// #2043: a jump into a gap-free run of the room cache opens on the whole run.
/// A view that already holds the target before any page measures nothing, in
/// either direction, so the stage refuses it instead of passing or blaming
/// pagination.
#[test]
fn a_view_opened_with_its_target_fails_the_premise() {
    let mut initial = ProjectionMirror::default();
    initial.reset_to(&[row("created the room"), row("oldest"), row("anchor")]);
    for label in ["forward", "backward"] {
        let error = require_unpaginated_premise(label, &initial, "oldest").unwrap_err();
        assert!(error.contains("premise"), "{error}");
    }
}

#[test]
fn a_view_opened_without_its_target_meets_the_premise() {
    let mut initial = ProjectionMirror::default();
    initial.reset_to(&[row("anchor"), row("newer")]);
    assert!(require_unpaginated_premise("backward", &initial, "oldest").is_ok());
    assert!(require_unpaginated_premise("forward", &initial, "newest").is_ok());
}

fn focused_key() -> crate::TimelineKey {
    crate::TimelineKey {
        account_key: crate::AccountKey("fixture:example.invalid".to_owned()),
        kind: crate::TimelineKind::Focused {
            room_id: "!room:example.invalid".to_owned(),
            event_id: "$anchor:example.invalid".to_owned(),
        },
    }
}

#[tokio::test(start_paused = true)]
async fn anchored_backward_rejects_initial_page_that_already_contains_target() {
    use koushi_protocol::TimelineGeneration;
    use koushi_protocol::command::{CoreCommand, TimelineCommand};
    use koushi_protocol::event::{CoreEvent, TimelineEvent};

    let key = focused_key();
    let (mut conn, mut control) = crate::CoreConnection::new_for_testing(16);
    let server_key = key.clone();
    let server = tokio::spawn(async move {
        let mut paginate_commands = 0_usize;
        while let Some(command) = control.recv_command().await {
            match command {
                CoreCommand::Timeline(TimelineCommand::EnsureSubscribed {
                    request_id,
                    key,
                    ..
                }) if key == server_key => {
                    control.send_event(CoreEvent::Timeline(TimelineEvent::InitialItems {
                        request_id: Some(request_id),
                        cause_request_id: Some(request_id),
                        key,
                        actor_generation: 1,
                        generation: TimelineGeneration(1),
                        items: vec![row("seeded-0"), row("seeded-195")],
                    }));
                }
                CoreCommand::Timeline(TimelineCommand::Paginate { .. }) => {
                    paginate_commands += 1;
                }
                _ => {}
            }
        }
        paginate_commands
    });

    let error = super::paginate_anchored_backward_to(&mut conn, &key, "seeded-0")
        .await
        .expect_err("initial page containing target must fail the backward premise");
    assert!(error.contains("anchored backward premise"), "{error}");
    drop(conn);
    assert_eq!(
        server.await.unwrap(),
        0,
        "premise failure must stop before requesting any backward page"
    );
}

#[tokio::test(start_paused = true)]
async fn anchored_backward_paginates_with_small_page_limit_when_background_backfill_is_isolated() {
    use koushi_protocol::command::{AppCommand, CoreCommand, TimelineCommand};
    use koushi_protocol::event::{CoreEvent, PaginationState, TimelineEvent};
    use koushi_protocol::state_update::VersionedAppStateSnapshot;
    use koushi_protocol::{TimelineBatchId, TimelineGeneration};
    use koushi_state::{
        ActivityMarkReadState, ActivityState, ActivityStream, ActivityTab, AppState,
        SearchCrawlerSpeed,
    };

    let key = focused_key();
    let (mut conn, mut control) = crate::CoreConnection::new_for_testing(32);

    // Aggregate `--scenario=all` state right before `QaStage::Reply`:
    // `run_activity_stage` left Activity open, and `search_crawler` is at its
    // default `Standard` speed after `CRAWLER_STARTUP_DELAY`.
    let mut state = AppState {
        activity: ActivityState::Open {
            active_tab: ActivityTab::Unread,
            recent: ActivityStream::default(),
            unread: ActivityStream::default(),
            mark_read: ActivityMarkReadState::Idle,
        },
        ..AppState::default()
    };
    state.settings.values.search_crawler.speed = SearchCrawlerSpeed::Standard;
    let initial_state = state.clone();
    control.send_snapshot(VersionedAppStateSnapshot {
        generation: 1,
        state: initial_state,
    });

    let server_key = key.clone();
    let server = tokio::spawn(async move {
        let mut generation = 1_u64;
        let mut requested_page_limits = Vec::new();
        let mut close_activity_seen = false;
        let mut pause_crawler_seen = false;
        let mut restore_crawler_seen = false;
        let mut page_number = 0_usize;

        while let Some(command) = control.recv_command().await {
            match command {
                CoreCommand::App(AppCommand::CloseActivity { .. }) => {
                    close_activity_seen = true;
                    state.activity = ActivityState::Closed {
                        last_selected_tab: ActivityTab::Unread,
                    };
                    generation += 1;
                    control.send_snapshot(VersionedAppStateSnapshot {
                        generation,
                        state: state.clone(),
                    });
                    control.send_event(crate::contracts::qa_state_delta_event());
                }
                CoreCommand::App(AppCommand::UpdateSettings { patch, .. }) => {
                    if let Some(crawler) = patch.search_crawler {
                        if crawler.speed == SearchCrawlerSpeed::Paused {
                            pause_crawler_seen = true;
                        } else if crawler.speed == SearchCrawlerSpeed::Standard {
                            restore_crawler_seen = true;
                        }
                        state.settings.values.search_crawler = crawler;
                        generation += 1;
                        control.send_snapshot(VersionedAppStateSnapshot {
                            generation,
                            state: state.clone(),
                        });
                        control.send_event(crate::contracts::qa_state_delta_event());
                    }
                }
                CoreCommand::Timeline(TimelineCommand::EnsureSubscribed {
                    request_id,
                    key,
                    ..
                }) if key == server_key => {
                    // Model the real cache-gap failure: if either Activity is
                    // still open or SearchCrawler is still active, background
                    // backfill has already closed the cache gap so page 1 opens
                    // with `seeded-0` already visible.
                    let background_backfill_closed_gap =
                        !matches!(state.activity, ActivityState::Closed { .. })
                            || state.settings.values.search_crawler.speed
                                != SearchCrawlerSpeed::Paused;
                    let initial_items = if background_backfill_closed_gap {
                        vec![row("seeded-0"), row("seeded-100"), row("seeded-195")]
                    } else {
                        vec![row("seeded-190"), row("seeded-195")]
                    };
                    control.send_event(CoreEvent::Timeline(TimelineEvent::InitialItems {
                        request_id: Some(request_id),
                        cause_request_id: Some(request_id),
                        key,
                        actor_generation: 1,
                        generation: TimelineGeneration(1),
                        items: initial_items,
                    }));
                }
                CoreCommand::Timeline(TimelineCommand::Paginate {
                    request_id,
                    key,
                    direction: PaginationDirection::Backward,
                    event_count,
                }) if key == server_key => {
                    requested_page_limits.push(event_count);
                    page_number += 1;
                    control.send_event(CoreEvent::Timeline(
                        TimelineEvent::PaginationStateChanged {
                            request_id: Some(request_id),
                            key: key.clone(),
                            direction: PaginationDirection::Backward,
                            state: PaginationState::Paginating,
                            prepend_expected: None,
                        },
                    ));
                    let added = if page_number == 1 {
                        row("seeded-100")
                    } else {
                        row("seeded-0")
                    };
                    control.send_event(CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                        key: key.clone(),
                        generation: TimelineGeneration(1),
                        batch_id: TimelineBatchId(page_number as u64),
                        diffs: vec![TimelineDiff::PushFront { item: added }],
                    }));
                    control.send_event(CoreEvent::Timeline(
                        TimelineEvent::PaginationStateChanged {
                            request_id: Some(request_id),
                            key,
                            direction: PaginationDirection::Backward,
                            state: PaginationState::Idle,
                            prepend_expected: Some(true),
                        },
                    ));
                }
                _ => {}
            }
        }
        (
            close_activity_seen,
            pause_crawler_seen,
            restore_crawler_seen,
            requested_page_limits,
        )
    });

    let guard = super::prepare_anchored_gap_isolation(&mut conn)
        .await
        .expect("gap isolation should succeed");
    let proof = super::paginate_anchored_backward_to(&mut conn, &key, "seeded-0")
        .await
        .expect("isolated anchored view must open without seeded-0 and reach it via pagination");
    assert_eq!(
        proof,
        super::AnchoredBackwardProof {
            attempts: 2,
            accepted_pages: 2,
            declined_pages: 0,
            prepended_rows: 2,
            target_origin_page: 2,
        },
        "target must be absent on initial/page 1 and added on accepted page 2"
    );
    super::restore_anchored_gap_isolation(&mut conn, guard)
        .await
        .expect("restoring search crawler settings should succeed");
    drop(conn);

    let (close_activity_seen, pause_crawler_seen, restore_crawler_seen, requested_page_limits) =
        server.await.unwrap();
    assert!(
        close_activity_seen,
        "open Activity must be closed before seeding the gap"
    );
    assert!(
        pause_crawler_seen,
        "SearchCrawler must be paused before seeding the gap"
    );
    assert!(
        restore_crawler_seen,
        "SearchCrawler speed must be restored afterwards"
    );
    assert_eq!(
        requested_page_limits,
        vec![super::PAGE_EVENTS, super::PAGE_EVENTS],
        "each backward page must request the explicit small page limit"
    );
}

#[tokio::test(start_paused = true)]
async fn anchored_gap_isolation_is_noop_when_activity_closed_and_crawler_paused() {
    use koushi_protocol::state_update::VersionedAppStateSnapshot;
    use koushi_state::{ActivityState, ActivityTab, AppState, SearchCrawlerSpeed};

    let (mut conn, control) = crate::CoreConnection::new_for_testing(8);
    let mut state = AppState {
        activity: ActivityState::Closed {
            last_selected_tab: ActivityTab::Recent,
        },
        ..AppState::default()
    };
    state.settings.values.search_crawler.speed = SearchCrawlerSpeed::Paused;
    control.send_snapshot(VersionedAppStateSnapshot {
        generation: 1,
        state,
    });

    let guard = super::prepare_anchored_gap_isolation(&mut conn)
        .await
        .expect("already-isolated state should return without issuing commands");
    assert_eq!(guard.restore_search_crawler, None);
    super::restore_anchored_gap_isolation(&mut conn, guard)
        .await
        .expect("restoring an empty guard should be a no-op");
}

#[tokio::test(start_paused = true)]
async fn anchored_gap_isolation_restores_crawler_even_when_stage_fails() {
    use koushi_protocol::command::{AppCommand, CoreCommand};
    use koushi_protocol::state_update::VersionedAppStateSnapshot;
    use koushi_state::{ActivityState, ActivityTab, AppState, SearchCrawlerSpeed};

    let (mut conn, mut control) = crate::CoreConnection::new_for_testing(16);
    let mut state = AppState {
        activity: ActivityState::Closed {
            last_selected_tab: ActivityTab::Unread,
        },
        ..AppState::default()
    };
    state.settings.values.search_crawler.speed = SearchCrawlerSpeed::Standard;
    control.send_snapshot(VersionedAppStateSnapshot {
        generation: 1,
        state: state.clone(),
    });

    let server = tokio::spawn(async move {
        let mut generation = 1_u64;
        let mut speeds = Vec::new();
        while let Some(command) = control.recv_command().await {
            if let CoreCommand::App(AppCommand::UpdateSettings { patch, .. }) = command
                && let Some(crawler) = patch.search_crawler
            {
                speeds.push(crawler.speed);
                state.settings.values.search_crawler = crawler;
                generation += 1;
                control.send_snapshot(VersionedAppStateSnapshot {
                    generation,
                    state: state.clone(),
                });
                control.send_event(crate::contracts::qa_state_delta_event());
            }
        }
        speeds
    });

    let guard = super::prepare_anchored_gap_isolation(&mut conn)
        .await
        .expect("gap isolation should pause search crawler");
    let stage_error = "anchored backward premise: synthetic stage failure".to_owned();
    let error =
        super::finish_anchored_gap_isolation(&mut conn, guard, Err::<(), _>(stage_error.clone()))
            .await
            .expect_err("original stage error must be preserved");
    assert_eq!(error, stage_error);
    drop(conn);

    let speeds = server.await.unwrap();
    assert_eq!(
        speeds,
        vec![SearchCrawlerSpeed::Paused, SearchCrawlerSpeed::Standard],
        "crawler speed must be restored even when the guarded stage returns Err"
    );
}

#[tokio::test(start_paused = true)]
async fn anchored_gap_isolation_emits_restore_failure_without_hiding_stage_error() {
    use koushi_protocol::command::{AppCommand, CoreCommand};
    use koushi_protocol::event::CoreEvent;
    use koushi_protocol::failure::CoreFailure;
    use koushi_protocol::state_update::VersionedAppStateSnapshot;
    use koushi_state::{
        ActivityState, ActivityTab, AppState, SearchCrawlerSettings, SearchCrawlerSpeed,
    };

    let guard_for = || super::AnchoredGapIsolationGuard {
        restore_search_crawler: Some(SearchCrawlerSettings {
            speed: SearchCrawlerSpeed::Standard,
            ..SearchCrawlerSettings::default()
        }),
    };
    let paused_state = || {
        let mut state = AppState {
            activity: ActivityState::Closed {
                last_selected_tab: ActivityTab::Unread,
            },
            ..AppState::default()
        };
        state.settings.values.search_crawler.speed = SearchCrawlerSpeed::Paused;
        state
    };
    let stage_error = "anchored backward premise: synthetic stage failure".to_owned();

    // OperationFailed on restore: preserve stage error verbatim and emit closed-shape line.
    {
        let (mut conn, mut control) = crate::CoreConnection::new_for_testing(8);
        control.send_snapshot(VersionedAppStateSnapshot {
            generation: 1,
            state: paused_state(),
        });
        let server = tokio::spawn(async move {
            if let Some(CoreCommand::App(AppCommand::UpdateSettings { request_id, .. })) =
                control.recv_command().await
            {
                control.send_event(CoreEvent::OperationFailed {
                    request_id,
                    failure: CoreFailure::SessionRequired,
                });
            }
            let _ = control.recv_command().await;
        });
        let mut emitted = Vec::new();
        let error = super::finish_anchored_gap_isolation_with_diagnostic(
            &mut conn,
            guard_for(),
            Err::<(), _>(stage_error.clone()),
            |line| emitted.push(line.to_owned()),
        )
        .await
        .expect_err("stage error must be returned when restore fails");
        assert_eq!(error, stage_error);
        assert_eq!(
            emitted,
            vec!["anchored_gap_isolation_restore_failed reason=operation_failed"]
        );
        drop(conn);
        server.await.unwrap();
    }

    // Timeout on restore: preserve stage error verbatim and emit closed-shape line.
    {
        let (mut conn, mut control) = crate::CoreConnection::new_for_testing(8);
        control.send_snapshot(VersionedAppStateSnapshot {
            generation: 1,
            state: paused_state(),
        });
        let server = tokio::spawn(async move {
            let _ = control.recv_command().await;
            let _ = control.recv_command().await;
        });
        let mut emitted = Vec::new();
        let error = super::finish_anchored_gap_isolation_with_diagnostic(
            &mut conn,
            guard_for(),
            Err::<(), _>(stage_error.clone()),
            |line| emitted.push(line.to_owned()),
        )
        .await
        .expect_err("stage error must be returned when restore times out");
        assert_eq!(error, stage_error);
        assert_eq!(
            emitted,
            vec!["anchored_gap_isolation_restore_failed reason=timeout"]
        );
        drop(conn);
        server.await.unwrap();
    }

    // Submit failure on restore: preserve stage error verbatim and emit closed-shape line.
    {
        let (mut conn, control) = crate::CoreConnection::new_for_testing(8);
        control.send_snapshot(VersionedAppStateSnapshot {
            generation: 1,
            state: paused_state(),
        });
        drop(control);
        let mut emitted = Vec::new();
        let error = super::finish_anchored_gap_isolation_with_diagnostic(
            &mut conn,
            guard_for(),
            Err::<(), _>(stage_error.clone()),
            |line| emitted.push(line.to_owned()),
        )
        .await
        .expect_err("stage error must be returned when restore submission fails");
        assert_eq!(error, stage_error);
        assert_eq!(
            emitted,
            vec!["anchored_gap_isolation_restore_failed reason=submit_failed"]
        );
    }

    // Success path: restore succeeds and emits nothing.
    {
        let (mut conn, mut control) = crate::CoreConnection::new_for_testing(8);
        let mut state = paused_state();
        control.send_snapshot(VersionedAppStateSnapshot {
            generation: 1,
            state: state.clone(),
        });
        let server = tokio::spawn(async move {
            if let Some(CoreCommand::App(AppCommand::UpdateSettings { patch, .. })) =
                control.recv_command().await
                && let Some(crawler) = patch.search_crawler
            {
                state.settings.values.search_crawler = crawler;
                control.send_snapshot(VersionedAppStateSnapshot {
                    generation: 2,
                    state,
                });
                control.send_event(crate::contracts::qa_state_delta_event());
            }
            let _ = control.recv_command().await;
        });
        let mut emitted = Vec::new();
        super::finish_anchored_gap_isolation_with_diagnostic(
            &mut conn,
            guard_for(),
            Ok::<(), String>(()),
            |line| emitted.push(line.to_owned()),
        )
        .await
        .expect("success path must succeed");
        assert!(
            emitted.is_empty(),
            "success path must emit nothing: {emitted:?}"
        );
        drop(conn);
        server.await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn anchored_backward_rejects_target_delivered_during_declined_gap_repair_wait() {
    use koushi_protocol::command::{CoreCommand, TimelineCommand};
    use koushi_protocol::event::{CoreEvent, PaginationState, TimelineEvent};
    use koushi_protocol::{TimelineBatchId, TimelineGeneration};

    let key = focused_key();
    let (mut conn, mut control) = crate::CoreConnection::new_for_testing(16);
    let server_key = key.clone();
    let server = tokio::spawn(async move {
        let mut paginate_requests = 0_usize;
        while let Some(command) = control.recv_command().await {
            match command {
                CoreCommand::Timeline(TimelineCommand::EnsureSubscribed {
                    request_id,
                    key,
                    ..
                }) if key == server_key => {
                    control.send_event(CoreEvent::Timeline(TimelineEvent::InitialItems {
                        request_id: Some(request_id),
                        cause_request_id: Some(request_id),
                        key,
                        actor_generation: 1,
                        generation: TimelineGeneration(1),
                        items: vec![row("seeded-190"), row("seeded-195")],
                    }));
                }
                CoreCommand::Timeline(TimelineCommand::Paginate {
                    request_id,
                    key,
                    direction: PaginationDirection::Backward,
                    ..
                }) if key == server_key => {
                    paginate_requests += 1;
                    // Page 1 is declined while gap repair owns the timeline;
                    // gap repair then prepends the target before releasing.
                    control.send_event(CoreEvent::Timeline(
                        TimelineEvent::PaginationStateChanged {
                            request_id: Some(request_id),
                            key: key.clone(),
                            direction: PaginationDirection::Backward,
                            state: PaginationState::Idle,
                            prepend_expected: None,
                        },
                    ));
                    control.send_event(CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                        key: key.clone(),
                        generation: TimelineGeneration(1),
                        batch_id: TimelineBatchId(1),
                        diffs: vec![TimelineDiff::PushFront {
                            item: row("seeded-0"),
                        }],
                    }));
                    control.send_event(CoreEvent::Timeline(TimelineEvent::GapRepairReleased {
                        key,
                        actor_generation: 1,
                        generation: 1,
                    }));
                }
                _ => {}
            }
        }
        paginate_requests
    });

    let error = super::paginate_anchored_backward_to(&mut conn, &key, "seeded-0")
        .await
        .expect_err("target arriving before any accepted backward page must fail the premise");
    assert!(
        error.contains("anchored backward premise"),
        "expected premise error, got: {error}"
    );
    drop(conn);
    assert_eq!(server.await.unwrap(), 1);
}

#[tokio::test(start_paused = true)]
async fn anchored_backward_rejects_end_reached_without_any_accepted_page() {
    use koushi_protocol::TimelineGeneration;
    use koushi_protocol::command::{CoreCommand, TimelineCommand};
    use koushi_protocol::event::{CoreEvent, PaginationState, TimelineEvent};

    let key = focused_key();
    let (mut conn, mut control) = crate::CoreConnection::new_for_testing(16);
    let server_key = key.clone();
    let server = tokio::spawn(async move {
        while let Some(command) = control.recv_command().await {
            match command {
                CoreCommand::Timeline(TimelineCommand::EnsureSubscribed {
                    request_id,
                    key,
                    ..
                }) if key == server_key => {
                    control.send_event(CoreEvent::Timeline(TimelineEvent::InitialItems {
                        request_id: Some(request_id),
                        cause_request_id: Some(request_id),
                        key,
                        actor_generation: 1,
                        generation: TimelineGeneration(1),
                        items: vec![row("seeded-190"), row("seeded-195")],
                    }));
                }
                CoreCommand::Timeline(TimelineCommand::Paginate {
                    request_id,
                    key,
                    direction: PaginationDirection::Backward,
                    ..
                }) if key == server_key => {
                    control.send_event(CoreEvent::Timeline(
                        TimelineEvent::PaginationStateChanged {
                            request_id: Some(request_id),
                            key,
                            direction: PaginationDirection::Backward,
                            state: PaginationState::EndReached,
                            prepend_expected: Some(false),
                        },
                    ));
                }
                _ => {}
            }
        }
    });

    let error = super::paginate_anchored_backward_to(&mut conn, &key, "seeded-0")
        .await
        .expect_err("EndReached with zero accepted backward pages must fail");
    assert!(
        error.contains("without any accepted page"),
        "unexpected error: {error}"
    );
    drop(conn);
    server.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn anchored_backward_rejects_early_end_reached_before_anchor_page() {
    use koushi_protocol::command::{CoreCommand, TimelineCommand};
    use koushi_protocol::event::{CoreEvent, PaginationState, TimelineEvent};
    use koushi_protocol::{TimelineBatchId, TimelineGeneration};

    let key = focused_key();
    let (mut conn, mut control) = crate::CoreConnection::new_for_testing(16);
    let server_key = key.clone();
    let server = tokio::spawn(async move {
        let mut page = 0_usize;
        while let Some(command) = control.recv_command().await {
            match command {
                CoreCommand::Timeline(TimelineCommand::EnsureSubscribed {
                    request_id,
                    key,
                    ..
                }) if key == server_key => {
                    control.send_event(CoreEvent::Timeline(TimelineEvent::InitialItems {
                        request_id: Some(request_id),
                        cause_request_id: Some(request_id),
                        key,
                        actor_generation: 1,
                        generation: TimelineGeneration(1),
                        items: vec![row("seeded-190"), row("seeded-195")],
                    }));
                }
                CoreCommand::Timeline(TimelineCommand::Paginate {
                    request_id,
                    key,
                    direction: PaginationDirection::Backward,
                    ..
                }) if key == server_key => {
                    page += 1;
                    control.send_event(CoreEvent::Timeline(
                        TimelineEvent::PaginationStateChanged {
                            request_id: Some(request_id),
                            key: key.clone(),
                            direction: PaginationDirection::Backward,
                            state: PaginationState::Paginating,
                            prepend_expected: None,
                        },
                    ));
                    if page == 1 {
                        control.send_event(CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                            key: key.clone(),
                            generation: TimelineGeneration(1),
                            batch_id: TimelineBatchId(1),
                            diffs: vec![TimelineDiff::PushFront {
                                item: row("seeded-100"),
                            }],
                        }));
                        control.send_event(CoreEvent::Timeline(
                            TimelineEvent::PaginationStateChanged {
                                request_id: Some(request_id),
                                key,
                                direction: PaginationDirection::Backward,
                                state: PaginationState::Idle,
                                prepend_expected: Some(true),
                            },
                        ));
                    } else {
                        // Stops early at EndReached before reaching seeded-0.
                        control.send_event(CoreEvent::Timeline(
                            TimelineEvent::PaginationStateChanged {
                                request_id: Some(request_id),
                                key,
                                direction: PaginationDirection::Backward,
                                state: PaginationState::EndReached,
                                prepend_expected: Some(false),
                            },
                        ));
                    }
                }
                _ => {}
            }
        }
    });

    let error = super::paginate_anchored_backward_to(&mut conn, &key, "seeded-0")
        .await
        .expect_err("stopping before the target page must fail");
    assert!(
        error.contains("reached the end without its message"),
        "unexpected error: {error}"
    );
    drop(conn);
    server.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn anchored_backward_rejects_reset_only_pages_without_prepend_diff() {
    use koushi_protocol::command::{CoreCommand, TimelineCommand};
    use koushi_protocol::event::{CoreEvent, PaginationState, TimelineEvent};
    use koushi_protocol::{TimelineBatchId, TimelineGeneration};

    let key = focused_key();
    let (mut conn, mut control) = crate::CoreConnection::new_for_testing(16);
    let server_key = key.clone();
    let server = tokio::spawn(async move {
        let mut page = 0_usize;
        while let Some(command) = control.recv_command().await {
            match command {
                CoreCommand::Timeline(TimelineCommand::EnsureSubscribed {
                    request_id,
                    key,
                    ..
                }) if key == server_key => {
                    control.send_event(CoreEvent::Timeline(TimelineEvent::InitialItems {
                        request_id: Some(request_id),
                        cause_request_id: Some(request_id),
                        key,
                        actor_generation: 1,
                        generation: TimelineGeneration(1),
                        items: vec![row("seeded-190"), row("seeded-195")],
                    }));
                }
                CoreCommand::Timeline(TimelineCommand::Paginate {
                    request_id,
                    key,
                    direction: PaginationDirection::Backward,
                    ..
                }) if key == server_key => {
                    page += 1;
                    control.send_event(CoreEvent::Timeline(
                        TimelineEvent::PaginationStateChanged {
                            request_id: Some(request_id),
                            key: key.clone(),
                            direction: PaginationDirection::Backward,
                            state: PaginationState::Paginating,
                            prepend_expected: None,
                        },
                    ));
                    // Replays the target via Reset instead of PushFront/Insert.
                    control.send_event(CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                        key: key.clone(),
                        generation: TimelineGeneration(1),
                        batch_id: TimelineBatchId(page as u64),
                        diffs: vec![TimelineDiff::Reset {
                            items: vec![row("seeded-0"), row("seeded-190"), row("seeded-195")],
                        }],
                    }));
                    control.send_event(CoreEvent::Timeline(
                        TimelineEvent::PaginationStateChanged {
                            request_id: Some(request_id),
                            key,
                            direction: PaginationDirection::Backward,
                            state: if page == 1 {
                                PaginationState::Idle
                            } else {
                                PaginationState::EndReached
                            },
                            prepend_expected: Some(false),
                        },
                    ));
                }
                _ => {}
            }
        }
    });

    let error = super::paginate_anchored_backward_to(&mut conn, &key, "seeded-0")
        .await
        .expect_err("Reset-only replay without PushFront/Insert must not pass");
    assert!(
        error.contains("reached the end without its message"),
        "unexpected error: {error}"
    );
    drop(conn);
    server.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn anchored_backward_rejects_single_accepted_page_below_minimum() {
    use koushi_protocol::command::{CoreCommand, TimelineCommand};
    use koushi_protocol::event::{CoreEvent, PaginationState, TimelineEvent};
    use koushi_protocol::{TimelineBatchId, TimelineGeneration};

    let key = focused_key();
    let (mut conn, mut control) = crate::CoreConnection::new_for_testing(16);
    let server_key = key.clone();
    let server = tokio::spawn(async move {
        while let Some(command) = control.recv_command().await {
            match command {
                CoreCommand::Timeline(TimelineCommand::EnsureSubscribed {
                    request_id,
                    key,
                    ..
                }) if key == server_key => {
                    control.send_event(CoreEvent::Timeline(TimelineEvent::InitialItems {
                        request_id: Some(request_id),
                        cause_request_id: Some(request_id),
                        key,
                        actor_generation: 1,
                        generation: TimelineGeneration(1),
                        items: vec![row("seeded-190"), row("seeded-195")],
                    }));
                }
                CoreCommand::Timeline(TimelineCommand::Paginate {
                    request_id,
                    key,
                    direction: PaginationDirection::Backward,
                    ..
                }) if key == server_key => {
                    control.send_event(CoreEvent::Timeline(
                        TimelineEvent::PaginationStateChanged {
                            request_id: Some(request_id),
                            key: key.clone(),
                            direction: PaginationDirection::Backward,
                            state: PaginationState::Paginating,
                            prepend_expected: None,
                        },
                    ));
                    control.send_event(CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                        key: key.clone(),
                        generation: TimelineGeneration(1),
                        batch_id: TimelineBatchId(1),
                        diffs: vec![TimelineDiff::PushFront {
                            item: row("seeded-0"),
                        }],
                    }));
                    control.send_event(CoreEvent::Timeline(
                        TimelineEvent::PaginationStateChanged {
                            request_id: Some(request_id),
                            key,
                            direction: PaginationDirection::Backward,
                            state: PaginationState::Idle,
                            prepend_expected: Some(true),
                        },
                    ));
                }
                _ => {}
            }
        }
    });

    let error = super::paginate_anchored_backward_to(&mut conn, &key, "seeded-0")
        .await
        .expect_err("target arriving on page 1 must fail the multi-page proof");
    assert!(
        error.contains("expected at least 2"),
        "unexpected error: {error}"
    );
    drop(conn);
    server.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn anchored_backward_counts_declined_and_accepted_pages_separately() {
    use koushi_protocol::command::{CoreCommand, TimelineCommand};
    use koushi_protocol::event::{CoreEvent, PaginationState, TimelineEvent};
    use koushi_protocol::{TimelineBatchId, TimelineGeneration};

    let key = focused_key();
    let (mut conn, mut control) = crate::CoreConnection::new_for_testing(16);
    let server_key = key.clone();
    let server = tokio::spawn(async move {
        let mut attempt = 0_usize;
        while let Some(command) = control.recv_command().await {
            match command {
                CoreCommand::Timeline(TimelineCommand::EnsureSubscribed {
                    request_id,
                    key,
                    ..
                }) if key == server_key => {
                    control.send_event(CoreEvent::Timeline(TimelineEvent::InitialItems {
                        request_id: Some(request_id),
                        cause_request_id: Some(request_id),
                        key,
                        actor_generation: 1,
                        generation: TimelineGeneration(1),
                        items: vec![row("seeded-190"), row("seeded-195")],
                    }));
                }
                CoreCommand::Timeline(TimelineCommand::Paginate {
                    request_id,
                    key,
                    direction: PaginationDirection::Backward,
                    ..
                }) if key == server_key => {
                    attempt += 1;
                    if attempt == 1 {
                        control.send_event(CoreEvent::Timeline(
                            TimelineEvent::PaginationStateChanged {
                                request_id: Some(request_id),
                                key: key.clone(),
                                direction: PaginationDirection::Backward,
                                state: PaginationState::Idle,
                                prepend_expected: None,
                            },
                        ));
                        control.send_event(CoreEvent::Timeline(TimelineEvent::GapRepairReleased {
                            key,
                            actor_generation: 1,
                            generation: 1,
                        }));
                        continue;
                    }
                    let accepted = attempt - 1;
                    control.send_event(CoreEvent::Timeline(
                        TimelineEvent::PaginationStateChanged {
                            request_id: Some(request_id),
                            key: key.clone(),
                            direction: PaginationDirection::Backward,
                            state: PaginationState::Paginating,
                            prepend_expected: None,
                        },
                    ));
                    let added = if accepted == 1 {
                        row("seeded-100")
                    } else {
                        row("seeded-0")
                    };
                    control.send_event(CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                        key: key.clone(),
                        generation: TimelineGeneration(1),
                        batch_id: TimelineBatchId(accepted as u64),
                        diffs: vec![TimelineDiff::PushFront { item: added }],
                    }));
                    control.send_event(CoreEvent::Timeline(
                        TimelineEvent::PaginationStateChanged {
                            request_id: Some(request_id),
                            key,
                            direction: PaginationDirection::Backward,
                            state: PaginationState::Idle,
                            prepend_expected: Some(true),
                        },
                    ));
                }
                _ => {}
            }
        }
    });

    let proof = super::paginate_anchored_backward_to(&mut conn, &key, "seeded-0")
        .await
        .expect("declined page 1 followed by two accepted pages must pass");
    assert_eq!(
        proof,
        super::AnchoredBackwardProof {
            attempts: 3,
            accepted_pages: 2,
            declined_pages: 1,
            prepended_rows: 2,
            target_origin_page: 2,
        }
    );
    drop(conn);
    server.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn anchored_backward_rejects_delayed_page_one_target_even_after_second_accepted_page() {
    use koushi_protocol::command::{CoreCommand, TimelineCommand};
    use koushi_protocol::event::{CoreEvent, PaginationState, TimelineEvent};
    use koushi_protocol::{TimelineBatchId, TimelineGeneration};

    let key = focused_key();
    let (mut conn, mut control) = crate::CoreConnection::new_for_testing(16);
    let server_key = key.clone();
    let server = tokio::spawn(async move {
        let mut page = 0_usize;
        while let Some(command) = control.recv_command().await {
            match command {
                CoreCommand::Timeline(TimelineCommand::EnsureSubscribed {
                    request_id,
                    key,
                    ..
                }) if key == server_key => {
                    control.send_event(CoreEvent::Timeline(TimelineEvent::InitialItems {
                        request_id: Some(request_id),
                        cause_request_id: Some(request_id),
                        key,
                        actor_generation: 1,
                        generation: TimelineGeneration(1),
                        items: vec![row("seeded-190"), row("seeded-195")],
                    }));
                }
                CoreCommand::Timeline(TimelineCommand::Paginate {
                    request_id,
                    key,
                    direction: PaginationDirection::Backward,
                    ..
                }) if key == server_key => {
                    page += 1;
                    if page == 1 {
                        control.send_event(CoreEvent::Timeline(
                            TimelineEvent::PaginationStateChanged {
                                request_id: Some(request_id),
                                key: key.clone(),
                                direction: PaginationDirection::Backward,
                                state: PaginationState::Paginating,
                                prepend_expected: None,
                            },
                        ));
                        // Page 1 returns Idle before its diff arrives; the diff
                        // delivers the target before page 2 enters Paginating.
                        control.send_event(CoreEvent::Timeline(
                            TimelineEvent::PaginationStateChanged {
                                request_id: Some(request_id),
                                key: key.clone(),
                                direction: PaginationDirection::Backward,
                                state: PaginationState::Idle,
                                prepend_expected: Some(true),
                            },
                        ));
                        control.send_event(CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                            key,
                            generation: TimelineGeneration(1),
                            batch_id: TimelineBatchId(1),
                            diffs: vec![
                                TimelineDiff::PushFront {
                                    item: row("seeded-100"),
                                },
                                TimelineDiff::PushFront {
                                    item: row("seeded-0"),
                                },
                            ],
                        }));
                    } else {
                        control.send_event(CoreEvent::Timeline(
                            TimelineEvent::PaginationStateChanged {
                                request_id: Some(request_id),
                                key: key.clone(),
                                direction: PaginationDirection::Backward,
                                state: PaginationState::Paginating,
                                prepend_expected: None,
                            },
                        ));
                        control.send_event(CoreEvent::Timeline(
                            TimelineEvent::PaginationStateChanged {
                                request_id: Some(request_id),
                                key,
                                direction: PaginationDirection::Backward,
                                state: PaginationState::Idle,
                                prepend_expected: Some(false),
                            },
                        ));
                    }
                }
                _ => {}
            }
        }
    });

    let error = super::paginate_anchored_backward_to(&mut conn, &key, "seeded-0")
        .await
        .expect_err("target originating on accepted page 1 must fail even after page 2");
    assert!(
        error.contains("accepted page 1") && error.contains("expected at least 2"),
        "unexpected error: {error}"
    );
    drop(conn);
    server.await.unwrap();
}
