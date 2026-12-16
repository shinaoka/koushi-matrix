//! Runtime integration tests for scheduled send command handling.

use std::time::Duration;

use koushi_core::executor;
use koushi_core::runtime::CoreRuntime;
use koushi_protocol::command::{AppCommand, CoreCommand};
use koushi_protocol::event::CoreEvent;
use koushi_protocol::failure::{CoreFailure, TimelineFailureKind};
use koushi_state::{
    AppAction, ComposerDraftRevision, ScheduledSendCapability, ScheduledSendHandle,
    ScheduledSendItem, SessionState,
};

#[path = "../support/mod.rs"]
#[expect(
    clippy::duplicate_mod,
    reason = "suite aggregation preserves feature-local fixture scopes and registered helper tests"
)]
mod support;
use support::*;

fn runtime_with_file_credentials() -> (CoreRuntime, tempfile::TempDir, tempfile::TempDir) {
    let data_dir = tempfile::tempdir().expect("runtime data dir");
    let credential_dir = tempfile::tempdir().expect("runtime credential dir");
    let runtime = CoreRuntime::start_with_data_dir_and_file_credentials(
        data_dir.path().to_owned(),
        credential_dir.path().to_owned(),
    );
    (runtime, data_dir, credential_dir)
}

#[tokio::test]
async fn composer_revision_exhaustion_blocks_scheduled_send_before_store_or_matrix_side_effect() {
    let (runtime, mut conn, _, _data_dir, _credential_dir) =
        ready_room_conn("!room:example.test").await;
    runtime
        .inject_actions(vec![AppAction::ScheduledSendCapabilityChanged {
            capability: ScheduledSendCapability::LocalFallback,
        }])
        .await;
    submit_composer_command(
        &conn,
        CoreCommand::App(AppCommand::SetComposerDraft {
            request_id: conn.next_request_id(),
            expected_account: session_key(),
            room_id: "!room:example.test".to_owned(),
            document: "keep scheduled draft".into(),
            revision: ComposerDraftRevision::MAX,
        }),
    )
    .await
    .expect("seed maximum scheduled draft revision");
    wait_for_state(&mut conn, |state| {
        state.composer_drafts.room_revision("!room:example.test") == ComposerDraftRevision::MAX
            && state.timeline.scheduled_send_capability == ScheduledSendCapability::LocalFallback
    })
    .await;

    let request_id = conn.next_request_id();
    submit_composer_command(
        &conn,
        CoreCommand::App(AppCommand::ScheduleSend {
            request_id,
            expected_account: session_key(),
            room_id: "!room:example.test".to_owned(),
            thread_root_event_id: None,
            document: "must not schedule".into(),
            send_at_ms: future_epoch_ms(Duration::from_secs(60)),
            draft_revision: ComposerDraftRevision::MAX,
        }),
    )
    .await
    .expect("submit exhausted scheduled send");

    let event = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            match conn.recv_event().await.expect("runtime event stream") {
                event @ CoreEvent::OperationFailed {
                    request_id: failed_request_id,
                    ..
                } if failed_request_id == request_id => break event,
                _ => continue,
            }
        }
    })
    .await
    .expect("exhausted schedule rejection should be correlated");
    assert!(matches!(
        event,
        CoreEvent::OperationFailed {
            failure: CoreFailure::TimelineOperationFailed {
                kind: TimelineFailureKind::ComposerRevisionExhausted,
            },
            ..
        }
    ));
    let snapshot = conn.snapshot();
    assert!(snapshot.timeline.scheduled_sends.is_empty());
    assert_eq!(snapshot.timeline.composer.draft, "keep scheduled draft");
    assert_eq!(
        snapshot.timeline.composer.draft_revision,
        ComposerDraftRevision::MAX
    );
    assert!(
        snapshot
            .timeline
            .composer
            .last_accepted_clear_revision
            .is_zero()
    );
    drop(runtime);
}

#[tokio::test]
async fn schedule_send_rejects_a_command_captured_for_another_account() {
    let (runtime, mut conn, _, _data_dir, _credential_dir) =
        ready_room_conn("!room:example.test").await;
    runtime
        .inject_actions(vec![AppAction::ScheduledSendCapabilityChanged {
            capability: ScheduledSendCapability::LocalFallback,
        }])
        .await;
    wait_for_state(&mut conn, |state| {
        state.timeline.scheduled_send_capability == ScheduledSendCapability::LocalFallback
    })
    .await;
    let wrong_account = koushi_protocol::SessionKeyId {
        homeserver: "https://other.example.test".to_owned(),
        user_id: "@alice:example.test".to_owned(),
        device_id: "OTHER-DEVICE".to_owned(),
    };

    submit_composer_command(
        &conn,
        CoreCommand::App(AppCommand::ScheduleSend {
            request_id: conn.next_request_id(),
            expected_account: wrong_account,
            room_id: "!room:example.test".to_owned(),
            thread_root_event_id: None,
            document: "must not cross accounts".into(),
            send_at_ms: future_epoch_ms(Duration::from_secs(60)),
            draft_revision: 0.into(),
        }),
    )
    .await
    .expect("submit stale-account schedule");
    submit_composer_command(
        &conn,
        CoreCommand::App(AppCommand::ScheduleSend {
            request_id: conn.next_request_id(),
            expected_account: session_key(),
            room_id: "!room:example.test".to_owned(),
            thread_root_event_id: None,
            document: "current account schedule".into(),
            send_at_ms: future_epoch_ms(Duration::from_secs(60)),
            draft_revision: 0.into(),
        }),
    )
    .await
    .expect("submit current-account schedule");

    let snapshot =
        wait_for_state(&mut conn, |state| state.timeline.scheduled_sends.len() == 1).await;
    assert_eq!(
        snapshot.timeline.scheduled_sends[0].body,
        "current account schedule"
    );
}

#[tokio::test]
async fn app_command_schedules_cancel_and_reschedules_local_fallback_send() {
    let (runtime, _data_dir, _credential_dir) = runtime_with_file_credentials();
    let mut conn = runtime.attach();
    runtime
        .inject_actions(restore_ready_actions![
            AppAction::RoomListUpdated {
                spaces: vec![],
                rooms: vec![room_summary("!room:example.test")],
            },
            AppAction::SelectRoom {
                room_id: "!room:example.test".to_owned(),
            },
            AppAction::TimelineSubscribed {
                room_id: "!room:example.test".to_owned(),
            },
            AppAction::ScheduledSendCapabilityChanged {
                capability: ScheduledSendCapability::LocalFallback,
            },
            AppAction::ComposerDraftChanged {
                room_id: "!room:example.test".to_owned(),
                document: "scheduled body".into(),
            },
        ])
        .await;
    wait_for_state(&mut conn, |state| {
        state.timeline.composer.draft == "scheduled body"
    })
    .await;

    submit_composer_command(
        &conn,
        CoreCommand::App(AppCommand::ScheduleSend {
            request_id: conn.next_request_id(),
            expected_account: session_key(),
            room_id: "!room:example.test".to_owned(),
            thread_root_event_id: None,
            document: "scheduled body".into(),
            send_at_ms: future_epoch_ms(Duration::from_secs(60)),
            draft_revision: 1.into(),
        }),
    )
    .await
    .expect("schedule send");

    let snapshot = wait_for_state(&mut conn, |state| {
        state.timeline.composer.draft.is_empty() && state.timeline.scheduled_sends.len() == 1
    })
    .await;
    assert_eq!(
        snapshot.timeline.scheduled_send_capability,
        ScheduledSendCapability::LocalFallback
    );
    assert_eq!(snapshot.timeline.scheduled_sends[0].body, "scheduled body");
    let scheduled_id = snapshot.timeline.scheduled_sends[0].scheduled_id.clone();

    conn.command(CoreCommand::App(AppCommand::RescheduleScheduledSend {
        request_id: conn.next_request_id(),
        scheduled_id: scheduled_id.clone(),
        document: koushi_state::ComposerDocument::from_plain_text(
            "edited scheduled body".to_owned(),
        ),
        send_at_ms: future_epoch_ms(Duration::from_secs(120)),
    }))
    .await
    .expect("reschedule send");

    let rescheduled =
        wait_for_state(&mut conn, |state| {
            state.timeline.scheduled_sends.first().is_some_and(|item| {
                item.send_at_ms > snapshot.timeline.scheduled_sends[0].send_at_ms
            })
        })
        .await;
    assert_eq!(
        rescheduled.timeline.scheduled_sends[0].scheduled_id,
        scheduled_id
    );
    assert_eq!(
        rescheduled.timeline.scheduled_sends[0].body,
        "edited scheduled body"
    );

    conn.command(CoreCommand::App(AppCommand::CancelScheduledSend {
        request_id: conn.next_request_id(),
        scheduled_id,
    }))
    .await
    .expect("cancel scheduled send");

    wait_for_state(&mut conn, |state| state.timeline.scheduled_sends.is_empty()).await;
}

#[tokio::test]
async fn local_fallback_scheduled_send_ids_do_not_reuse_fresh_runtime_request_ids() {
    async fn schedule_from_fresh_runtime() -> String {
        let (runtime, _data_dir, _credential_dir) = runtime_with_file_credentials();
        let mut conn = runtime.attach();
        inject_ready_local_fallback_room(&runtime, "!room:example.test").await;
        wait_for_state(&mut conn, |state| {
            matches!(state.session, SessionState::Ready(_))
                && state.timeline.room_id.as_deref() == Some("!room:example.test")
        })
        .await;
        submit_composer_command(
            &conn,
            CoreCommand::App(AppCommand::ScheduleSend {
                request_id: conn.next_request_id(),
                expected_account: session_key(),
                room_id: "!room:example.test".to_owned(),
                thread_root_event_id: None,
                document: "unique scheduled message".into(),
                send_at_ms: future_epoch_ms(Duration::from_secs(60)),
                draft_revision: 0.into(),
            }),
        )
        .await
        .expect("schedule send");
        let snapshot =
            wait_for_state(&mut conn, |state| state.timeline.scheduled_sends.len() == 1).await;
        snapshot.timeline.scheduled_sends[0].scheduled_id.clone()
    }

    assert_ne!(
        schedule_from_fresh_runtime().await,
        schedule_from_fresh_runtime().await
    );
}

#[tokio::test]
async fn local_fallback_scheduled_send_is_retained_when_delivery_cannot_start() {
    let (runtime, _data_dir, _credential_dir) = runtime_with_file_credentials();
    let mut conn = runtime.attach();
    runtime
        .inject_actions(restore_ready_actions![
            AppAction::RoomListUpdated {
                spaces: vec![],
                rooms: vec![room_summary("!room:example.test")],
            },
            AppAction::SelectRoom {
                room_id: "!room:example.test".to_owned(),
            },
            AppAction::TimelineSubscribed {
                room_id: "!room:example.test".to_owned(),
            },
            AppAction::ScheduledSendCapabilityChanged {
                capability: ScheduledSendCapability::LocalFallback,
            },
        ])
        .await;
    wait_for_state(&mut conn, |state| {
        matches!(state.session, SessionState::Ready(_))
            && state.timeline.room_id.as_deref() == Some("!room:example.test")
    })
    .await;

    let send_at_ms = future_epoch_ms(Duration::from_millis(60));
    submit_composer_command(
        &conn,
        CoreCommand::App(AppCommand::ScheduleSend {
            request_id: conn.next_request_id(),
            expected_account: session_key(),
            room_id: "!room:example.test".to_owned(),
            thread_root_event_id: None,
            document: "retry instead of drop".into(),
            send_at_ms,
            draft_revision: 0.into(),
        }),
    )
    .await
    .expect("schedule send");

    wait_for_state(&mut conn, |state| state.timeline.scheduled_sends.len() == 1).await;
    let snapshot = wait_for_state(&mut conn, |state| {
        state
            .scheduled_sends
            .items
            .values()
            .any(|item| item.body == "retry instead of drop" && item.send_at_ms > send_at_ms)
    })
    .await;
    assert_eq!(snapshot.scheduled_sends.items.len(), 1);
}

#[tokio::test]
async fn server_scheduled_send_items_are_not_dispatched_by_local_fallback_timer() {
    let (runtime, _data_dir, _credential_dir) = runtime_with_file_credentials();
    let mut conn = runtime.attach();
    runtime
        .inject_actions(restore_ready_actions![
            AppAction::RoomListUpdated {
                spaces: vec![],
                rooms: vec![room_summary("!room:example.test")],
            },
            AppAction::SelectRoom {
                room_id: "!room:example.test".to_owned(),
            },
            AppAction::TimelineSubscribed {
                room_id: "!room:example.test".to_owned(),
            },
            AppAction::ScheduledSendCapabilityChanged {
                capability: ScheduledSendCapability::ServerDelayedEvents,
            },
            AppAction::ScheduledSendCreated {
                item: ScheduledSendItem {
                    scheduled_id: "server-scheduled".to_owned(),
                    room_id: "!room:example.test".to_owned(),
                    thread_root_event_id: None,
                    body: "server delayed body".to_owned(),
                    document: None,
                    send_at_ms: future_epoch_ms(Duration::from_millis(20)),
                    handle: ScheduledSendHandle::Server {
                        delay_id: "delay-private".to_owned(),
                    },
                    is_dispatching: false,
                },
            },
        ])
        .await;
    wait_for_state(&mut conn, |state| state.timeline.scheduled_sends.len() == 1).await;

    executor::sleep(Duration::from_millis(80)).await;
    let snapshot = conn.snapshot();
    assert_eq!(snapshot.timeline.scheduled_sends.len(), 1);
    assert_eq!(
        snapshot.timeline.scheduled_sends[0].handle,
        ScheduledSendHandle::Server {
            delay_id: "delay-private".to_owned()
        }
    );
}

#[tokio::test]
async fn local_fallback_scheduled_sends_persist_and_load_on_restart() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let credential_dir = tempfile::tempdir().expect("credential dir");
    let send_at_ms = future_epoch_ms(Duration::from_secs(120));

    {
        let runtime = CoreRuntime::start_with_data_dir_and_file_credentials(
            data_dir.path().to_path_buf(),
            credential_dir.path().to_path_buf(),
        );
        let mut conn = runtime.attach();
        inject_ready_local_fallback_room(&runtime, "!room:example.test").await;
        wait_for_state(&mut conn, |state| {
            matches!(state.session, SessionState::Ready(_))
                && state.timeline.room_id.as_deref() == Some("!room:example.test")
                && state.timeline.scheduled_send_capability
                    == ScheduledSendCapability::LocalFallback
        })
        .await;

        submit_composer_command(
            &conn,
            CoreCommand::App(AppCommand::ScheduleSend {
                request_id: conn.next_request_id(),
                expected_account: session_key(),
                room_id: "!room:example.test".to_owned(),
                thread_root_event_id: None,
                document: "survives restart".into(),
                send_at_ms,
                draft_revision: 0.into(),
            }),
        )
        .await
        .expect("schedule send");

        wait_for_state(&mut conn, |state| state.timeline.scheduled_sends.len() == 1).await;
        drop(conn);
        runtime.shutdown_checked().await.expect("ordered shutdown");
    }

    let restarted = CoreRuntime::start_with_data_dir_and_file_credentials(
        data_dir.path().to_path_buf(),
        credential_dir.path().to_path_buf(),
    );
    let mut conn = restarted.attach();
    inject_ready_local_fallback_room(&restarted, "!room:example.test").await;

    let snapshot = wait_for_state(&mut conn, |state| {
        state
            .timeline
            .scheduled_sends
            .first()
            .is_some_and(|item| item.body == "survives restart")
    })
    .await;
    assert_eq!(snapshot.timeline.scheduled_sends[0].send_at_ms, send_at_ms);
}

#[tokio::test]
async fn local_fallback_scheduled_send_persists_mention_document_across_restart() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let credential_dir = tempfile::tempdir().expect("credential dir");
    let send_at_ms = future_epoch_ms(Duration::from_secs(120));
    let mention_doc = koushi_state::ComposerDocument::new(vec![
        koushi_state::ComposerInline::Text {
            text: "Reminder for ".to_owned(),
        },
        koushi_state::ComposerInline::Mention {
            target: koushi_state::MentionTarget::User {
                user_id: "@member1:example.invalid".to_owned(),
                display_label: "Member One".to_owned(),
            },
            display_label: "Member One".to_owned(),
        },
    ]);

    {
        let runtime = CoreRuntime::start_with_data_dir_and_file_credentials(
            data_dir.path().to_path_buf(),
            credential_dir.path().to_path_buf(),
        );
        let mut conn = runtime.attach();
        inject_ready_local_fallback_room(&runtime, "!room:example.test").await;
        wait_for_state(&mut conn, |state| {
            matches!(state.session, SessionState::Ready(_))
                && state.timeline.room_id.as_deref() == Some("!room:example.test")
                && state.timeline.scheduled_send_capability
                    == ScheduledSendCapability::LocalFallback
        })
        .await;

        submit_composer_command(
            &conn,
            CoreCommand::App(AppCommand::ScheduleSend {
                request_id: conn.next_request_id(),
                expected_account: session_key(),
                room_id: "!room:example.test".to_owned(),
                thread_root_event_id: None,
                document: mention_doc.clone(),
                send_at_ms,
                draft_revision: 0.into(),
            }),
        )
        .await
        .expect("schedule mention send");

        wait_for_state(&mut conn, |state| state.timeline.scheduled_sends.len() == 1).await;
        drop(conn);
        runtime.shutdown_checked().await.expect("ordered shutdown");
    }

    let restarted = CoreRuntime::start_with_data_dir_and_file_credentials(
        data_dir.path().to_path_buf(),
        credential_dir.path().to_path_buf(),
    );
    let mut conn = restarted.attach();
    inject_ready_local_fallback_room(&restarted, "!room:example.test").await;

    let snapshot = wait_for_state(&mut conn, |state| {
        state
            .timeline
            .scheduled_sends
            .first()
            .is_some_and(|item| item.body == "Reminder for @Member One")
    })
    .await;
    assert_eq!(snapshot.timeline.scheduled_sends[0].send_at_ms, send_at_ms);
    assert_eq!(
        snapshot.timeline.scheduled_sends[0].document,
        Some(mention_doc)
    );
}

#[tokio::test]
async fn local_fallback_scheduled_send_reschedule_preserves_mention_document_across_restart() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let credential_dir = tempfile::tempdir().expect("credential dir");
    let initial_send_at_ms = future_epoch_ms(Duration::from_secs(60));
    let rescheduled_send_at_ms = future_epoch_ms(Duration::from_secs(180));
    let mention_doc = koushi_state::ComposerDocument::new(vec![
        koushi_state::ComposerInline::Text {
            text: "Rescheduled for ".to_owned(),
        },
        koushi_state::ComposerInline::Mention {
            target: koushi_state::MentionTarget::User {
                user_id: "@member1:example.invalid".to_owned(),
                display_label: "Member One".to_owned(),
            },
            display_label: "Member One".to_owned(),
        },
    ]);

    {
        let runtime = CoreRuntime::start_with_data_dir_and_file_credentials(
            data_dir.path().to_path_buf(),
            credential_dir.path().to_path_buf(),
        );
        let mut conn = runtime.attach();
        inject_ready_local_fallback_room(&runtime, "!room:example.test").await;
        wait_for_state(&mut conn, |state| {
            matches!(state.session, SessionState::Ready(_))
                && state.timeline.room_id.as_deref() == Some("!room:example.test")
                && state.timeline.scheduled_send_capability
                    == ScheduledSendCapability::LocalFallback
        })
        .await;

        submit_composer_command(
            &conn,
            CoreCommand::App(AppCommand::ScheduleSend {
                request_id: conn.next_request_id(),
                expected_account: session_key(),
                room_id: "!room:example.test".to_owned(),
                thread_root_event_id: None,
                document: "initial body".into(),
                send_at_ms: initial_send_at_ms,
                draft_revision: 0.into(),
            }),
        )
        .await
        .expect("schedule initial send");
        let scheduled =
            wait_for_state(&mut conn, |state| state.timeline.scheduled_sends.len() == 1).await;
        let scheduled_id = scheduled.timeline.scheduled_sends[0].scheduled_id.clone();

        conn.command(CoreCommand::App(AppCommand::RescheduleScheduledSend {
            request_id: conn.next_request_id(),
            scheduled_id,
            document: mention_doc.clone(),
            send_at_ms: rescheduled_send_at_ms,
        }))
        .await
        .expect("reschedule mention send");

        let rescheduled = wait_for_state(&mut conn, |state| {
            state
                .timeline
                .scheduled_sends
                .first()
                .is_some_and(|item| item.send_at_ms == rescheduled_send_at_ms)
        })
        .await;
        assert_eq!(
            rescheduled.timeline.scheduled_sends[0].document,
            Some(mention_doc.clone())
        );
        assert_eq!(
            rescheduled.timeline.scheduled_sends[0].body,
            "Rescheduled for @Member One"
        );
        drop(conn);
        runtime.shutdown_checked().await.expect("ordered shutdown");
    }

    let restarted = CoreRuntime::start_with_data_dir_and_file_credentials(
        data_dir.path().to_path_buf(),
        credential_dir.path().to_path_buf(),
    );
    let mut conn = restarted.attach();
    inject_ready_local_fallback_room(&restarted, "!room:example.test").await;

    let snapshot = wait_for_state(&mut conn, |state| {
        state
            .timeline
            .scheduled_sends
            .first()
            .is_some_and(|item| item.send_at_ms == rescheduled_send_at_ms)
    })
    .await;
    assert_eq!(
        snapshot.timeline.scheduled_sends[0].document,
        Some(mention_doc)
    );
    assert_eq!(
        snapshot.timeline.scheduled_sends[0].body,
        "Rescheduled for @Member One"
    );
}

#[tokio::test]
async fn local_fallback_scheduled_sends_survive_verification_gate_reentry() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let credential_dir = tempfile::tempdir().expect("credential dir");
    let send_at_ms = future_epoch_ms(Duration::from_secs(120));

    {
        let runtime = CoreRuntime::start_with_data_dir_and_file_credentials(
            data_dir.path().to_path_buf(),
            credential_dir.path().to_path_buf(),
        );
        let mut conn = runtime.attach();
        inject_ready_local_fallback_room(&runtime, "!room:example.test").await;
        wait_for_state(&mut conn, |state| {
            matches!(state.session, SessionState::Ready(_))
                && state.timeline.room_id.as_deref() == Some("!room:example.test")
        })
        .await;

        submit_composer_command(
            &conn,
            CoreCommand::App(AppCommand::ScheduleSend {
                request_id: conn.next_request_id(),
                expected_account: session_key(),
                room_id: "!room:example.test".to_owned(),
                thread_root_event_id: None,
                document: "survives lock".into(),
                send_at_ms,
                draft_revision: 0.into(),
            }),
        )
        .await
        .expect("schedule send");
        wait_for_state(&mut conn, |state| state.timeline.scheduled_sends.len() == 1).await;

        runtime.inject_actions(vec![AppAction::SessionLocked]).await;
        wait_for_state(&mut conn, |state| {
            matches!(
                state.session,
                SessionState::Provisional {
                    phase: koushi_state::ProvisionalPhase::DiscoveringMethods,
                    ..
                }
            ) && state.scheduled_sends.items.is_empty()
        })
        .await;
        drop(conn);
        runtime.shutdown_checked().await.expect("ordered shutdown");
    }

    let restarted = CoreRuntime::start_with_data_dir_and_file_credentials(
        data_dir.path().to_path_buf(),
        credential_dir.path().to_path_buf(),
    );
    let mut conn = restarted.attach();
    inject_ready_local_fallback_room(&restarted, "!room:example.test").await;

    let snapshot = wait_for_state(&mut conn, |state| {
        state
            .timeline
            .scheduled_sends
            .first()
            .is_some_and(|item| item.body == "survives lock")
    })
    .await;
    assert_eq!(snapshot.timeline.scheduled_sends[0].send_at_ms, send_at_ms);
}

#[tokio::test]
async fn due_local_fallback_scheduled_send_is_retained_for_retry_after_restart() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let credential_dir = tempfile::tempdir().expect("credential dir");
    let send_at_ms = future_epoch_ms(Duration::from_millis(1_500));

    {
        let runtime = CoreRuntime::start_with_data_dir_and_file_credentials(
            data_dir.path().to_path_buf(),
            credential_dir.path().to_path_buf(),
        );
        let mut conn = runtime.attach();
        inject_ready_local_fallback_room(&runtime, "!room:example.test").await;
        wait_for_state(&mut conn, |state| {
            matches!(state.session, SessionState::Ready(_))
                && state.timeline.room_id.as_deref() == Some("!room:example.test")
                && state.timeline.scheduled_send_capability
                    == ScheduledSendCapability::LocalFallback
        })
        .await;

        submit_composer_command(
            &conn,
            CoreCommand::App(AppCommand::ScheduleSend {
                request_id: conn.next_request_id(),
                expected_account: session_key(),
                room_id: "!room:example.test".to_owned(),
                thread_root_event_id: None,
                document: "retry after restart".into(),
                send_at_ms,
                draft_revision: 0.into(),
            }),
        )
        .await
        .expect("schedule send");

        wait_for_state(&mut conn, |state| state.timeline.scheduled_sends.len() == 1).await;
        drop(conn);
        runtime.shutdown_checked().await.expect("ordered shutdown");
    }

    let restarted = CoreRuntime::start_with_data_dir_and_file_credentials(
        data_dir.path().to_path_buf(),
        credential_dir.path().to_path_buf(),
    );
    let mut conn = restarted.attach();
    inject_ready_local_fallback_room(&restarted, "!room:example.test").await;

    wait_for_state(&mut conn, |state| {
        state
            .timeline
            .scheduled_sends
            .first()
            .is_some_and(|item| item.body == "retry after restart")
    })
    .await;

    let snapshot = wait_for_state(&mut conn, |state| {
        state
            .scheduled_sends
            .items
            .values()
            .any(|item| item.body == "retry after restart" && item.send_at_ms > send_at_ms)
    })
    .await;
    assert_eq!(snapshot.scheduled_sends.items.len(), 1);
}

#[tokio::test]
async fn cancelled_local_fallback_scheduled_send_does_not_resurrect_on_restart() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let credential_dir = tempfile::tempdir().expect("credential dir");

    {
        let runtime = CoreRuntime::start_with_data_dir_and_file_credentials(
            data_dir.path().to_path_buf(),
            credential_dir.path().to_path_buf(),
        );
        let mut conn = runtime.attach();
        inject_ready_local_fallback_room(&runtime, "!room:example.test").await;
        wait_for_state(&mut conn, |state| {
            matches!(state.session, SessionState::Ready(_))
                && state.timeline.room_id.as_deref() == Some("!room:example.test")
                && state.timeline.scheduled_send_capability
                    == ScheduledSendCapability::LocalFallback
        })
        .await;

        submit_composer_command(
            &conn,
            CoreCommand::App(AppCommand::ScheduleSend {
                request_id: conn.next_request_id(),
                expected_account: session_key(),
                room_id: "!room:example.test".to_owned(),
                thread_root_event_id: None,
                document: "cancel before restart".into(),
                send_at_ms: future_epoch_ms(Duration::from_secs(120)),
                draft_revision: 0.into(),
            }),
        )
        .await
        .expect("schedule send");

        let scheduled =
            wait_for_state(&mut conn, |state| state.timeline.scheduled_sends.len() == 1).await;
        conn.command(CoreCommand::App(AppCommand::CancelScheduledSend {
            request_id: conn.next_request_id(),
            scheduled_id: scheduled.timeline.scheduled_sends[0].scheduled_id.clone(),
        }))
        .await
        .expect("cancel scheduled send");
        wait_for_state(&mut conn, |state| state.timeline.scheduled_sends.is_empty()).await;
        drop(conn);
        runtime.shutdown_checked().await.expect("ordered shutdown");
    }

    let restarted = CoreRuntime::start_with_data_dir_and_file_credentials(
        data_dir.path().to_path_buf(),
        credential_dir.path().to_path_buf(),
    );
    let mut conn = restarted.attach();
    inject_ready_local_fallback_room(&restarted, "!room:example.test").await;

    let snapshot = wait_for_state_event(&mut conn, |state| {
        matches!(state.session, SessionState::Ready(_))
            && state.timeline.room_id.as_deref() == Some("!room:example.test")
            && state.timeline.scheduled_sends.is_empty()
            && state.scheduled_sends.items.is_empty()
    })
    .await;
    assert!(snapshot.scheduled_sends.items.is_empty());
}

async fn inject_ready_local_fallback_room(runtime: &CoreRuntime, room_id: &str) {
    runtime
        .inject_actions(restore_ready_actions![
            AppAction::RoomListUpdated {
                spaces: vec![],
                rooms: vec![room_summary(room_id)],
            },
            AppAction::SelectRoom {
                room_id: room_id.to_owned(),
            },
            AppAction::TimelineSubscribed {
                room_id: room_id.to_owned(),
            },
            AppAction::ScheduledSendCapabilityChanged {
                capability: ScheduledSendCapability::LocalFallback,
            },
        ])
        .await;
}

#[tokio::test]
async fn scheduled_recognized_unavailable_command_is_rejected_before_acceptance() {
    // Issue #450: a recognized-but-unavailable slash command (/join, /invite)
    // must be rejected terminally at schedule time — never accepted, never
    // cleared from the draft, and never scheduled for a dispatch/retry loop.
    let (runtime, mut conn, _, _data_dir, _credential_dir) =
        ready_room_conn("!room:example.test").await;
    runtime
        .inject_actions(vec![AppAction::ScheduledSendCapabilityChanged {
            capability: ScheduledSendCapability::LocalFallback,
        }])
        .await;
    submit_composer_command(
        &conn,
        CoreCommand::App(AppCommand::SetComposerDraft {
            request_id: conn.next_request_id(),
            expected_account: session_key(),
            room_id: "!room:example.test".to_owned(),
            document: "keep draft".into(),
            revision: ComposerDraftRevision::from_u64(7),
        }),
    )
    .await
    .expect("seed scheduled draft");
    wait_for_state(&mut conn, |state| {
        state.timeline.composer.draft == "keep draft"
            && state.timeline.scheduled_send_capability == ScheduledSendCapability::LocalFallback
    })
    .await;

    let request_id = conn.next_request_id();
    submit_composer_command(
        &conn,
        CoreCommand::App(AppCommand::ScheduleSend {
            request_id,
            expected_account: session_key(),
            room_id: "!room:example.test".to_owned(),
            thread_root_event_id: None,
            document: "/join #room:example.test".into(),
            send_at_ms: future_epoch_ms(Duration::from_secs(60)),
            draft_revision: ComposerDraftRevision::from_u64(7),
        }),
    )
    .await
    .expect("submit recognized-unavailable scheduled send");

    let event = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            match conn.recv_event().await.expect("runtime event stream") {
                event @ CoreEvent::Room(
                    koushi_protocol::event::RoomEvent::ComposerSlashCommandRejected { .. },
                ) => {
                    break event;
                }
                event @ CoreEvent::OperationFailed {
                    request_id: failed_request_id,
                    ..
                } if failed_request_id == request_id => break event,
                _ => continue,
            }
        }
    })
    .await
    .expect("scheduled rejection should be correlated");
    let (rejected_key, rejected_request_id) = match &event {
        CoreEvent::Room(koushi_protocol::event::RoomEvent::ComposerSlashCommandRejected {
            key,
            request_id,
        }) => (key, *request_id),
        other => panic!("unexpected event: {other:?}"),
    };
    assert_eq!(rejected_request_id, request_id);
    // Keyed to the main room under the canonical account.
    assert_eq!(
        rejected_key,
        &koushi_core::TimelineKey::room(
            koushi_core::AccountKey(session_key().user_id),
            "!room:example.test",
        )
    );
    let snapshot = conn.snapshot();
    // Nothing was scheduled and the draft survives untouched.
    assert!(snapshot.timeline.scheduled_sends.is_empty());
    assert_eq!(snapshot.timeline.composer.draft, "keep draft");
}

#[tokio::test]
async fn rescheduling_to_a_recognized_unavailable_command_is_rejected_and_preserves_the_item() {
    // Issue #450: rescheduling to /join or /invite must be rejected
    // terminally without touching the existing scheduled item (no permanent
    // dispatch/retry loop).
    let (runtime, mut conn, _, _data_dir, _credential_dir) =
        ready_room_conn("!room:example.test").await;
    runtime
        .inject_actions(vec![
            AppAction::ScheduledSendCapabilityChanged {
                capability: ScheduledSendCapability::LocalFallback,
            },
            AppAction::OpenThread {
                room_id: "!room:example.test".to_owned(),
                root_event_id: "$thread-root:example.test".to_owned(),
                intent: koushi_state::ThreadOpenIntent::ExistingThread,
            },
            AppAction::ThreadSubscribed {
                room_id: "!room:example.test".to_owned(),
                root_event_id: "$thread-root:example.test".to_owned(),
            },
        ])
        .await;
    wait_for_state(&mut conn, |state| {
        state.timeline.scheduled_send_capability == ScheduledSendCapability::LocalFallback
            && matches!(state.thread, koushi_state::ThreadPaneState::Open { .. })
    })
    .await;

    let schedule_request = conn.next_request_id();
    submit_composer_command(
        &conn,
        CoreCommand::App(AppCommand::ScheduleSend {
            request_id: schedule_request,
            expected_account: session_key(),
            room_id: "!room:example.test".to_owned(),
            thread_root_event_id: Some("$thread-root:example.test".to_owned()),
            document: "valid scheduled body".into(),
            send_at_ms: future_epoch_ms(Duration::from_secs(60)),
            draft_revision: ComposerDraftRevision::from_u64(1),
        }),
    )
    .await
    .expect("submit valid scheduled send");
    let scheduled_snapshot = wait_for_state(&mut conn, |state| {
        state
            .scheduled_sends
            .items
            .values()
            .any(|item| item.body == "valid scheduled body")
    })
    .await;
    let scheduled_id = scheduled_snapshot
        .scheduled_sends
        .items
        .values()
        .find(|item| item.body == "valid scheduled body")
        .map(|item| item.scheduled_id.clone())
        .expect("scheduled item exists");

    let request_id = conn.next_request_id();
    conn.command(CoreCommand::App(AppCommand::RescheduleScheduledSend {
        request_id,
        scheduled_id: scheduled_id.clone(),
        document: koushi_state::ComposerDocument::from_plain_text(
            "/join #room:example.test".to_owned(),
        ),
        send_at_ms: future_epoch_ms(Duration::from_secs(120)),
    }))
    .await
    .expect("submit invalid reschedule");

    let event = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            match conn.recv_event().await.expect("runtime event stream") {
                event @ CoreEvent::Room(
                    koushi_protocol::event::RoomEvent::ComposerSlashCommandRejected { .. },
                ) => {
                    break event;
                }
                event @ CoreEvent::OperationFailed {
                    request_id: failed_request_id,
                    ..
                } if failed_request_id == request_id => break event,
                _ => continue,
            }
        }
    })
    .await
    .expect("reschedule rejection should be correlated");
    let (rejected_key, rejected_request_id) = match &event {
        CoreEvent::Room(koushi_protocol::event::RoomEvent::ComposerSlashCommandRejected {
            key,
            request_id,
        }) => (key, *request_id),
        other => panic!("unexpected event: {other:?}"),
    };
    assert_eq!(rejected_request_id, request_id);
    // The item is a THREAD item but the reschedule rejection is keyed to the
    // item's room (main-pane scheduled list) under the canonical account —
    // visible without the thread being open.
    assert_eq!(
        rejected_key,
        &koushi_core::TimelineKey::room(
            koushi_core::AccountKey(session_key().user_id),
            "!room:example.test",
        )
    );
    // The existing item is preserved with its original body and thread root.
    let snapshot = conn.snapshot();
    assert_eq!(
        snapshot
            .scheduled_sends
            .items
            .values()
            .find(|item| item.scheduled_id == scheduled_id)
            .map(|item| (item.body.as_str(), item.thread_root_event_id.as_deref())),
        Some(("valid scheduled body", Some("$thread-root:example.test")))
    );
}

/// Finds the encrypted scheduled-send store written under an isolated data dir.
fn scheduled_send_store_file(data_dir: &std::path::Path) -> std::path::PathBuf {
    let mut pending = vec![data_dir.to_owned()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .file_name()
                .is_some_and(|name| name == "scheduled.v1.enc")
            {
                return path;
            }
        }
    }
    panic!("scheduled-send store was not written under {data_dir:?}");
}

/// #1159: acceptance is not durability. A save that cannot reach the disk must
/// surface as an error, and a later successful save must clear it.
#[tokio::test]
async fn a_failed_local_scheduled_send_save_is_reported_and_cleared_by_a_later_save() {
    let (runtime, data_dir, _credential_dir) = runtime_with_file_credentials();
    let mut conn = runtime.attach();
    runtime
        .inject_actions(restore_ready_actions![
            AppAction::RoomListUpdated {
                spaces: vec![],
                rooms: vec![room_summary("!room:example.test")],
            },
            AppAction::SelectRoom {
                room_id: "!room:example.test".to_owned(),
            },
            AppAction::TimelineSubscribed {
                room_id: "!room:example.test".to_owned(),
            },
            AppAction::ScheduledSendCapabilityChanged {
                capability: ScheduledSendCapability::LocalFallback,
            },
            AppAction::ComposerDraftChanged {
                room_id: "!room:example.test".to_owned(),
                document: "scheduled body".into(),
            },
        ])
        .await;
    wait_for_state(&mut conn, |state| {
        state.timeline.composer.draft == "scheduled body"
    })
    .await;

    submit_composer_command(
        &conn,
        CoreCommand::App(AppCommand::ScheduleSend {
            request_id: conn.next_request_id(),
            expected_account: session_key(),
            room_id: "!room:example.test".to_owned(),
            thread_root_event_id: None,
            document: "scheduled body".into(),
            send_at_ms: future_epoch_ms(Duration::from_secs(60)),
            draft_revision: 1.into(),
        }),
    )
    .await
    .expect("schedule send");
    let scheduled =
        wait_for_state(&mut conn, |state| state.timeline.scheduled_sends.len() == 1).await;
    assert!(
        !scheduled
            .errors
            .iter()
            .any(|error| error.code == "scheduled_send_persistence_failed")
    );
    let scheduled_id = scheduled.timeline.scheduled_sends[0].scheduled_id.clone();

    // Replace the store directory with a regular file: `create_dir_all` then
    // fails for every later save, regardless of process privileges.
    let store_file = scheduled_send_store_file(data_dir.path());
    let store_dir = store_file.parent().expect("store directory").to_owned();
    std::fs::remove_dir_all(&store_dir).expect("remove store directory");
    std::fs::write(&store_dir, b"not a directory").expect("clobber store directory");

    conn.command(CoreCommand::App(AppCommand::RescheduleScheduledSend {
        request_id: conn.next_request_id(),
        scheduled_id: scheduled_id.clone(),
        document: koushi_state::ComposerDocument::from_plain_text("unsaved edit".to_owned()),
        send_at_ms: future_epoch_ms(Duration::from_secs(120)),
    }))
    .await
    .expect("reschedule without a writable store");

    let failed = wait_for_state(&mut conn, |state| {
        state
            .errors
            .iter()
            .any(|error| error.code == "scheduled_send_persistence_failed")
    })
    .await;
    // The reservation is accepted and visible; only its durability is in doubt.
    assert_eq!(failed.timeline.scheduled_sends.len(), 1);
    assert_eq!(
        failed.timeline.scheduled_sends[0].body,
        "unsaved edit".to_owned()
    );

    // Restoring the path lets the next whole-store write clear the notice.
    std::fs::remove_file(&store_dir).expect("remove clobbering file");
    conn.command(CoreCommand::App(AppCommand::RescheduleScheduledSend {
        request_id: conn.next_request_id(),
        scheduled_id,
        document: koushi_state::ComposerDocument::from_plain_text("saved edit".to_owned()),
        send_at_ms: future_epoch_ms(Duration::from_secs(180)),
    }))
    .await
    .expect("reschedule with a writable store");

    wait_for_state(&mut conn, |state| {
        !state
            .errors
            .iter()
            .any(|error| error.code == "scheduled_send_persistence_failed")
    })
    .await;
}
