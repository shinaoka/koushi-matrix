use super::cleanup::{
    cleanup_after_full_flow, cleanup_after_login_sync, cleanup_e2ee_callers_after_stage_failure,
    cleanup_normal_secondary_participant_for_qa,
};
use super::diagnostics::room_list_summary;
use super::event_wait::{
    find_timeline_item_with_body, print_room_badge_private_summary,
    send_main_timeline_read_receipt, settle_room_badge_unread_count, start_sync_for_qa,
    stop_sync_for_qa, wait_for_bodies_and_pagination_settle, wait_for_initial_items,
    wait_for_item_with_body, wait_for_logged_in, wait_for_logged_out,
    wait_for_operation_failed_and_signed_out, wait_for_ready_snapshot,
    wait_for_room_badge_unread_count, wait_for_room_created, wait_for_room_joined,
    wait_for_root_thread_unread, wait_for_send_completed, wait_for_send_flow_completion,
    wait_for_session_restored, wait_for_space_child_set, wait_for_space_created,
    wait_for_sync_started_and_running, wait_for_sync_stopped, wait_for_user_invited,
};
use super::fixtures::private_room_options;
use super::participants::{
    QaOwnedLoggedInRuntime, QaOwnedRuntimeParticipant, QaParticipantLoginGate,
    QaParticipantLoginOutcome, complete_new_identity_gate_for_qa, login_synced_participant_for_qa,
    qa_data_dir, retain_or_cleanup_e2ee_callers_after_stage, start_qa_runtime,
};
use super::registry::{
    DEVICE_A, DEVICE_B, EVENT_TIMEOUT, QaConfig, QaScenario, QaStage, THREAD_REPLY_BODY,
    THREAD_ROOT_BODY, TIMELINE_INITIAL_EVENT_TIMEOUT, TimelineStressConfig, scenario_report,
    should_run_focused_send_queue_route, should_run_normal_secondary_participant,
};
use super::scenario_account_notifications::run_account_notifications_stage;
use super::scenario_anchored_history::{
    BACKWARD_ANCHOR_INDEX, confirm_anchored_live_tail, finish_anchored_gap_isolation,
    paginate_anchored_backward_to, paginate_anchored_forward_to_live_end,
    prepare_anchored_gap_isolation, resubscribe_live_timeline, seed_newer_history,
};
use super::scenario_history_export::run_room_history_export_stage;
use super::scenario_identity::{
    run_credential_health_stage, run_e2ee_login_store_scenario, run_e2ee_trust_stage,
    run_gate_negative_stage, run_gate_no_proof_stage, run_gate_restore_stage,
    run_native_attention_stage, run_provisional_device_cleanup_qa, run_session_status_stage,
};
use super::scenario_mcp_message_actions::run_mcp_message_actions_scenario;
use super::scenario_read_state::{run_read_state_convergence_scenario, send_text_and_wait_event};
use super::scenario_rooms::{
    pin_event_with_retry, run_directory_stage, run_invites_dm_stage, run_room_management_stage,
    run_room_people_projection_stage, wait_for_pinned_state, wait_for_room_list_containing,
    wait_for_unpin_event_completed,
};
use super::scenario_search::{
    poll_search_until_absent, poll_search_until_found, run_hide_redacted_stage,
    run_search_crawler_stage, search_hit_opens_thread_pane, wait_for_paginate_end_reached,
};
use super::scenario_thread_late_joiner::run_thread_late_joiner_scenario;
use super::scenario_timeline::{
    assert_thread_reply_relation, observe_reply_quote_lifecycle, run_activity_stage,
    run_composer_stage, run_focused_send_queue_scenario, run_link_preview_stage,
    run_live_signals_stage, run_media_stage, run_scheduled_send_stage, run_send_queue_stage,
    run_timeline_reconnect_scenario, run_timeline_stress_replay_stage, run_timeline_stress_stage,
    thread_initial_items_need_paginate_backfill, unsubscribe_timeline_for_qa, wait_for_edit_diff,
    wait_for_redact_diff, wait_for_remote_edit_diff, wait_for_remote_redact_diff,
    wait_for_room_thread_summary_and_chip_unread, wait_for_room_timeline_thread_summary,
    wait_for_thread_panel_and_room_summary, wait_for_thread_reply_item,
    wait_for_timeline_navigation,
};
use super::scenario_user_verification::run_user_verification_stage;
use super::viewport_observation::{
    report_live_end_viewport_for_qa, wait_for_thread_root_latest_row,
};
use super::{
    AccountCommand, AppCommand, AppState, AuthSecret, ComposerDocument, CoreCommand,
    CoreConnection, CoreFailure, Duration, Future, PaginationDirection, ReplyQuoteState,
    RoomCommand, SyncCommand, TimelineBottomArrival, TimelineCommand, TimelineKey, TimelineKind,
    TimelineUnreadPosition, TimelineViewportObservation,
};
use koushi_protocol::CoreEvent;
use koushi_protocol::command::EventNavigationMissingTargetPolicy;
use koushi_state::{EventNavigationSource, EventNavigationState, FocusedContextState};

/// Emits closed-shape, private-data-free per-stage start and wall-time markers
/// so the headless QA runner can summarize per-scenario wall time and name the
/// active stage on failure or timeout. `qa_stage_timing` is emitted only via
/// [`QaStageTimer::finish`] on `Ok`, so a failing or timed-out stage stays
/// recorded as `active_stage` for downstream failure-coordinate formatting.
struct QaStageTimer {
    stage: &'static str,
    started: std::time::Instant,
}

impl QaStageTimer {
    fn start_named(name: &'static str) -> Self {
        println!("qa_stage_start stage={name}");
        Self {
            stage: name,
            started: std::time::Instant::now(),
        }
    }

    fn finish(self) {
        println!(
            "qa_stage_timing stage={} elapsed_ms={}",
            self.stage,
            self.started.elapsed().as_millis()
        );
    }
}

/// Bound a named QA stage inside the multi-stage orchestrator to a deterministic
/// budget so a single hanging stage fails loudly naming itself instead of
/// stalling until the outer runner kill.
pub(super) async fn run_named_stage_with_timeout<T, F>(
    stage_name: &'static str,
    timeout: Duration,
    fut: F,
) -> Result<T, String>
where
    F: Future<Output = Result<T, String>>,
{
    let timer = QaStageTimer::start_named(stage_name);
    match tokio::time::timeout(timeout, fut).await {
        Ok(Ok(value)) => {
            timer.finish();
            Ok(value)
        }
        Ok(Err(error)) => Err(error),
        Err(_) => Err(format!(
            "stage {stage_name} timed out: exceeded {}s per-stage budget",
            timeout.as_secs()
        )),
    }
}

/// Bound each QA stage inside the multi-stage orchestrator to a deterministic
/// budget so a single hanging stage fails loudly naming itself instead of
/// stalling until the outer runner kill.
pub(super) async fn run_stage_with_timeout<T, F>(
    stage: QaStage,
    timeout: Duration,
    fut: F,
) -> Result<T, String>
where
    F: Future<Output = Result<T, String>>,
{
    run_named_stage_with_timeout(stage.slug(), timeout, fut).await
}

async fn run_stage<T, F>(stage: QaStage, fut: F) -> Result<T, String>
where
    F: Future<Output = Result<T, String>>,
{
    run_stage_with_timeout(stage, stage.stage_timeout(), fut).await
}

/// #1592: a reply quote opens the original through the focused-context
/// navigation path, not by scrolling React state. Wait for Rust to anchor the
/// reply-quote source and open the exact room/event.
async fn wait_for_reply_quote_jump(
    conn: &mut CoreConnection,
    room_id: &str,
    event_id: &str,
    label: &str,
) -> Result<(), String> {
    let matches = |state: &AppState| {
        matches!(
            &state.navigation.event_navigation,
            EventNavigationState::Anchored {
                source: EventNavigationSource::ReplyQuote,
                ..
            }
        ) && matches!(
            &state.focused_context,
            FocusedContextState::Open {
                room_id: focused_room_id,
                event_id: focused_event_id,
                ..
            } if focused_room_id == room_id && focused_event_id == event_id
        )
    };
    if matches(&conn.snapshot()) {
        return Ok(());
    }
    tokio::time::timeout(EVENT_TIMEOUT, async {
        loop {
            match conn.recv_event().await {
                Ok(CoreEvent::OperationFailed { failure, .. }) => {
                    return Err(format!("{label}: navigation failed: {failure:?}"));
                }
                Ok(_) => {}
                Err(error) => return Err(format!("{label}: event stream failed: {error:?}")),
            }
            if matches(&conn.snapshot()) {
                return Ok(());
            }
        }
    })
    .await
    .map_err(|_| format!("{label}: timed out waiting for the reply quote jump"))?
}

async fn wait_for_redact_edit_snapshot(
    conn: &mut CoreConnection,
    label: &str,
    predicate: impl Fn(&AppState) -> bool,
) -> Result<(), String> {
    if predicate(&conn.snapshot()) {
        return Ok(());
    }
    tokio::time::timeout(EVENT_TIMEOUT, async {
        loop {
            conn.recv_event()
                .await
                .map_err(|error| format!("{label}: event stream failed: {error:?}"))?;
            if predicate(&conn.snapshot()) {
                return Ok(());
            }
        }
    })
    .await
    .map_err(|_| format!("{label}: timed out waiting for authoritative snapshot"))?
}

pub(super) async fn run_async(config: QaConfig, scenario: QaScenario) -> Result<String, String> {
    if scenario == QaScenario::HistoryKeyRecoveryWindow {
        println!("safety=ok");
        super::scenario_history_key_recovery_window::run(&config).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::Safety {
        println!("safety=ok");
        return Ok(scenario_report(&config.server_kind, scenario));
    }

    if scenario == QaScenario::TimelineReconnect {
        println!("safety=ok");
        run_timeline_reconnect_scenario(&config).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::AvatarDemand {
        println!("safety=ok");
        super::scenario_avatars::run_avatar_demand_scenario(&config).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::CachedReadBeforeFirstSync {
        println!("safety=ok");
        super::scenario_cached_read_before_first_sync::run_cached_read_before_first_sync_scenario(
            &config,
        )
        .await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::ReadStateConvergence {
        println!("safety=ok");
        run_read_state_convergence_scenario(&config).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::HiddenStateAcl {
        println!("safety=ok");
        super::scenario_hidden_state_acl::run_hidden_state_acl_scenario(&config).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::SearchCrawlerCatchup {
        println!("safety=ok");
        super::scenario_search_catchup::run_search_crawler_catchup_scenario(&config).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::SearchIndexingPolicy {
        println!("safety=ok");
        super::scenario_search_indexing_policy::run_search_indexing_policy_scenario(&config)
            .await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::ThreadLateJoiner {
        println!("safety=ok");
        run_thread_late_joiner_scenario(&config).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::ThreadReceiptFreshSession {
        println!("safety=ok");
        super::scenario_thread_receipt_fresh_session::run_thread_receipt_fresh_session_scenario(
            &config,
        )
        .await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::IdleSyncGapInspection {
        println!("safety=ok");
        super::scenario_idle_sync_gap_inspection::run_idle_sync_gap_inspection_scenario(&config)
            .await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::ScrollBackCachedHistory {
        println!("safety=ok");
        super::scenario_scroll_back_cached_history::run_scroll_back_cached_history_scenario(
            &config,
        )
        .await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::InactiveRoomHistory {
        println!("safety=ok");
        super::scenario_inactive_room_history::run_inactive_room_history_scenario(&config).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::NotificationDelivery {
        println!("safety=ok");
        super::scenario_notification_delivery::run_notification_delivery_scenario(&config).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::McpMessageActions {
        println!("safety=ok");
        run_mcp_message_actions_scenario(&config).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::SavedMessages {
        println!("safety=ok");
        super::scenario_saved_messages::run_saved_messages_scenario(&config).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::ImagePacks {
        println!("safety=ok");
        super::scenario_image_packs::run_image_packs_scenario(&config).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::Polls {
        println!("safety=ok");
        super::scenario_polls::run_polls_scenario(&config).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::GifPicker {
        println!("safety=ok");
        super::scenario_gif_picker::run_gif_picker_scenario(&config).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::GateNoProof {
        println!("safety=ok");
        run_gate_no_proof_stage(&config).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if should_run_focused_send_queue_route(scenario) {
        println!("safety=ok");
        run_focused_send_queue_scenario(&config).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }
    if scenario == QaScenario::E2eeLoginStore {
        println!("safety=ok");
        run_e2ee_login_store_scenario(&config).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }

    // Measure actual media HTTP traffic through the existing local QA proxy.
    // Keep it alive for the whole runtime/session lifetime, including restarts.
    let media_proxy = (scenario.should_run_stage(QaStage::Media)
        || scenario.should_run_stage(QaStage::LiveSignals))
    .then(|| super::diagnostics::QaTcpProxy::start(&config.homeserver))
    .transpose()?;
    let config = media_proxy
        .as_ref()
        .map(|proxy| config.with_homeserver(proxy.homeserver_url()))
        .unwrap_or(config);

    // One CoreRuntime per synthetic user (two-device topology).
    let data_dir_a = qa_data_dir("a");
    let data_dir_b = qa_data_dir("b");

    // -----------------------------------------------------------------------
    // --- Login A (persistent store selected before authentication) ---
    // -----------------------------------------------------------------------
    let (mut runtime_a, mut conn_a, bootstrap_recovery_secret_a, mut account_key_a) =
        run_stage(QaStage::LoginSync, async {
            let runtime_a = start_qa_runtime(data_dir_a.clone());
            let mut conn_a = runtime_a.attach();

            let login_a_id = conn_a.next_request_id();
            conn_a
                .command(CoreCommand::Account(AccountCommand::LoginPassword {
                    request_id: login_a_id,
                    request: koushi_state::LoginRequest {
                        homeserver: config.homeserver.clone(),
                        username: config.user_a.clone(),
                        password: AuthSecret::new(config.password_a.clone()),
                        device_display_name: Some(DEVICE_A.to_owned()),
                    },
                    platform: koushi_state::DisplayPlatform::Linux,
                }))
                .await
                .map_err(|e| format!("submit login A: {e}"))?;

            // The runner registers a fresh synthetic user per leg, so primary A always
            // arrives as a new identity and parks in the verification gate. `LoggedIn`
            // is held in the actor's pending-ready events until the session is promoted,
            // so the gate has to be completed here or the wait below can only time out.
            //
            // This used to be an allowlist of scenarios, which silently broke every
            // scenario missing from it — `media`, `login_sync`, `timeline`, `reply`, and
            // the rest all timed out at login. Scenarios that must not bootstrap have
            // their own login route and return from `run_async` above this point, so
            // completing the gate unconditionally here cannot reach them. The helper
            // returns `Ok(None)` when the session is already `Ready`.
            let bootstrap_recovery_secret_a =
                complete_new_identity_gate_for_qa(&mut conn_a, &config.password_a).await?;
            println!("gate_new_identity_bootstrap=ok");

            let account_key_a = wait_for_logged_in(&mut conn_a, login_a_id, "login A").await?;
            wait_for_ready_snapshot(&mut conn_a, "session A Ready").await?;

            // -----------------------------------------------------------------------
            // --- Phase 3: Start sync A, assert Started + Running, record backend ---
            // -----------------------------------------------------------------------
            let sync_start_id = conn_a.next_request_id();
            conn_a
                .command(CoreCommand::Sync(SyncCommand::Start {
                    request_id: sync_start_id,
                }))
                .await
                .map_err(|e| format!("submit sync start A: {e}"))?;

            wait_for_sync_started_and_running(&mut conn_a, sync_start_id, "sync start A").await?;

            println!("sync_a=running");
            println!("login_sync=ok");
            Ok((
                runtime_a,
                conn_a,
                bootstrap_recovery_secret_a,
                account_key_a,
            ))
        })
        .await?;

    if scenario == QaScenario::TimelineStress {
        let stress = TimelineStressConfig::from_env()?;
        if stress.replay_existing {
            let runtime_b = start_qa_runtime(data_dir_b.clone());
            let mut conn_b = runtime_b.attach();

            let login_b_id = conn_b.next_request_id();
            conn_b
                .command(CoreCommand::Account(AccountCommand::LoginPassword {
                    request_id: login_b_id,
                    request: koushi_state::LoginRequest {
                        homeserver: config.homeserver.clone(),
                        username: config.user_b.clone(),
                        password: AuthSecret::new(config.password_b.clone()),
                        device_display_name: Some(DEVICE_B.to_owned()),
                    },
                    platform: koushi_state::DisplayPlatform::Linux,
                }))
                .await
                .map_err(|e| format!("timeline_stress replay: submit login B failed: {e}"))?;

            let account_key_b =
                wait_for_logged_in(&mut conn_b, login_b_id, "timeline_stress replay login B")
                    .await?;
            wait_for_ready_snapshot(&mut conn_b, "timeline_stress replay session B Ready").await?;

            let sync_start_b_id = conn_b.next_request_id();
            conn_b
                .command(CoreCommand::Sync(SyncCommand::Start {
                    request_id: sync_start_b_id,
                }))
                .await
                .map_err(|e| format!("timeline_stress replay: submit sync start B failed: {e}"))?;

            wait_for_sync_started_and_running(
                &mut conn_b,
                sync_start_b_id,
                "timeline_stress replay sync start B",
            )
            .await?;
            println!("sync_b=running");

            run_timeline_stress_replay_stage(
                &mut conn_a,
                &mut conn_b,
                &account_key_a,
                &account_key_b,
                stress,
            )
            .await?;
            cleanup_after_full_flow(
                conn_a,
                conn_b,
                runtime_a,
                runtime_b,
                data_dir_a,
                account_key_a,
                account_key_b,
            )
            .await?;
            return Ok(scenario_report(&config.server_kind, scenario));
        }
    }

    if scenario.should_run_stage(QaStage::SessionStatus) {
        run_stage(
            QaStage::SessionStatus,
            run_session_status_stage(&mut conn_a),
        )
        .await?;
    }

    if scenario.should_run_stage(QaStage::CredentialHealth) {
        run_stage(
            QaStage::CredentialHealth,
            run_credential_health_stage(&mut conn_a),
        )
        .await?;
    }

    if scenario.should_run_stage(QaStage::NativeAttention) {
        run_stage(
            QaStage::NativeAttention,
            run_native_attention_stage(&mut conn_a),
        )
        .await?;
    }

    if scenario.should_run_stage(QaStage::AccountNotifications) {
        run_stage(
            QaStage::AccountNotifications,
            run_account_notifications_stage(&config, &mut conn_a),
        )
        .await?;
    }

    if scenario == QaScenario::DeviceCleanup {
        run_provisional_device_cleanup_qa(&config).await?;
        drop(conn_a);
        runtime_a.shutdown().await;
        return Ok(scenario_report(&config.server_kind, scenario));
    }

    if scenario == QaScenario::E2eeTrust {
        run_e2ee_trust_stage(&config, &mut conn_a, &account_key_a, None).await?;
        drop(conn_a);
        runtime_a.shutdown().await;
        return Ok(scenario_report(&config.server_kind, scenario));
    }

    if scenario == QaScenario::GateRestore {
        run_gate_restore_stage(conn_a, runtime_a, data_dir_a, account_key_a).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }

    if scenario == QaScenario::GateNegative {
        run_gate_negative_stage(
            &config,
            &mut conn_a,
            bootstrap_recovery_secret_a
                .as_ref()
                .ok_or_else(|| "gate negative bootstrap recovery secret unavailable".to_owned())?,
        )
        .await?;
        drop(conn_a);
        runtime_a.shutdown().await;
        return Ok(scenario_report(&config.server_kind, scenario));
    }

    let mut normal_secondary = if should_run_normal_secondary_participant(scenario) {
        let participant = run_named_stage_with_timeout(
            "login_sync_b",
            QaStage::LoginSync.stage_timeout(),
            async {
                let participant = login_synced_participant_for_qa(
                    &config.homeserver,
                    data_dir_b.clone(),
                    &config.user_b,
                    &config.password_b,
                    DEVICE_B,
                    "normal secondary login B",
                    "normal secondary bootstrap gate B",
                    QaParticipantLoginGate::BootstrapNewIdentity,
                )
                .await?;
                println!("sync_b=running");
                Ok(participant)
            },
        )
        .await?;
        Some(participant)
    } else {
        None
    };

    if scenario.should_run_stage(QaStage::InvitesDm) {
        let participant_b = normal_secondary
            .as_mut()
            .ok_or_else(|| "InvitesDm requires the normal secondary participant".to_owned())?;
        run_stage(
            QaStage::InvitesDm,
            run_invites_dm_stage(&config, &mut conn_a, &mut participant_b.conn),
        )
        .await?;
    }

    if scenario.should_run_stage(QaStage::UserVerification) {
        let participant_b = normal_secondary.as_mut().ok_or_else(|| {
            "UserVerification requires the normal secondary participant".to_owned()
        })?;
        run_stage(
            QaStage::UserVerification,
            run_user_verification_stage(&config, &mut conn_a, &mut participant_b.conn),
        )
        .await?;
    }

    if scenario == QaScenario::InvitesDm || scenario == QaScenario::UserVerification {
        cleanup_normal_secondary_participant_for_qa(
            &mut normal_secondary,
            "InvitesDm/UserVerification normal secondary cleanup",
        )
        .await?;
        cleanup_after_login_sync(conn_a, runtime_a, data_dir_a, account_key_a).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }

    if scenario.should_run_stage(QaStage::Directory) {
        let conn_b = &mut normal_secondary
            .as_mut()
            .ok_or_else(|| "Directory requires the normal secondary participant".to_owned())?
            .conn;
        run_stage(QaStage::Directory, async {
            run_directory_stage(&config, &mut conn_a, conn_b).await?;
            Ok(())
        })
        .await?;
    }

    if !scenario.should_run_stage(QaStage::RoomSpace) {
        cleanup_normal_secondary_participant_for_qa(
            &mut normal_secondary,
            "pre-RoomSpace normal secondary cleanup",
        )
        .await?;
        cleanup_after_login_sync(conn_a, runtime_a, data_dir_a, account_key_a).await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }

    // -----------------------------------------------------------------------
    // --- Phase 4: Room operations (A creates room + space, invites B) ---
    // -----------------------------------------------------------------------

    let (room_id, mut runtime_b, mut conn_b, mut account_key_b) =
        run_stage(QaStage::RoomSpace, async {
            // A creates a room
            let create_room_id = conn_a.next_request_id();
            conn_a
                .command(CoreCommand::Room(RoomCommand::CreateRoom {
                    request_id: create_room_id,
                    options: private_room_options("QA Room", false),
                }))
                .await
                .map_err(|e| format!("submit create room: {e}"))?;

            let room_id = wait_for_room_created(&mut conn_a, create_room_id, "create room").await?;
            println!("room_created=ok");

            // A creates a space
            let create_space_id = conn_a.next_request_id();
            conn_a
                .command(CoreCommand::Room(RoomCommand::CreateSpace {
                    request_id: create_space_id,
                    name: "QA Space".to_owned(),
                }))
                .await
                .map_err(|e| format!("submit create space: {e}"))?;

            let space_id =
                wait_for_space_created(&mut conn_a, create_space_id, "create space").await?;
            println!("space_created=ok");

            // A sets room as child of space
            let set_child_id = conn_a.next_request_id();
            conn_a
                .command(CoreCommand::Room(RoomCommand::SetSpaceChild {
                    request_id: set_child_id,
                    space_id: space_id.clone(),
                    child_room_id: room_id.clone(),
                }))
                .await
                .map_err(|e| format!("submit set space child: {e}"))?;

            wait_for_space_child_set(
                &mut conn_a,
                set_child_id,
                &space_id,
                &room_id,
                "set space child",
            )
            .await?;
            println!("space_child_set=ok");

            // A invites B to the room
            let user_b_full_id = format!("@{}:{}", config.user_b, config.server_name);
            let invite_room_id = conn_a.next_request_id();
            conn_a
                .command(CoreCommand::Room(RoomCommand::InviteUser {
                    request_id: invite_room_id,
                    room_id: room_id.clone(),
                    user_id: user_b_full_id.clone(),
                }))
                .await
                .map_err(|e| format!("submit invite B to room: {e}"))?;

            wait_for_user_invited(
                &mut conn_a,
                invite_room_id,
                &room_id,
                &user_b_full_id,
                "invite B to room",
            )
            .await?;
            println!("invite_b_to_room=ok");

            // A invites B to the space
            let invite_space_id = conn_a.next_request_id();
            conn_a
                .command(CoreCommand::Room(RoomCommand::InviteUser {
                    request_id: invite_space_id,
                    room_id: space_id.clone(),
                    user_id: user_b_full_id.clone(),
                }))
                .await
                .map_err(|e| format!("submit invite B to space: {e}"))?;

            wait_for_user_invited(
                &mut conn_a,
                invite_space_id,
                &space_id,
                &user_b_full_id,
                "invite B to space",
            )
            .await?;
            println!("invite_b_to_space=ok");

            // Wait (event-driven, bounded) until A's room list contains the created
            // room AND the created space; the wait itself is the assertion.
            let snapshot_a = wait_for_room_list_containing(
                &mut conn_a,
                &room_id,
                &space_id,
                "room list A after creates",
            )
            .await?;
            let room_list_a = room_list_summary(&snapshot_a);
            println!("room_list_a={room_list_a}");

            // -----------------------------------------------------------------------
            // --- Reuse centrally logged-in B + join room + join space ---
            // -----------------------------------------------------------------------
            let normal_secondary = normal_secondary.take();
            let normal_secondary = normal_secondary
                .ok_or_else(|| "RoomSpace requires the normal secondary participant".to_owned())?;
            let QaParticipantLoginOutcome {
                runtime: runtime_b,
                conn: mut conn_b,
                account_key: account_key_b,
                bootstrap_recovery_secret: _,
            } = normal_secondary;

            // B joins the room
            let join_room_id = conn_b.next_request_id();
            conn_b
                .command(CoreCommand::Room(RoomCommand::JoinRoom {
                    request_id: join_room_id,
                    room_id: room_id.clone(),
                }))
                .await
                .map_err(|e| format!("submit join room B: {e}"))?;

            wait_for_room_joined(&mut conn_b, join_room_id, &room_id, "B joins room").await?;
            println!("b_joined_room=ok");

            // B joins the space
            let join_space_id = conn_b.next_request_id();
            conn_b
                .command(CoreCommand::Room(RoomCommand::JoinRoom {
                    request_id: join_space_id,
                    room_id: space_id.clone(),
                }))
                .await
                .map_err(|e| format!("submit join space B: {e}"))?;

            wait_for_room_joined(&mut conn_b, join_space_id, &space_id, "B joins space").await?;
            println!("b_joined_space=ok");

            // Wait (event-driven, bounded) until B's room list contains the joined
            // room AND the joined space; the wait itself is the assertion.
            let snapshot_b = wait_for_room_list_containing(
                &mut conn_b,
                &room_id,
                &space_id,
                "room list B after joins",
            )
            .await?;
            let room_list_b = room_list_summary(&snapshot_b);
            println!("room_list_b={room_list_b}");
            println!("room_space=ok");
            Ok((room_id, runtime_b, conn_b, account_key_b))
        })
        .await?;

    if scenario.should_run_stage(QaStage::RoomPeopleProjection) {
        run_stage(
            QaStage::RoomPeopleProjection,
            run_room_people_projection_stage(
                &config,
                &mut conn_a,
                &mut conn_b,
                &account_key_a,
                &account_key_b,
                &room_id,
            ),
        )
        .await?;
    }

    if scenario.should_run_stage(QaStage::RoomManagement) {
        run_stage(
            QaStage::RoomManagement,
            run_room_management_stage(
                &config,
                &mut conn_a,
                &mut conn_b,
                &account_key_a,
                &account_key_b,
            ),
        )
        .await?;
    }

    if !scenario.should_run_stage(QaStage::Timeline) {
        cleanup_after_full_flow(
            conn_a,
            conn_b,
            runtime_a,
            runtime_b,
            data_dir_a,
            account_key_a,
            account_key_b,
        )
        .await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }

    // -----------------------------------------------------------------------
    // --- Phase 5: Timeline subscribe, send, receive, edit, redact, paginate ---
    // -----------------------------------------------------------------------

    let (key_a, key_b, event1_id, event2_id) = run_stage(QaStage::Timeline, async {
        // A subscribes to the room timeline.
        let key_a = TimelineKey::room(account_key_a.clone(), room_id.clone());
        let subscribe_a_id = conn_a.next_request_id();
        conn_a
            .command(CoreCommand::Timeline(TimelineCommand::Subscribe {
                request_id: subscribe_a_id,
                key: key_a.clone(),
                initial_backfill: koushi_protocol::command::InitialBackfillPolicy::Disabled,
            }))
            .await
            .map_err(|e| format!("submit subscribe timeline A: {e}"))?;

        wait_for_initial_items(&mut conn_a, &key_a, subscribe_a_id, "subscribe timeline A").await?;
        println!("timeline_subscribed_a=ok");

        // A sends message 1 with a distinct client transaction id.
        let txn1 = "qa-phase5-txn-1".to_owned();
        let send1_id = conn_a.next_request_id();
        conn_a
            .command(CoreCommand::Timeline(TimelineCommand::SendText {
                request_id: send1_id,
                key: key_a.clone(),
                transaction_id: txn1.clone(),
                document: koushi_state::ComposerDocument::from_plain_text(
                    "Phase 5 QA message 1".to_owned(),
                ),
            }))
            .await
            .map_err(|e| format!("submit send1: {e}"))?;

        let send1_outcome = wait_for_send_flow_completion(
            &mut conn_a,
            send1_id,
            &key_a,
            &txn1,
            "Phase 5 QA message 1",
            "send flow msg1",
        )
        .await?;
        let path1 = if send1_outcome.sdk_transaction_id.is_some() {
            "local_echo"
        } else {
            "sent_event_row"
        };
        let event1_id = send1_outcome.event_id;
        println!("local_echo_msg1={path1}");
        println!("send_completed_msg1=ok");

        // A sends message 2.
        let txn2 = "qa-phase5-txn-2".to_owned();
        let send2_id = conn_a.next_request_id();
        conn_a
            .command(CoreCommand::Timeline(TimelineCommand::SendText {
                request_id: send2_id,
                key: key_a.clone(),
                transaction_id: txn2.clone(),
                document: koushi_state::ComposerDocument::from_plain_text(
                    "Phase 5 QA message 2".to_owned(),
                ),
            }))
            .await
            .map_err(|e| format!("submit send2: {e}"))?;

        let send2_outcome = wait_for_send_flow_completion(
            &mut conn_a,
            send2_id,
            &key_a,
            &txn2,
            "Phase 5 QA message 2",
            "send flow msg2",
        )
        .await?;
        let path2 = if send2_outcome.sdk_transaction_id.is_some() {
            "local_echo"
        } else {
            "sent_event_row"
        };
        let event2_id = send2_outcome.event_id;
        println!("local_echo_msg2={path2}");
        println!("send_completed_msg2=ok");

        // B subscribes and receives both messages (event-driven wait on diffs).
        let key_b = TimelineKey::room(account_key_b.clone(), room_id.clone());
        let subscribe_b_id = conn_b.next_request_id();
        conn_b
            .command(CoreCommand::Timeline(TimelineCommand::Subscribe {
                request_id: subscribe_b_id,
                key: key_b.clone(),
                initial_backfill: koushi_protocol::command::InitialBackfillPolicy::Disabled,
            }))
            .await
            .map_err(|e| format!("submit subscribe timeline B: {e}"))?;

        let b_initial =
            wait_for_initial_items(&mut conn_b, &key_b, subscribe_b_id, "subscribe timeline B")
                .await?;
        println!("timeline_subscribed_b=ok");

        // Paginate backward on B to ensure A's messages are loaded from server
        // history (required because the SDK's Live timeline only has what's in
        // the local event cache; a newly-joined room may not have prior msgs yet).
        // We fire the paginate and then use wait_for_item_bodies_with_paginate
        // which scans both the initial items, the pagination diffs, and live diffs.
        let paginate_b_id = conn_b.next_request_id();
        conn_b
            .command(CoreCommand::Timeline(TimelineCommand::Paginate {
                request_id: paginate_b_id,
                key: key_b.clone(),
                direction: PaginationDirection::Backward,
                event_count: 20,
            }))
            .await
            .map_err(|e| format!("B backfill paginate: {e}"))?;

        // Now consume events until we've seen all required bodies AND pagination
        // has settled (Idle or EndReached). This single loop handles both.
        wait_for_bodies_and_pagination_settle(
            &mut conn_b,
            &key_b,
            &b_initial,
            &["Phase 5 QA message 1", "Phase 5 QA message 2"],
            "B receives 2 messages from A",
        )
        .await?;
        println!("b_recv_msgs=ok");

        let nav_marker_id = conn_b.next_request_id();
        conn_b
            .command(CoreCommand::Timeline(TimelineCommand::SetFullyRead {
                request_id: nav_marker_id,
                key: key_b.clone(),
                event_id: event1_id.clone(),
            }))
            .await
            .map_err(|e| format!("submit navigation fully-read marker: {e}"))?;
        let observation = super::viewport_observation::fresh_viewport_observation_for_qa(
            &mut conn_b,
            &key_b,
            TimelineViewportObservation {
                settled_thread_reply_event_ids: Vec::new(),
                settled_thread_reply_generation: None,
                settled_thread_reply_actor_generation: None,
                display_window_revision: None,
                first_visible_event_id: Some(event1_id.clone()),
                last_visible_event_id: Some(event1_id.clone()),
                visible_gap_ids: Vec::new(),
                at_bottom: false,
                bottom_arrival: TimelineBottomArrival::User,
            },
        )
        .await?;
        let nav_viewport_id = conn_b.next_request_id();
        conn_b
            .command(CoreCommand::Timeline(TimelineCommand::ObserveViewport {
                request_id: nav_viewport_id,
                key: key_b.clone(),
                observation,
            }))
            .await
            .map_err(|e| format!("submit navigation viewport observation: {e}"))?;
        wait_for_timeline_navigation(
            &mut conn_b,
            &key_b,
            TimelineUnreadPosition::BelowViewport,
            1,
            1,
            "timeline navigation",
        )
        .await?;
        println!("timeline_nav=ok");

        // A edits message 1 — assert a Set diff reflecting the edit on original item identity.
        let edit1_id = conn_a.next_request_id();
        conn_a
            .command(CoreCommand::Timeline(TimelineCommand::EditText {
                request_id: edit1_id,
                key: key_a.clone(),
                event_id: event1_id.clone(),
                document: ComposerDocument::from_plain_text("Phase 5 QA message 1 EDITED"),
            }))
            .await
            .map_err(|e| format!("submit edit msg1: {e}"))?;

        wait_for_edit_diff(
            &mut conn_a,
            &key_a,
            edit1_id,
            &event1_id,
            "Phase 5 QA message 1 EDITED",
            "edit msg1",
        )
        .await?;
        wait_for_remote_edit_diff(
            &mut conn_b,
            &key_b,
            &event1_id,
            "Phase 5 QA message 1 EDITED",
            "B observes edit msg1",
        )
        .await?;
        println!("edit_msg1=ok");

        // A redacts message 2 — assert removal or redacted-state diff.
        let redact2_id = conn_a.next_request_id();
        conn_a
            .command(CoreCommand::Timeline(TimelineCommand::Redact {
                request_id: redact2_id,
                key: key_a.clone(),
                event_id: event2_id.clone(),
            }))
            .await
            .map_err(|e| format!("submit redact msg2: {e}"))?;

        wait_for_redact_diff(&mut conn_a, &key_a, redact2_id, "redact msg2").await?;
        wait_for_remote_redact_diff(&mut conn_b, &key_b, "B observes redact msg2").await?;
        println!("redact_msg2=ok");

        run_hide_redacted_stage(&mut conn_a, &key_a).await?;

        // A paginates backward with a small page size until EndReached.
        // Assert Paginating → EndReached and strictly increasing batch_ids per generation.
        let paginate_id = conn_a.next_request_id();
        conn_a
            .command(CoreCommand::Timeline(TimelineCommand::Paginate {
                request_id: paginate_id,
                key: key_a.clone(),
                direction: PaginationDirection::Backward,
                event_count: 5,
            }))
            .await
            .map_err(|e| format!("submit paginate: {e}"))?;

        let paginate_result = wait_for_paginate_end_reached(
            &mut conn_a,
            &key_a,
            paginate_id,
            "paginate to EndReached",
        )
        .await?;
        println!("paginate={paginate_result}");
        Ok((key_a, key_b, event1_id, event2_id))
    })
    .await?;

    if scenario.should_run_stage(QaStage::LiveSignals) {
        run_stage(
            QaStage::LiveSignals,
            run_live_signals_stage(
                &mut conn_a,
                &mut conn_b,
                &key_a,
                &key_b,
                &event1_id,
                &account_key_b.0,
                media_proxy.as_ref().expect("live signals uses media proxy"),
            ),
        )
        .await?;
    }

    if scenario.should_run_stage(QaStage::Activity) {
        run_stage(
            QaStage::Activity,
            run_activity_stage(&mut conn_a, &mut conn_b, &key_a, &key_b, &room_id),
        )
        .await?;
    }

    if scenario.should_run_stage(QaStage::Composer) {
        run_stage(
            QaStage::Composer,
            run_composer_stage(&mut conn_a, &key_a, &account_key_b.0),
        )
        .await?;
    }

    if scenario.should_run_stage(QaStage::Reply) {
        run_stage(QaStage::Reply, async {
            // -------------------------------------------------------------------
            // --- Phase 5b: True reply relation QA ---
            // -------------------------------------------------------------------

            let txn_b_reply = "qa-phase5-txn-b-reply".to_owned();
            let send_b_reply_id = conn_b.next_request_id();
            conn_b
                .command(CoreCommand::Timeline(TimelineCommand::SendReply {
                    request_id: send_b_reply_id,
                    key: key_b.clone(),
                    transaction_id: txn_b_reply.clone(),
                    in_reply_to_event_id: event1_id.clone(),
                    document: koushi_state::ComposerDocument::from_plain_text(
                        "Phase 5 QA reply from B".to_owned(),
                    ),
                }))
                .await
                .map_err(|e| format!("submit B reply: {e}"))?;

            let (_b_echo_txn, _b_reply_event_id) =
                wait_for_send_completed(&mut conn_b, send_b_reply_id, &key_b, "B reply completed")
                    .await?;
            println!("b_reply_sent=ok");

            let reply_item = wait_for_item_with_body(
                &mut conn_a,
                &key_a,
                "Phase 5 QA reply from B",
                "A receives reply from B",
            )
            .await?;
            if reply_item.in_reply_to_event_id != Some(event1_id.clone()) {
                return Err("reply relation mismatch".to_owned());
            }
            println!("reply=ok");

            let Some(reply_quote) = reply_item.reply_quote.as_ref() else {
                return Err("reply_quote failed: missing quote".to_owned());
            };
            if reply_quote.event_id != event1_id
                || reply_quote.state != ReplyQuoteState::Ready
                || reply_quote.body_preview.is_none()
            {
                return Err("reply_quote failed: quote was not ready".to_owned());
            }
            if !reply_quote.can_open
                || !reply_quote
                    .permalink
                    .as_deref()
                    .is_some_and(|permalink| permalink.starts_with("https://matrix.to/#/"))
            {
                return Err("reply_quote failed: quote is not Rust-openable".to_owned());
            }
            println!("reply_quote=ok");

            // #1981: while the original is a row of the live timeline on screen the
            // quote settles in place and never opens an anchored window. Move the
            // main pane to another room first so the jump measures the anchored
            // path the stage is about.
            let away_create_id = conn_a.next_request_id();
            conn_a
                .command(CoreCommand::Room(RoomCommand::CreateRoom {
                    request_id: away_create_id,
                    options: private_room_options("QA Away Room", false),
                }))
                .await
                .map_err(|e| format!("submit create away room: {e}"))?;
            let away_room_id =
                wait_for_room_created(&mut conn_a, away_create_id, "create away room").await?;
            wait_for_redact_edit_snapshot(&mut conn_a, "away room listed", |state| {
                state.rooms.iter().any(|room| room.room_id == away_room_id)
            })
            .await?;
            conn_a
                .select_room_and_wait(away_room_id.clone(), EVENT_TIMEOUT)
                .await
                .map_err(|e| format!("select away room: {e:?}"))?;

            // #1668/#1675: the anchored stages are about a jump whose window does
            // not reach the target, so pagination must. Since #2043 a jump into a
            // gap-free run of A's own room cache opens on that whole run, which
            // for history A synced live is the entire room: nothing would be left
            // to paginate. B therefore sends the newer history while A's sync is
            // stopped; A's resumed sync is limited and leaves a cache gap between
            // the older history and the present, as for a client that was away.
            // Core back-fills a gap of up to 128 events on resume, so the batch
            // is larger than that and the gap survives.
            // #1634: isolate the synthetic cache gap from background RoomEventCache
            // backfillers (open Activity unread resolution and automatic search
            // history crawling, which wakes after CRAWLER_STARTUP_DELAY in `--scenario=all`).
            let gap_isolation = prepare_anchored_gap_isolation(&mut conn_a).await?;
            let anchored_result: Result<(), String> = async {
                unsubscribe_timeline_for_qa(
                    &mut conn_a,
                    &key_a,
                    "anchored history: release A live timeline",
                )
                .await?;
                stop_sync_for_qa(&mut conn_a, "anchored history: stop A sync").await?;
                let seeded = seed_newer_history(&mut conn_b, &key_b, "backward").await?;
                let first_newest_event_id = seeded
                    .last()
                    .map(|message| message.event_id.clone())
                    .unwrap_or_default();
                start_sync_for_qa(&mut conn_a, "anchored history: restart A sync").await?;
                wait_for_redact_edit_snapshot(
                    &mut conn_a,
                    "anchored history: A synced the newest",
                    |state| {
                        state.rooms.iter().any(|room| {
                            room.room_id == room_id
                                && room
                                    .latest_event
                                    .as_ref()
                                    .is_some_and(|latest| latest.event_id == first_newest_event_id)
                        })
                    },
                )
                .await?;

                // #1675: a jump into the seeded history paginates backward until the
                // first seeded message, which its `/context` page does not hold.
                let backward_anchor = &seeded[BACKWARD_ANCHOR_INDEX];
                let backward_jump_id = conn_a.next_request_id();
                conn_a
                    .command(CoreCommand::App(AppCommand::NavigateToEvent {
                        request_id: backward_jump_id,
                        room_id: room_id.clone(),
                        event_id: backward_anchor.event_id.clone(),
                        source: EventNavigationSource::ReplyQuote,
                        missing_target_policy: EventNavigationMissingTargetPolicy::Fail,
                    }))
                    .await
                    .map_err(|e| format!("submit backward anchor jump: {e}"))?;
                wait_for_reply_quote_jump(
                    &mut conn_a,
                    &room_id,
                    &backward_anchor.event_id,
                    "backward anchor jump",
                )
                .await?;
                let backward_key = TimelineKey {
                    account_key: key_a.account_key.clone(),
                    kind: TimelineKind::Focused {
                        room_id: room_id.clone(),
                        event_id: backward_anchor.event_id.clone(),
                    },
                };
                let backward =
                    paginate_anchored_backward_to(&mut conn_a, &backward_key, &seeded[0].body)
                        .await?;
                println!(
                    "anchored_backward_accepted_pages={}",
                    backward.accepted_pages
                );
                println!(
                    "anchored_backward_prepended_rows={}",
                    backward.prepended_rows
                );
                println!(
                    "anchored_backward_target_page={}",
                    backward.target_origin_page
                );
                println!("anchored_backward_page_origin=backward_page_diff");
                println!("anchored_backward_pages={}", backward.attempts);
                println!("anchored_backward_history=ok");
                let close_backward_id = conn_a.next_request_id();
                conn_a
                    .command(CoreCommand::App(AppCommand::CloseFocusedContext {
                        request_id: close_backward_id,
                    }))
                    .await
                    .map_err(|e| format!("close backward anchor jump: {e}"))?;

                // Closing the backward view returned the main pane to the live room, where
                // the anchor is a live row again (#1981); leave it before jumping.
                conn_a
                    .select_room_and_wait(away_room_id.clone(), EVENT_TIMEOUT)
                    .await
                    .map_err(|e| format!("reselect away room: {e:?}"))?;

                // The backward pages back-filled the cache gap the forward view needs,
                // so a second batch recreates it, newer than everything seen so far.
                // `unsubscribe_timeline_for_qa` is idempotent even if `key_a` was not
                // re-subscribed during `CloseFocusedContext`.
                unsubscribe_timeline_for_qa(
                    &mut conn_a,
                    &key_a,
                    "anchored history: release A live timeline again",
                )
                .await?;
                stop_sync_for_qa(&mut conn_a, "anchored history: stop A sync again").await?;
                let seeded_forward = seed_newer_history(&mut conn_b, &key_b, "forward").await?;
                let newest_body = seeded_forward
                    .last()
                    .map(|message| message.body.clone())
                    .unwrap_or_default();
                let newest_event_id = seeded_forward
                    .last()
                    .map(|message| message.event_id.clone())
                    .unwrap_or_default();
                start_sync_for_qa(&mut conn_a, "anchored history: restart A sync again").await?;
                wait_for_redact_edit_snapshot(
                    &mut conn_a,
                    "anchored history: A synced the newest again",
                    |state| {
                        state.rooms.iter().any(|room| {
                            room.room_id == room_id
                                && room
                                    .latest_event
                                    .as_ref()
                                    .is_some_and(|latest| latest.event_id == newest_event_id)
                        })
                    },
                )
                .await?;
                // #1592: activating the quote opens the original through Rust-owned
                // focused-context navigation, not a React scroll.
                let jump_id = conn_a.next_request_id();
                conn_a
                    .command(CoreCommand::App(AppCommand::NavigateToEvent {
                        request_id: jump_id,
                        room_id: room_id.clone(),
                        event_id: event1_id.clone(),
                        source: EventNavigationSource::ReplyQuote,
                        missing_target_policy: EventNavigationMissingTargetPolicy::Fail,
                    }))
                    .await
                    .map_err(|e| format!("submit reply quote jump: {e}"))?;
                wait_for_reply_quote_jump(&mut conn_a, &room_id, &event1_id, "reply quote jump")
                    .await?;
                println!("reply_quote_jump=ok");

                let anchored_key = TimelineKey {
                    account_key: key_a.account_key.clone(),
                    kind: TimelineKind::Focused {
                        room_id: room_id.clone(),
                        event_id: event1_id.clone(),
                    },
                };
                let (pages, seen_tail) =
                    paginate_anchored_forward_to_live_end(&mut conn_a, &anchored_key, &newest_body)
                        .await?;
                println!("anchored_forward_pages={pages}");
                println!("anchored_forward_live_end=ok");
                // #1676: Core latches the live tail; a later live message keeps it.
                resubscribe_live_timeline(&mut conn_a, &key_a).await?;
                confirm_anchored_live_tail(
                    &mut conn_a,
                    &anchored_key,
                    &key_a,
                    &newest_event_id,
                    seen_tail,
                )
                .await?;
                println!("anchored_live_tail=ok");

                let close_focused_id = conn_a.next_request_id();
                conn_a
                    .command(CoreCommand::App(AppCommand::CloseFocusedContext {
                        request_id: close_focused_id,
                    }))
                    .await
                    .map_err(|e| format!("close reply quote jump: {e}"))?;

                // Later stages send on the live room timeline; closing the focused
                // view must leave it subscribed.
                resubscribe_live_timeline(&mut conn_a, &key_a).await?;
                Ok(())
            }
            .await;
            finish_anchored_gap_isolation(&mut conn_a, gap_isolation, anchored_result).await?;

            pin_event_with_retry(
                &mut conn_a,
                async |conn| {
                    let request_id = conn.next_request_id();
                    conn.command(CoreCommand::Room(RoomCommand::PinEvent {
                        request_id,
                        room_id: room_id.clone(),
                        event_id: event1_id.clone(),
                    }))
                    .await
                    .map_err(|e| format!("submit pin event: {e}"))?;
                    Ok(request_id)
                },
                "pin event completed",
            )
            .await?;
            println!("pin_event=ok");

            wait_for_pinned_state(
                &mut conn_a,
                &room_id,
                &event1_id,
                true,
                "pinned state after pin",
            )
            .await?;
            println!("pinned_state=ok");

            let unpin_id = conn_a.next_request_id();
            conn_a
                .command(CoreCommand::Room(RoomCommand::UnpinEvent {
                    request_id: unpin_id,
                    room_id: room_id.clone(),
                    event_id: event1_id.clone(),
                }))
                .await
                .map_err(|e| format!("submit unpin event: {e}"))?;
            wait_for_unpin_event_completed(&mut conn_a, unpin_id, "unpin event completed").await?;
            wait_for_pinned_state(
                &mut conn_a,
                &room_id,
                &event1_id,
                false,
                "pinned state after unpin",
            )
            .await?;
            println!("unpin_event=ok");
            Ok(())
        })
        .await?;
    }

    if scenario.should_run_stage(QaStage::Media) {
        run_stage(QaStage::Media, async {
            if scenario.should_run_stage(QaStage::Reply) {
                // The reply stage leaves both live timelines in the state of its
                // anchored history (A's sync cycled, 400 seeded events, focused
                // views opened and closed). The media stage observes the local
                // echo and the received item on those live timelines, so it runs
                // on freshly selected and freshly subscribed ones.
                conn_a
                    .select_room_and_wait(room_id.clone(), EVENT_TIMEOUT)
                    .await
                    .map_err(|e| format!("media isolation: select room: {e:?}"))?;
                unsubscribe_timeline_for_qa(&mut conn_a, &key_a, "media isolation: release A")
                    .await?;
                unsubscribe_timeline_for_qa(&mut conn_b, &key_b, "media isolation: release B")
                    .await?;
                resubscribe_live_timeline(&mut conn_a, &key_a).await?;
                resubscribe_live_timeline(&mut conn_b, &key_b).await?;
            }
            let proxy = media_proxy.as_ref().expect("media stage uses media proxy");
            run_media_stage(&mut conn_a, &mut conn_b, &key_a, &key_b, proxy).await?;
            let recovery_secret = bootstrap_recovery_secret_a.as_ref().ok_or_else(|| {
                "media gallery history recovery secret: primary recovery secret unavailable"
                    .to_owned()
            })?;
            super::scenario_media_gallery_history::run_media_gallery_history_stage(
                &config,
                recovery_secret,
                &mut conn_a,
                &key_a,
            )
            .await?;
            Ok(())
        })
        .await?;
    }

    if scenario.should_run_stage(QaStage::LinkPreview) {
        run_stage(
            QaStage::LinkPreview,
            run_link_preview_stage(&mut conn_a, &mut conn_b, &key_a, &key_b),
        )
        .await?;
    }

    let thread_summary_restore_expectation: Option<(String, String, String, u32)> = if scenario
        .should_run_stage(QaStage::Thread)
    {
        run_stage(QaStage::Thread, async {
            let mut thread_summary_restore_expectation: Option<(String, String, String, u32)> =
                None;
        // -------------------------------------------------------------------
        // --- Phase 5c: Thread timeline QA ---
        // -------------------------------------------------------------------

        // #2374: the room draws B's reply as its own row at its chronological
        // position, and Core shows a live appended row only to a renderer that
        // reported the room at the bottom (#1654). Both participants keep the
        // room resident at its live end, as the app does, and the thread roots
        // on a fresh latest message: the timeline stage's first message sits
        // behind the reply stage's seeded history, outside the bottom window
        // that shows the live reply.
        report_live_end_viewport_for_qa(&mut conn_a, &key_a, "A room at live end before thread")
            .await?;
        report_live_end_viewport_for_qa(&mut conn_b, &key_b, "B room at live end before thread")
            .await?;
        let thread_root_event_id = send_text_and_wait_event(
            &mut conn_a,
            &key_a,
            "qa-phase11-txn-a-thread-root",
            THREAD_ROOT_BODY,
            "A sends thread root",
        )
        .await?;
        let b_thread_root = wait_for_item_with_body(
            &mut conn_b,
            &key_b,
            THREAD_ROOT_BODY,
            "B receives thread root",
        )
        .await?;
        if !matches!(
            &b_thread_root.id,
            super::TimelineItemId::Event { event_id } if *event_id == thread_root_event_id
        ) {
            return Err("thread root identity mismatch on B".to_owned());
        }

        let thread_key_b = TimelineKey {
            account_key: account_key_b.clone(),
            kind: TimelineKind::Thread {
                room_id: room_id.clone(),
                root_event_id: thread_root_event_id.clone(),
            },
        };
        let subscribe_thread_b_id = conn_b.next_request_id();
        conn_b
            .command(CoreCommand::Timeline(TimelineCommand::Subscribe {
                request_id: subscribe_thread_b_id,
                key: thread_key_b.clone(),
                initial_backfill: koushi_protocol::command::InitialBackfillPolicy::Disabled,
            }))
            .await
            .map_err(|e| format!("submit subscribe thread B: {e}"))?;

        wait_for_initial_items(
            &mut conn_b,
            &thread_key_b,
            subscribe_thread_b_id,
            "subscribe thread B",
        )
        .await?;

        // #1238 diagnostic: A keeps the room subscribed, as a resident room is in the
        // app, so B's thread reply reaches A's room timeline as a live diff and the
        // delivery diagnostic can measure that boundary.
        let pre_thread_room_subscribe_id = conn_a.next_request_id();
        conn_a
            .command(CoreCommand::Timeline(TimelineCommand::Subscribe {
                request_id: pre_thread_room_subscribe_id,
                key: key_a.clone(),
                initial_backfill: koushi_protocol::command::InitialBackfillPolicy::Disabled,
            }))
            .await
            .map_err(|e| format!("submit pre-thread room subscribe A: {e}"))?;
        // #2413: A's send flow completed on its local echo and the HTTP response,
        // and the wait above synchronized only B. Follow A's room window until A's
        // own sync loop shows the synced root as the latest displayed row, so the
        // premise check and the receipt anchored on the root below see it.
        wait_for_thread_root_latest_row(
            &mut conn_a,
            &key_a,
            pre_thread_room_subscribe_id,
            &thread_root_event_id,
            TIMELINE_INITIAL_EVENT_TIMEOUT,
            EVENT_TIMEOUT,
        )
        .await?;
        // #1238: anchor A's own main-timeline read receipt before the remote thread
        // reply. With a client receipt anchored in the loaded timeline the SDK's room
        // counters are authoritative, and those are computed by
        // `RoomReadReceiptEventFilter`, which excludes thread replies and matches only
        // unthreaded/main receipts. A later badge rise can therefore only come from the
        // thread-cache decomposition, not from a thread-inclusive homeserver counter.
        send_main_timeline_read_receipt(
            &mut conn_a,
            &key_a,
            &thread_root_event_id,
            "A main read receipt before B thread reply",
        )
        .await?;
        let thread_badge_before =
            settle_room_badge_unread_count(&mut conn_a, &room_id, "room badge before B reply")
                .await?;
        print_room_badge_private_summary(&conn_a, &room_id, "before_thread_reply");

        let txn_b_thread_reply = "qa-phase11-txn-b-thread-reply".to_owned();
        let send_b_thread_reply_id = conn_b.next_request_id();
        conn_b
            .command(CoreCommand::Timeline(TimelineCommand::SendReply {
                request_id: send_b_thread_reply_id,
                key: thread_key_b.clone(),
                transaction_id: txn_b_thread_reply.clone(),
                in_reply_to_event_id: thread_root_event_id.clone(),
                document: koushi_state::ComposerDocument::from_plain_text(
                    THREAD_REPLY_BODY.to_owned(),
                ),
            }))
            .await
            .map_err(|e| format!("submit B thread reply: {e}"))?;

        // #1120: the sender's own thread pane already holds the readable root,
        // so every projection of the reply must carry a ready quote.
        let (thread_quote_lifecycle, thread_b_reply_event_id) = observe_reply_quote_lifecycle(
            &mut conn_b,
            &thread_key_b,
            send_b_thread_reply_id,
            THREAD_REPLY_BODY,
            &thread_root_event_id,
            "B thread reply quote lifecycle",
        )
        .await?;
        if let Some(violation) = thread_quote_lifecycle.lifecycle_violation() {
            return Err(format!("thread_reply_quote_lifecycle failed: {violation}"));
        }
        println!("thread_reply_quote_lifecycle=ok");

        let refresh_room_a_id = conn_a.next_request_id();
        conn_a
            .command(CoreCommand::Timeline(TimelineCommand::Subscribe {
                request_id: refresh_room_a_id,
                key: key_a.clone(),
                initial_backfill: koushi_protocol::command::InitialBackfillPolicy::Disabled,
            }))
            .await
            .map_err(|e| format!("submit refresh room timeline A: {e}"))?;

        let refreshed_room_items = wait_for_initial_items(
            &mut conn_a,
            &key_a,
            refresh_room_a_id,
            "refresh room timeline A after thread send",
        )
        .await?;
        // #1259: an unopened thread with a new remote reply must show the chip dot.
        let _chip_unread = wait_for_room_thread_summary_and_chip_unread(
            &mut conn_a,
            &key_a,
            &refreshed_room_items,
            THREAD_REPLY_BODY,
            &thread_b_reply_event_id,
            1,
            &thread_root_event_id,
            "wait for A room live thread summary",
            "chip dot after B thread reply",
            |conn_a| {
                println!("thread_projection_lifecycle=stable");
                println!("thread_summary=ok");

                // #1238 diagnostic (temporary): name the boundary where an unopened
                // thread's replies stop being delivered, rather than inferring it from a
                // room badge. Private-data-free: booleans and counts only.
                let delivery = conn_a.snapshot().thread_delivery;
                let tri = |value: Option<bool>| match value {
                    Some(true) => "yes",
                    Some(false) => "no",
                    None => "unknown",
                };
                println!(
                    "thread_delivery_detail capability={} subscribe={} subscribed={} cache_read={} unread={} notifications={} mentions={}",
                    tri(delivery.capability_advertised),
                    if delivery.subscribe_attempted {
                        "yes"
                    } else {
                        "no"
                    },
                    tri(delivery.subscribe_succeeded),
                    if delivery.thread_cache_read {
                        "yes"
                    } else {
                        "no"
                    },
                    delivery.thread_cache_unread,
                    delivery.thread_cache_notifications,
                    delivery.thread_cache_mentions,
                );
                println!("thread_delivery=recorded");
            },
        )
        .await?;
        println!("thread_chip_dot=ok");

        // #1238: the unopened thread's reply must also raise the room badge by exactly
        // one, so a room whose only unread activity is thread replies stops looking
        // fully read in the room list, the Home total, the Space rail and native
        // attention. `unread_count` itself stays main-only navigation state.
        let thread_badge_after_reply = wait_for_room_badge_unread_count(
            &mut conn_a,
            &room_id,
            "room badge after B thread reply",
            |badge| badge > thread_badge_before,
        )
        .await
        .map_err(|error| format!("thread_room_badge failed: {error}"))?;
        if thread_badge_after_reply != thread_badge_before + 1 {
            return Err(format!(
                "thread_room_badge failed: badge moved from {thread_badge_before} to \
                 {thread_badge_after_reply}, expected exactly one thread contribution"
            ));
        }
        print_room_badge_private_summary(&conn_a, &room_id, "after_thread_reply");
        println!("thread_room_badge=ok");

        // #1238: A now reads only the main timeline, while the thread is still
        // unopened and unsubscribed. A room-scoped receipt must never clear the
        // thread's unread, so the badge has to survive it. This deliberately sends no
        // extra reply: the thread stage's reply count feeds later scenario stages that
        // assert their own counts.
        send_main_timeline_read_receipt(
            &mut conn_a,
            &key_a,
            &thread_root_event_id,
            "A main read receipt after B thread reply",
        )
        .await?;
        let settled_badge = settle_room_badge_unread_count(
            &mut conn_a,
            &room_id,
            "room badge after main read receipt",
        )
        .await?;
        if settled_badge != thread_badge_before + 1 {
            return Err(format!(
                "thread_room_badge_main_read_kept failed: badge settled at {settled_badge}, \
                 expected the thread contribution to survive a main-timeline read"
            ));
        }
        print_room_badge_private_summary(&conn_a, &room_id, "after_main_read");
        println!("thread_room_badge_main_read_kept=ok");

        // In the focused thread lane the reader sees the end of the latest reply in
        // the room. Verify the receipt and the unread projection before opening a pane.
        if scenario == QaScenario::ThreadRoomRead {
            conn_a
                .select_room_and_wait(room_id.clone(), EVENT_TIMEOUT)
                .await
                .map_err(|_| "select room before observing the latest reply".to_owned())?;
            let observation = super::viewport_observation::fresh_viewport_observation_for_qa(
                &mut conn_a,
                &key_a,
                TimelineViewportObservation {
                    first_visible_event_id: Some(thread_b_reply_event_id.clone()),
                    last_visible_event_id: Some(thread_b_reply_event_id.clone()),
                    settled_thread_reply_event_ids: vec![thread_b_reply_event_id.clone()],
                    at_bottom: false,
                    ..Default::default()
                },
            )
            .await?;
            let request_id = conn_a.next_request_id();
            conn_a
                .command(CoreCommand::Timeline(TimelineCommand::ObserveViewport {
                    request_id,
                    key: key_a.clone(),
                    observation,
                }))
                .await
                .map_err(|_| "submit settled room reply observation".to_owned())?;
            wait_for_root_thread_unread(
                &mut conn_a,
                &key_a,
                &[],
                &thread_root_event_id,
                "chip dot after reading the reply in the room",
                |unread| unread == 0,
            )
            .await?;
            println!("thread_room_read=ok");
        }
        let thread_key_a = TimelineKey {
            account_key: account_key_a.clone(),
            kind: TimelineKind::Thread {
                room_id: room_id.clone(),
                root_event_id: thread_root_event_id.clone(),
            },
        };
        let subscribe_thread_a_id = conn_a.next_request_id();
        conn_a
            .command(CoreCommand::Timeline(TimelineCommand::Subscribe {
                request_id: subscribe_thread_a_id,
                key: thread_key_a.clone(),
                initial_backfill:
                    koushi_protocol::command::InitialBackfillPolicy::RequiredForExistingThread,
            }))
            .await
            .map_err(|e| format!("submit subscribe thread A: {e}"))?;

        let thread_initial_items = wait_for_initial_items(
            &mut conn_a,
            &thread_key_a,
            subscribe_thread_a_id,
            "subscribe thread A after thread send",
        )
        .await?;

        let thread_item = if thread_initial_items_need_paginate_backfill(
            &thread_initial_items,
            THREAD_REPLY_BODY,
        ) {
            wait_for_thread_reply_item(
                &mut conn_a,
                &thread_key_a,
                &thread_initial_items,
                THREAD_REPLY_BODY,
                "A receives thread reply from B",
            )
            .await?
        } else {
            find_timeline_item_with_body(&thread_initial_items, THREAD_REPLY_BODY)
                .expect("thread reply present after initial scan")
        };
        assert_thread_reply_relation(&thread_item, &thread_root_event_id)?;
        println!("thread_recv=ok");

        // #1259: reading the thread must clear the dot without waiting for new room
        // activity, so the room window is re-read until it settles.
        let reply_event_id = match &thread_item.id {
            super::TimelineItemId::Event { event_id } => event_id.clone(),
            _ => {
                return Err(
                    "thread_chip_dot failed: the thread reply carried no event id".to_owned(),
                );
            }
        };
        if scenario != QaScenario::ThreadRoomRead {
            let thread_read_id = conn_a.next_request_id();
            conn_a
                .command(CoreCommand::Timeline(TimelineCommand::SendReadReceipt {
                    request_id: thread_read_id,
                    key: thread_key_a.clone(),
                    event_id: reply_event_id,
                }))
                .await
                .map_err(|e| format!("submit threaded read receipt: {e}"))?;
            // An empty window: only a diff that actually carries the root can satisfy this,
            // so a stale window cannot make the clear assertion pass vacuously.
            wait_for_root_thread_unread(
                &mut conn_a,
                &key_a,
                &[],
                &thread_root_event_id,
                "chip dot after threaded read",
                |unread| unread == 0,
            )
            .await
            .map_err(|error| format!("thread_chip_dot failed: {error}"))?;
        }
        println!("thread_chip_dot_cleared=ok");

        // #1238: the threaded read must take the room badge back to its pre-reply
        // value, so the thread term is the only thing the reply added.
        wait_for_room_badge_unread_count(
            &mut conn_a,
            &room_id,
            "room badge after threaded read",
            |badge| badge == thread_badge_before,
        )
        .await
        .map_err(|error| format!("thread_room_badge_cleared failed: {error}"))?;
        print_room_badge_private_summary(&conn_a, &room_id, "after_threaded_read");
        println!("thread_room_badge_cleared=ok");

        if scenario.should_run_stage(QaStage::RedactEditConvergence) {
            const LIVE_THREAD_BODY: &str = "Phase 11 QA live thread reply B";
            const EDITED_LIVE_THREAD_BODY: &str = "Phase 11 QA live thread reply B edited";
            let live_send_id = conn_b.next_request_id();
            conn_b
                .command(CoreCommand::Timeline(TimelineCommand::SendReply {
                    request_id: live_send_id,
                    key: thread_key_b.clone(),
                    transaction_id: "qa-thread-summary-live-b".to_owned(),
                    in_reply_to_event_id: thread_root_event_id.clone(),
                    document: ComposerDocument::from_plain_text(LIVE_THREAD_BODY),
                }))
                .await
                .map_err(|e| format!("submit live thread-summary reply: {e}"))?;
            let (_, live_reply_event_id) = wait_for_send_completed(
                &mut conn_b,
                live_send_id,
                &thread_key_b,
                "live thread-summary reply completed",
            )
            .await?;
            wait_for_thread_panel_and_room_summary(
                &mut conn_a,
                &key_a,
                &refreshed_room_items,
                &thread_key_a,
                &thread_initial_items,
                LIVE_THREAD_BODY,
                &live_reply_event_id,
                2,
                &thread_root_event_id,
                "live thread summary",
            )
            .await?;

            let edit_live_id = conn_b.next_request_id();
            conn_b
                .command(CoreCommand::Timeline(TimelineCommand::EditText {
                    request_id: edit_live_id,
                    key: thread_key_b.clone(),
                    event_id: live_reply_event_id.clone(),
                    document: ComposerDocument::from_plain_text(EDITED_LIVE_THREAD_BODY),
                }))
                .await
                .map_err(|e| format!("submit live thread-summary edit: {e}"))?;
            wait_for_edit_diff(
                &mut conn_b,
                &thread_key_b,
                edit_live_id,
                &live_reply_event_id,
                EDITED_LIVE_THREAD_BODY,
                "live thread-summary edit",
            )
            .await?;
            wait_for_thread_panel_and_room_summary(
                &mut conn_a,
                &key_a,
                &refreshed_room_items,
                &thread_key_a,
                &thread_initial_items,
                EDITED_LIVE_THREAD_BODY,
                &live_reply_event_id,
                2,
                &thread_root_event_id,
                "edited live thread summary",
            )
            .await?;

            let redact_live_id = conn_b.next_request_id();
            conn_b
                .command(CoreCommand::Timeline(TimelineCommand::Redact {
                    request_id: redact_live_id,
                    key: thread_key_b.clone(),
                    event_id: live_reply_event_id,
                }))
                .await
                .map_err(|e| format!("submit live thread-summary redaction: {e}"))?;
            wait_for_redact_diff(
                &mut conn_b,
                &thread_key_b,
                redact_live_id,
                "live thread-summary redaction",
            )
            .await?;
            wait_for_thread_panel_and_room_summary(
                &mut conn_a,
                &key_a,
                &refreshed_room_items,
                &thread_key_a,
                &thread_initial_items,
                THREAD_REPLY_BODY,
                &thread_b_reply_event_id,
                1,
                &thread_root_event_id,
                "redacted live thread summary",
            )
            .await?;
            thread_summary_restore_expectation = Some((
                thread_root_event_id.clone(),
                thread_b_reply_event_id.clone(),
                THREAD_REPLY_BODY.to_owned(),
                1,
            ));
        }

        let thread_paginate_id = conn_a.next_request_id();
        conn_a
            .command(CoreCommand::Timeline(TimelineCommand::Paginate {
                request_id: thread_paginate_id,
                key: thread_key_a.clone(),
                direction: PaginationDirection::Backward,
                event_count: 5,
            }))
            .await
            .map_err(|e| format!("submit thread paginate: {e}"))?;

        let thread_paginate_result = wait_for_paginate_end_reached(
            &mut conn_a,
            &thread_key_a,
            thread_paginate_id,
            "thread paginate to EndReached",
        )
        .await?;
        println!("thread_paginate={thread_paginate_result}");

        let unsub_thread_a_id = conn_a.next_request_id();
        conn_a
            .command(CoreCommand::Timeline(TimelineCommand::Unsubscribe {
                request_id: unsub_thread_a_id,
                key: thread_key_a.clone(),
            }))
            .await
            .map_err(|e| format!("submit unsubscribe thread A: {e}"))?;

        let unsub_thread_b_id = conn_b.next_request_id();
        conn_b
            .command(CoreCommand::Timeline(TimelineCommand::Unsubscribe {
                request_id: unsub_thread_b_id,
                key: thread_key_b.clone(),
            }))
            .await
            .map_err(|e| format!("submit unsubscribe thread B: {e}"))?;

        // #1880: a search hit for a thread reply must open the Thread pane on
        // that reply's root through the same selection path the app uses.
        search_hit_opens_thread_pane(
            &mut conn_a,
            &account_key_a,
            &room_id,
            &thread_root_event_id,
            &thread_b_reply_event_id,
            THREAD_REPLY_BODY,
        )
        .await?;
        println!("thread_search_select=ok");
            Ok(thread_summary_restore_expectation)
            })
            .await?
    } else {
        None
    };

    if scenario.should_run_stage(QaStage::ScheduledSend) {
        run_stage(
            QaStage::ScheduledSend,
            run_scheduled_send_stage(&mut conn_a, &key_a, &room_id, &config.homeserver),
        )
        .await?;
    }

    if scenario.should_run_stage(QaStage::TimelineStress) {
        run_stage(
            QaStage::TimelineStress,
            run_timeline_stress_stage(
                &config,
                &mut conn_a,
                &mut conn_b,
                &account_key_a,
                &account_key_b,
            ),
        )
        .await?;
    }

    // Unsubscribe A and B to confirm no leaks.
    let unsub_a_id = conn_a.next_request_id();
    conn_a
        .command(CoreCommand::Timeline(TimelineCommand::Unsubscribe {
            request_id: unsub_a_id,
            key: key_a.clone(),
        }))
        .await
        .map_err(|e| format!("submit unsubscribe A: {e}"))?;

    let unsub_b_id = conn_b.next_request_id();
    conn_b
        .command(CoreCommand::Timeline(TimelineCommand::Unsubscribe {
            request_id: unsub_b_id,
            key: key_b.clone(),
        }))
        .await
        .map_err(|e| format!("submit unsubscribe B: {e}"))?;

    // Unsubscribe has no completion event (it just drops the timeline actor,
    // per the timeline spec). No blind sleep is needed: the next step that
    // depends on this connection — a re-subscribe awaiting InitialItems, or a
    // sync stop awaiting SyncStopped — is dispatched after these unsubscribes
    // on the same FIFO-ordered connection, so the actor is dropped first and
    // the following request-id-scoped wait provides the real synchronization.
    println!("timeline=ok");

    if scenario.should_run_stage(QaStage::RoomHistoryExport) {
        run_stage(
            QaStage::RoomHistoryExport,
            run_room_history_export_stage(&config, &mut conn_a, &account_key_a),
        )
        .await?;
    }

    if scenario.should_run_stage(QaStage::SendQueue) {
        let recovery_secret = bootstrap_recovery_secret_a
            .as_ref()
            .ok_or_else(|| "send_queue: primary recovery secret unavailable".to_owned())?;
        run_stage(
            QaStage::SendQueue,
            run_send_queue_stage(&config, recovery_secret),
        )
        .await?;
    }

    if !scenario.should_run_stage(QaStage::EditRedactSearch) {
        run_stage(
            QaStage::RestoreCleanup,
            cleanup_after_full_flow(
                conn_a,
                conn_b,
                runtime_a,
                runtime_b,
                data_dir_a,
                account_key_a,
                account_key_b,
            ),
        )
        .await?;
        return Ok(scenario_report(&config.server_kind, scenario));
    }

    // -----------------------------------------------------------------------
    // --- Phase 6: Search QA (CJK query, edit, redact) ---
    // -----------------------------------------------------------------------

    let (key_a_search, search_event_id) = run_stage(QaStage::EditRedactSearch, async {
        // Re-subscribe A's timeline for the search round-trip.
        let key_a_search = TimelineKey::room(account_key_a.clone(), room_id.clone());
        let subscribe_search_id = conn_a.next_request_id();
        conn_a
            .command(CoreCommand::Timeline(TimelineCommand::Subscribe {
                request_id: subscribe_search_id,
                key: key_a_search.clone(),
                initial_backfill: koushi_protocol::command::InitialBackfillPolicy::Disabled,
            }))
            .await
            .map_err(|e| format!("submit subscribe timeline A (search): {e}"))?;

        wait_for_initial_items(
            &mut conn_a,
            &key_a_search,
            subscribe_search_id,
            "subscribe timeline A search",
        )
        .await?;

        // Send a message with a CJK body that will be indexed.
        const SEARCH_BODY: &str = "検索対象メッセージ Phase6 QA";
        const SEARCH_QUERY: &str = "検索対象";
        const EDITED_BODY: &str = "Phase6 QA 編集済みメッセージ";
        const EDITED_QUERY: &str = "編集済み";

        let txn_search = "qa-phase6-search-txn".to_owned();
        let send_search_id = conn_a.next_request_id();
        conn_a
            .command(CoreCommand::Timeline(TimelineCommand::SendText {
                request_id: send_search_id,
                key: key_a_search.clone(),
                transaction_id: txn_search.clone(),
                document: koushi_state::ComposerDocument::from_plain_text(SEARCH_BODY.to_owned()),
            }))
            .await
            .map_err(|e| format!("submit search send: {e}"))?;

        let (_, search_event_id) = wait_for_send_completed(
            &mut conn_a,
            send_search_id,
            &key_a_search,
            "send search msg",
        )
        .await?;
        println!("search_msg_sent=ok");

        // Poll SearchCommand::Query until Results contains search_event_id.
        // The ngram index is fed by the SDK sync loop; wait up to 30s for indexing.
        poll_search_until_found(
            &mut conn_a,
            &account_key_a,
            SEARCH_QUERY,
            &search_event_id,
            &room_id,
            "search=ok (CJK query)",
        )
        .await?;
        println!("search=ok");

        // Edit the search message.
        let edit_search_id = conn_a.next_request_id();
        conn_a
            .command(CoreCommand::Timeline(TimelineCommand::EditText {
                request_id: edit_search_id,
                key: key_a_search.clone(),
                event_id: search_event_id.clone(),
                document: ComposerDocument::from_plain_text(EDITED_BODY),
            }))
            .await
            .map_err(|e| format!("submit edit search msg: {e}"))?;

        wait_for_edit_diff(
            &mut conn_a,
            &key_a_search,
            edit_search_id,
            &search_event_id,
            EDITED_BODY,
            "edit search msg diff",
        )
        .await?;
        if scenario.should_run_stage(QaStage::RedactEditConvergence) {
            wait_for_redact_edit_snapshot(&mut conn_a, "edited room latest", |snapshot| {
                snapshot.rooms.iter().any(|room| {
                    room.room_id == room_id
                        && room.latest_event.as_ref().is_some_and(|latest| {
                            latest.event_id == search_event_id
                                && !latest.is_redacted
                                && latest.preview.as_deref() == Some(EDITED_BODY)
                        })
                })
            })
            .await?;
        }

        // Poll until new text is found.
        poll_search_until_found(
            &mut conn_a,
            &account_key_a,
            EDITED_QUERY,
            &search_event_id,
            &room_id,
            "search_edit=ok (new text found)",
        )
        .await?;

        // Assert old text is no longer verifiable (document store canonical text
        // has changed; even if the ngram index still has the old token, the document
        // store will reject the candidate).
        poll_search_until_absent(
            &mut conn_a,
            &account_key_a,
            SEARCH_QUERY,
            &search_event_id,
            &room_id,
            "search_edit=ok (old text absent)",
        )
        .await?;

        println!("search_edit=ok");

        // Assert redacted msg2 text is absent (msg2 was redacted in Phase 5 above).
        poll_search_until_absent(
            &mut conn_a,
            &account_key_a,
            "Phase 5 QA message 2",
            &event2_id,
            &room_id,
            "search_redact=ok (redacted msg absent)",
        )
        .await?;
        println!("search_redact=ok");
        println!("edit_redact_search=ok");
        Ok((key_a_search, search_event_id))
    })
    .await?;

    if scenario.should_run_stage(QaStage::RedactEditConvergence) {
        run_stage(QaStage::RedactEditConvergence, async {
            let redact_latest_id = conn_a.next_request_id();
            conn_a
                .command(CoreCommand::Timeline(TimelineCommand::Redact {
                    request_id: redact_latest_id,
                    key: key_a_search.clone(),
                    event_id: search_event_id.clone(),
                }))
                .await
                .map_err(|e| format!("submit redact latest convergence msg: {e}"))?;
            wait_for_redact_diff(
                &mut conn_a,
                &key_a_search,
                redact_latest_id,
                "redact latest convergence msg",
            )
            .await?;

            let open_activity_id = conn_a.next_request_id();
            conn_a
                .command(CoreCommand::App(AppCommand::OpenActivity {
                    request_id: open_activity_id,
                }))
                .await
                .map_err(|e| format!("submit convergence Activity open: {e}"))?;
            wait_for_redact_edit_snapshot(&mut conn_a, "redact/edit convergence", |snapshot| {
                let room_latest_converged = snapshot.rooms.iter().any(|room| {
                    room.room_id == room_id
                        && room.latest_event.as_ref().is_some_and(|latest| {
                            latest.event_id != search_event_id && !latest.is_redacted
                        })
                });
                let activity_converged = matches!(
                    &snapshot.activity,
                    koushi_state::ActivityState::Open { recent, unread, .. }
                        if recent.rows.iter().chain(&unread.rows).all(|row| {
                            row.event_id.as_deref() != Some(search_event_id.as_str())
                        })
                );
                room_latest_converged && activity_converged
            })
            .await?;
            println!("redact_edit_convergence=ok");
            Ok(())
        })
        .await?;
    }

    if scenario.should_run_stage(QaStage::SearchCrawler) {
        run_stage(
            QaStage::SearchCrawler,
            run_search_crawler_stage(&mut conn_a, &account_key_a, &room_id),
        )
        .await?;
    }

    // Unsubscribe search timeline.
    let unsub_search_id = conn_a.next_request_id();
    conn_a
        .command(CoreCommand::Timeline(TimelineCommand::Unsubscribe {
            request_id: unsub_search_id,
            key: key_a_search.clone(),
        }))
        .await
        .map_err(|e| format!("submit unsubscribe search timeline: {e}"))?;

    // Unsubscribe has no completion event (it just drops the timeline actor).
    // The sync stop below is dispatched after it on the same FIFO-ordered
    // connection, so the actor is dropped before sync stop runs and
    // `wait_for_sync_stopped` (request-id-scoped) is the concrete wait.

    if scenario == QaScenario::All {
        let e2ee_stage_result = run_stage(
            QaStage::E2eeTrust,
            run_e2ee_trust_stage(
                &config,
                &mut conn_a,
                &account_key_a,
                Some((&mut conn_b, &account_key_b)),
            ),
        )
        .await;
        let (caller_a, caller_b) = retain_or_cleanup_e2ee_callers_after_stage(
            e2ee_stage_result,
            (
                QaOwnedRuntimeParticipant::from_logged_in(QaOwnedLoggedInRuntime {
                    runtime: runtime_a,
                    conn: conn_a,
                    account_key: account_key_a,
                }),
                QaOwnedRuntimeParticipant::from_logged_in(QaOwnedLoggedInRuntime {
                    runtime: runtime_b,
                    conn: conn_b,
                    account_key: account_key_b,
                }),
            ),
            cleanup_e2ee_callers_after_stage_failure,
        )
        .await?;
        let caller_a = caller_a.into_logged_in_runtime();
        let caller_b = caller_b.into_logged_in_runtime();
        runtime_a = caller_a.runtime;
        conn_a = caller_a.conn;
        account_key_a = caller_a.account_key;
        runtime_b = caller_b.runtime;
        conn_b = caller_b.conn;
        account_key_b = caller_b.account_key;
    }

    // -----------------------------------------------------------------------
    // --- Sync stop A + store-backed restore A + logout A ---
    // -----------------------------------------------------------------------
    run_stage(QaStage::RestoreCleanup, async {
        let sync_stop_id = conn_a.next_request_id();
        conn_a
            .command(CoreCommand::Sync(SyncCommand::Stop {
                request_id: sync_stop_id,
            }))
            .await
            .map_err(|e| format!("submit sync stop A: {e}"))?;

        wait_for_sync_stopped(&mut conn_a, sync_stop_id, "sync stop A").await?;
        println!("sync_a=stopped");

        drop(conn_a);
        runtime_a.shutdown().await;

        let runtime_a2 = start_qa_runtime(data_dir_a);
        let mut conn_a2 = runtime_a2.attach();

        let restore_a_id = conn_a2.next_request_id();
        conn_a2
            .command(CoreCommand::Account(AccountCommand::RestoreSession {
                request_id: restore_a_id,
                account_key: account_key_a.clone(),
            }))
            .await
            .map_err(|e| format!("submit restore A: {e}"))?;

        wait_for_session_restored(&mut conn_a2, restore_a_id, &account_key_a, "restore A").await?;
        wait_for_ready_snapshot(&mut conn_a2, "restored session A Ready").await?;

        if let Some((thread_root_event_id, latest_event_id, latest_body, reply_count)) =
            thread_summary_restore_expectation.as_ref()
        {
            let restored_room_key = TimelineKey::room(account_key_a.clone(), room_id.clone());
            let restored_subscribe_id = conn_a2.next_request_id();
            conn_a2
                .command(CoreCommand::Timeline(TimelineCommand::Subscribe {
                    request_id: restored_subscribe_id,
                    key: restored_room_key.clone(),
                    initial_backfill: koushi_protocol::command::InitialBackfillPolicy::Disabled,
                }))
                .await
                .map_err(|e| format!("submit restored thread-summary room: {e}"))?;
            let restored_items = wait_for_initial_items(
                &mut conn_a2,
                &restored_room_key,
                restored_subscribe_id,
                "restored thread-summary room",
            )
            .await?;
            let _ = wait_for_room_timeline_thread_summary(
                &mut conn_a2,
                &restored_room_key,
                &restored_items,
                latest_body,
                latest_event_id,
                *reply_count,
                thread_root_event_id,
                "restored thread summary",
            )
            .await?;
            println!("thread_summary_convergence=ok");
        }

        let logout_a_id = conn_a2.next_request_id();
        conn_a2
            .command(CoreCommand::Account(AccountCommand::Logout {
                request_id: logout_a_id,
            }))
            .await
            .map_err(|e| format!("submit logout A: {e}"))?;

        wait_for_logged_out(&mut conn_a2, logout_a_id, &account_key_a, "logout A").await?;

        // Explicit logout removes both the startup pointer and the keyed account
        // persistence, so an explicit restore must now fail as not-found.
        let restore_deleted_id = conn_a2.next_request_id();
        conn_a2
            .command(CoreCommand::Account(AccountCommand::RestoreSession {
                request_id: restore_deleted_id,
                account_key: account_key_a.clone(),
            }))
            .await
            .map_err(|e| format!("submit post-logout restore A: {e}"))?;

        let failure = wait_for_operation_failed_and_signed_out(
            &mut conn_a2,
            restore_deleted_id,
            "post-logout explicit restore A (must be not-found)",
        )
        .await?;
        if failure != CoreFailure::SessionNotFound {
            return Err(format!(
                "post-logout explicit restore A failed with unexpected kind: {failure:?}"
            ));
        }
        drop(conn_a2);
        runtime_a2.shutdown().await;
        // -----------------------------------------------------------------------
        // --- Logout B ---
        // -----------------------------------------------------------------------
        let logout_b_id = conn_b.next_request_id();
        conn_b
            .command(CoreCommand::Account(AccountCommand::Logout {
                request_id: logout_b_id,
            }))
            .await
            .map_err(|e| format!("submit logout B: {e}"))?;

        wait_for_logged_out(&mut conn_b, logout_b_id, &account_key_b, "logout B").await?;

        // Cleanup assertion: the QA users share one credential store, and B
        // logged in after A, so the last-session pointer pointed at B until B's
        // logout cleared it. After BOTH logouts, RestoreLastSession must yield
        // SessionNotFound (a NORMAL outcome — this is the startup path when no
        // account is stored).
        let restore_last_id = conn_b.next_request_id();
        conn_b
            .command(CoreCommand::Account(AccountCommand::RestoreLastSession {
                request_id: restore_last_id,
            }))
            .await
            .map_err(|e| format!("submit post-logout restore-last: {e}"))?;

        let failure = wait_for_operation_failed_and_signed_out(
            &mut conn_b,
            restore_last_id,
            "post-logout restore-last (must be not-found)",
        )
        .await?;
        if failure != CoreFailure::SessionNotFound {
            return Err(format!(
                "post-logout restore-last failed with unexpected kind: {failure:?}"
            ));
        }
        drop(conn_b);
        runtime_b.shutdown().await;

        println!("restore_cleanup=ok");
        Ok(())
    })
    .await?;
    Ok(scenario_report(&config.server_kind, scenario))
}
