use std::time::Duration;

use super::{
    AGGREGATE_STAGE_TIMEOUT, DEVICE_A, EVENT_TIMEOUT, EXTENDED_STAGE_TIMEOUT, LOGIN_EVENT_TIMEOUT,
    QaCoverage, QaScenario, QaStage, SEND_QUEUE_EVENT_TIMEOUT, TIMELINE_STRESS_STAGE_TIMEOUT,
    final_tokens_for_scenario, implemented_final_tokens, parse_env_flag, scenario_preflight_error,
    scenario_report, stages_for_scenario,
};

#[test]
fn history_window_is_a_focused_scenario_with_required_oracles() {
    let scenario = QaScenario::from_env_value("history_key_recovery_window").unwrap();
    assert_eq!(scenario, QaScenario::HistoryKeyRecoveryWindow);
    assert_eq!(
        stages_for_scenario(scenario),
        vec![QaStage::Safety, QaStage::HistoryKeyRecoveryWindow]
    );
    assert!(!QaScenario::All.should_run_stage(QaStage::HistoryKeyRecoveryWindow));
    assert!(!scenario.should_run_stage(QaStage::LoginSync));
    assert_eq!(
        final_tokens_for_scenario(scenario),
        vec![
            "safety=ok",
            "history_window_deferred=ok",
            "history_window_29_days=ok",
            "history_window_30_days_expired=ok",
            "history_recovery_offline_pending=ok",
            "history_recovery_startup_admin_retry=ok",
            "history_recovery_restart_cooldown=ok",
            "history_recovery_join_without_invite=ok",
            "history_recovery_31_members_admin=ok",
            "history_recovery_force_all=ok",
            "history_recovery_after_window_expiry=ok",
            "history_recovery_visibility_guard=ok",
            "history_recovery_membership_guard=ok",
            "history_recovery_blocked_device_guard=ok",
            "history_recovery_crash_replay=ok",
            "history_recovery_policy_race_guard=ok",
            "history_window_cleanup=ok",
            "history_key_recovery_window=ok",
        ]
    );
}

#[test]
fn parses_all_scenarios_from_env_value_including_directory() {
    assert_eq!(QaScenario::from_env_value("all").unwrap(), QaScenario::All);
    assert_eq!(
        QaScenario::from_env_value("safety").unwrap(),
        QaScenario::Safety
    );
    assert_eq!(
        QaScenario::from_env_value("login_sync").unwrap(),
        QaScenario::LoginSync
    );
    assert_eq!(
        QaScenario::from_env_value("session_status").unwrap(),
        QaScenario::SessionStatus
    );
    assert_eq!(
        QaScenario::from_env_value("room_space").unwrap(),
        QaScenario::RoomSpace
    );
    assert_eq!(
        QaScenario::from_env_value("directory").unwrap(),
        QaScenario::Directory
    );
    assert_eq!(
        QaScenario::from_env_value("room_management").unwrap(),
        QaScenario::RoomManagement
    );
    assert_eq!(
        QaScenario::from_env_value("invites_dm").unwrap(),
        QaScenario::InvitesDm
    );
    assert_eq!(
        QaScenario::from_env_value("timeline").unwrap(),
        QaScenario::Timeline
    );
    assert_eq!(
        QaScenario::from_env_value("timeline_reconnect").unwrap(),
        QaScenario::TimelineReconnect
    );
    assert_eq!(
        QaScenario::from_env_value("activity").unwrap(),
        QaScenario::Activity
    );
    assert_eq!(
        QaScenario::from_env_value("credential_health").unwrap(),
        QaScenario::CredentialHealth
    );
    assert_eq!(
        QaScenario::from_env_value("native_attention").unwrap(),
        QaScenario::NativeAttention
    );
    assert_eq!(
        QaScenario::from_env_value("reply").unwrap(),
        QaScenario::Reply
    );
    assert_eq!(
        QaScenario::from_env_value("composer").unwrap(),
        QaScenario::Composer
    );
    assert_eq!(
        QaScenario::from_env_value("media").unwrap(),
        QaScenario::Media
    );
    assert_eq!(
        QaScenario::from_env_value("live_signals").unwrap(),
        QaScenario::LiveSignals
    );
    assert_eq!(
        QaScenario::from_env_value("thread").unwrap(),
        QaScenario::Thread
    );
    assert_eq!(
        QaScenario::from_env_value("edit_redact_search").unwrap(),
        QaScenario::EditRedactSearch
    );
    assert_eq!(
        QaScenario::from_env_value("search_crawler").unwrap(),
        QaScenario::SearchCrawler
    );
    assert_eq!(
        QaScenario::from_env_value("room_history_export").unwrap(),
        QaScenario::RoomHistoryExport
    );
    assert_eq!(
        QaScenario::from_env_value("scheduled_send").unwrap(),
        QaScenario::ScheduledSend
    );
    assert_eq!(
        QaScenario::from_env_value("restore_cleanup").unwrap(),
        QaScenario::RestoreCleanup
    );
    assert_eq!(
        QaScenario::from_env_value("send_queue").unwrap(),
        QaScenario::SendQueue
    );
    assert_eq!(
        QaScenario::from_env_value("e2ee_trust").unwrap(),
        QaScenario::E2eeTrust
    );
    assert_eq!(
        QaScenario::from_env_value("link_preview").unwrap(),
        QaScenario::LinkPreview
    );
    assert_eq!(
        QaScenario::from_env_value("timeline_stress").unwrap(),
        QaScenario::TimelineStress
    );
    assert_eq!(
        QaScenario::from_env_value("read_state_convergence").unwrap(),
        QaScenario::ReadStateConvergence
    );
    assert_eq!(
        QaScenario::from_env_value("hidden_state_acl").unwrap(),
        QaScenario::HiddenStateAcl
    );
    assert_eq!(
        QaScenario::from_env_value("thread_late_joiner").unwrap(),
        QaScenario::ThreadLateJoiner
    );
    assert_eq!(
        QaScenario::from_env_value("thread_receipt_fresh_session").unwrap(),
        QaScenario::ThreadReceiptFreshSession
    );
    assert_eq!(
        QaScenario::from_env_value("mcp_message_actions").unwrap(),
        QaScenario::McpMessageActions
    );
    assert_eq!(
        QaScenario::from_env_value("saved_messages").unwrap(),
        QaScenario::SavedMessages
    );
    assert_eq!(
        QaScenario::from_env_value("polls").unwrap(),
        QaScenario::Polls
    );
    assert_eq!(
        QaScenario::from_env_value("gif_picker").unwrap(),
        QaScenario::GifPicker
    );
}

#[test]
fn rejects_unknown_scenario_names() {
    let error = QaScenario::from_env_value("unknown").unwrap_err();

    assert!(error.contains("KOUSHI_QA_SCENARIO"));
    assert!(error.contains("unknown"));
}

#[test]
fn redact_edit_convergence_is_registered_with_private_safe_final_token() {
    let scenario = QaScenario::from_env_value("redact_edit_convergence")
        .expect("redact/edit convergence scenario should be accepted");
    assert!(scenario.suppress_matrix_identifiers());
    assert_eq!(
        stages_for_scenario(scenario),
        [
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
            QaStage::Thread,
            QaStage::EditRedactSearch,
            QaStage::RedactEditConvergence,
        ]
    );
    assert_eq!(
        final_tokens_for_scenario(scenario),
        [
            "safety=ok",
            "login_sync=ok",
            "room_space=ok",
            "timeline=ok",
            "timeline_nav=ok",
            "hide_redacted=ok",
            "thread_reply_quote_lifecycle=ok",
            "thread_projection_lifecycle=stable",
            "thread_summary=ok",
            "thread_recv=ok",
            "thread_delivery=recorded",
            "thread_chip_dot=ok",
            "thread_chip_dot_cleared=ok",
            "thread_room_badge=ok",
            "thread_room_badge_cleared=ok",
            "thread_room_badge_main_read_kept=ok",
            "thread_paginate=end_reached",
            "thread_search_select=ok",
            "edit_redact_search=ok",
            "redact_edit_convergence=ok",
            "thread_summary_convergence=ok",
            "restore_cleanup=ok",
        ]
    );
    let report = scenario_report("local", scenario);
    assert!(report.contains("redact_edit_convergence=ok"));
    assert!(report.contains("thread_summary_convergence=ok"));
    assert!(!report.contains('@'));
    assert!(!report.contains('!'));
    assert!(!report.contains('$'));
}

#[test]
fn read_state_convergence_is_registered_with_private_safe_final_token() {
    let scenario = QaScenario::ReadStateConvergence;
    assert_eq!(
        stages_for_scenario(scenario),
        [QaStage::Safety, QaStage::ReadStateConvergence]
    );
    assert_eq!(
        final_tokens_for_scenario(scenario),
        ["safety=ok", "read_state_convergence=ok"]
    );
    let report = scenario_report("local", scenario);
    assert!(report.contains("read_state_convergence=ok"));
    assert!(!report.contains('@'));
    assert!(!report.contains('!'));
    assert!(!report.contains('$'));
}

#[test]
fn hidden_state_acl_is_registered_with_private_safe_final_token() {
    let scenario = QaScenario::HiddenStateAcl;
    assert_eq!(
        stages_for_scenario(scenario),
        [QaStage::Safety, QaStage::HiddenStateAcl]
    );
    assert_eq!(
        final_tokens_for_scenario(scenario),
        ["safety=ok", "hidden_state_acl=ok"]
    );
    assert!(!QaScenario::All.should_run_stage(QaStage::HiddenStateAcl));
    let report = scenario_report("local", scenario);
    assert!(report.contains("hidden_state_acl=ok"));
    assert!(!report.contains('@'));
    assert!(!report.contains('!'));
    assert!(!report.contains('$'));
}

#[test]
fn search_indexing_policy_is_registered_with_private_safe_final_tokens() {
    let scenario = QaScenario::from_env_value("search_indexing_policy").unwrap();
    assert_eq!(scenario, QaScenario::SearchIndexingPolicy);
    assert_eq!(
        stages_for_scenario(scenario),
        [QaStage::Safety, QaStage::SearchIndexingPolicy]
    );
    assert_eq!(
        final_tokens_for_scenario(scenario),
        [
            "safety=ok",
            "indexing_policy_crawl=ok",
            "indexing_policy_live=ok",
            "indexing_policy_timeline=ok",
            "indexing_policy_restart=ok",
            "indexing_policy_reenable=ok",
            "search_indexing_policy=ok"
        ]
    );
    assert!(!QaScenario::All.should_run_stage(QaStage::SearchIndexingPolicy));
    let report = scenario_report("local", scenario);
    assert!(!report.contains('@'));
    assert!(!report.contains('!'));
    assert!(!report.contains('$'));
}

#[test]
fn search_crawler_catchup_is_registered_with_private_safe_final_tokens() {
    let scenario = QaScenario::from_env_value("search_crawler_catchup").unwrap();
    assert_eq!(scenario, QaScenario::SearchCrawlerCatchup);
    assert_eq!(
        stages_for_scenario(scenario),
        [QaStage::Safety, QaStage::SearchCrawlerCatchup]
    );
    assert_eq!(
        final_tokens_for_scenario(scenario),
        [
            "safety=ok",
            "crawl_catchup_live=ok",
            "crawl_catchup_restart=ok",
            "search_crawler_catchup=ok"
        ]
    );
    assert!(!QaScenario::All.should_run_stage(QaStage::SearchCrawlerCatchup));
    let report = scenario_report("local", scenario);
    assert!(!report.contains('@'));
    assert!(!report.contains('!'));
    assert!(!report.contains('$'));
}

#[test]
fn thread_receipt_fresh_session_is_registered_with_private_safe_final_tokens() {
    let scenario = QaScenario::ThreadReceiptFreshSession;
    assert_eq!(
        stages_for_scenario(scenario),
        [QaStage::Safety, QaStage::ThreadReceiptFreshSession]
    );
    assert_eq!(
        final_tokens_for_scenario(scenario),
        [
            "safety=ok",
            "thread_receipt_fresh_unthreaded=ok",
            "thread_receipt_fresh_clash=ok",
            "thread_receipt_fresh_read=ok",
            "thread_receipt_fresh_restart=ok",
            "thread_receipt_fresh_session=ok"
        ]
    );
    assert!(!QaScenario::All.should_run_stage(QaStage::ThreadReceiptFreshSession));
    let report = scenario_report("local", scenario);
    assert!(!report.contains('@'));
    assert!(!report.contains('!'));
    assert!(!report.contains('$'));
}

#[test]
fn thread_late_joiner_is_registered_with_private_safe_final_tokens() {
    let scenario = QaScenario::ThreadLateJoiner;
    assert_eq!(
        stages_for_scenario(scenario),
        [QaStage::Safety, QaStage::ThreadLateJoiner]
    );
    assert_eq!(
        final_tokens_for_scenario(scenario),
        [
            "safety=ok",
            "thread_late_joiner_room_reply=ok",
            "thread_late_joiner_thread_panel=ok",
            "thread_late_joiner_withheld_open_settled=ok",
            "thread_late_joiner_withheld_retry_close=ok",
            "thread_late_joiner=ok"
        ]
    );
    let report = scenario_report("local", scenario);
    assert!(report.contains("thread_late_joiner=ok"));
    assert!(!report.contains('@'));
    assert!(!report.contains('!'));
    assert!(!report.contains('$'));
}

#[test]
fn mcp_message_actions_is_registered_with_private_safe_final_token() {
    let scenario = QaScenario::McpMessageActions;
    assert_eq!(
        stages_for_scenario(scenario),
        [QaStage::Safety, QaStage::McpMessageActions]
    );
    assert_eq!(
        final_tokens_for_scenario(scenario),
        [
            "safety=ok",
            "mcp_thread_pane_other_room=ok",
            "mcp_thread_pane_opened=ok",
            "mcp_message_actions=ok",
        ]
    );
    assert!(!QaScenario::All.should_run_stage(QaStage::McpMessageActions));
    let report = scenario_report("local", scenario);
    assert!(report.contains("mcp_message_actions=ok"));
    assert!(!report.contains('@'));
    assert!(!report.contains('!'));
    assert!(!report.contains('$'));
}

#[test]
fn supported_scenarios_are_allowed_by_preflight() {
    for scenario in [
        QaScenario::Safety,
        QaScenario::LoginSync,
        QaScenario::SessionStatus,
        QaScenario::CredentialHealth,
        QaScenario::NativeAttention,
        QaScenario::RoomSpace,
        QaScenario::Directory,
        QaScenario::RoomManagement,
        QaScenario::InvitesDm,
        QaScenario::Timeline,
        QaScenario::TimelineReconnect,
        QaScenario::TimelineStress,
        QaScenario::Reply,
        QaScenario::Composer,
        QaScenario::Media,
        QaScenario::LiveSignals,
        QaScenario::Thread,
        QaScenario::EditRedactSearch,
        QaScenario::SearchCrawler,
        QaScenario::ScheduledSend,
        QaScenario::SendQueue,
        QaScenario::RestoreCleanup,
        QaScenario::E2eeTrust,
        QaScenario::LinkPreview,
        QaScenario::ReadStateConvergence,
        QaScenario::HiddenStateAcl,
    ] {
        scenario_preflight_error(scenario).unwrap();
    }
}

#[test]
fn session_status_scenario_runs_after_login_and_reports_only_safe_tokens() {
    assert_eq!(
        stages_for_scenario(QaScenario::SessionStatus),
        [QaStage::Safety, QaStage::LoginSync, QaStage::SessionStatus]
    );
    let report = scenario_report("local", QaScenario::SessionStatus);
    assert!(report.contains("session_status_checking=ok"));
    assert!(report.contains("session_status_ready=ok"));
    assert!(report.contains("session_status_device=ok"));
    assert!(report.contains("session_status=ok"));
    assert!(!report.contains('@'));
    assert!(!report.contains("http"));
    assert!(!report.contains(DEVICE_A));
}

#[test]
fn thread_is_allowed_by_preflight() {
    scenario_preflight_error(QaScenario::Thread).unwrap();
}

#[test]
fn all_core_qa_scenarios_suppress_matrix_identifiers() {
    for scenario in [
        QaScenario::All,
        QaScenario::Safety,
        QaScenario::LoginSync,
        QaScenario::SessionStatus,
        QaScenario::CredentialHealth,
        QaScenario::NativeAttention,
        QaScenario::E2eeTrust,
        QaScenario::InvitesDm,
        QaScenario::RoomSpace,
        QaScenario::Directory,
        QaScenario::RoomManagement,
        QaScenario::Timeline,
        QaScenario::TimelineReconnect,
        QaScenario::TimelineStress,
        QaScenario::Activity,
        QaScenario::Composer,
        QaScenario::Reply,
        QaScenario::Media,
        QaScenario::LiveSignals,
        QaScenario::Thread,
        QaScenario::EditRedactSearch,
        QaScenario::SearchCrawler,
        QaScenario::RoomHistoryExport,
        QaScenario::ScheduledSend,
        QaScenario::SendQueue,
        QaScenario::RestoreCleanup,
        QaScenario::LinkPreview,
        QaScenario::ReadStateConvergence,
        QaScenario::HiddenStateAcl,
    ] {
        assert!(
            scenario.suppress_matrix_identifiers(),
            "{scenario:?} should keep core QA stdout private-data-free"
        );
    }
}

#[test]
fn staged_scenarios_stop_after_their_requested_stage() {
    assert!(QaScenario::Safety.should_run_stage(QaStage::Safety));
    assert!(!QaScenario::Safety.should_run_stage(QaStage::LoginSync));

    assert!(QaScenario::LoginSync.should_run_stage(QaStage::Safety));
    assert!(QaScenario::LoginSync.should_run_stage(QaStage::LoginSync));
    assert!(!QaScenario::LoginSync.should_run_stage(QaStage::RoomSpace));
    assert!(!QaScenario::LoginSync.should_run_stage(QaStage::InvitesDm));

    assert!(QaScenario::InvitesDm.should_run_stage(QaStage::LoginSync));
    assert!(QaScenario::InvitesDm.should_run_stage(QaStage::InvitesDm));
    assert!(!QaScenario::InvitesDm.should_run_stage(QaStage::RoomSpace));

    assert!(QaScenario::RoomSpace.should_run_stage(QaStage::LoginSync));
    assert!(QaScenario::RoomSpace.should_run_stage(QaStage::RoomSpace));
    assert!(!QaScenario::RoomSpace.should_run_stage(QaStage::InvitesDm));
    assert!(!QaScenario::RoomSpace.should_run_stage(QaStage::E2eeTrust));
    assert!(!QaScenario::RoomSpace.should_run_stage(QaStage::Timeline));

    assert!(QaScenario::Timeline.should_run_stage(QaStage::LoginSync));
    assert!(QaScenario::Timeline.should_run_stage(QaStage::RoomSpace));
    assert!(QaScenario::Timeline.should_run_stage(QaStage::Timeline));
    assert!(!QaScenario::Timeline.should_run_stage(QaStage::E2eeTrust));
    assert!(!QaScenario::Timeline.should_run_stage(QaStage::Activity));
    assert!(!QaScenario::Timeline.should_run_stage(QaStage::Reply));
    assert!(!QaScenario::Timeline.should_run_stage(QaStage::EditRedactSearch));

    assert!(QaScenario::TimelineReconnect.should_run_stage(QaStage::Safety));
    assert!(QaScenario::TimelineReconnect.should_run_stage(QaStage::TimelineReconnect));
    assert!(!QaScenario::TimelineReconnect.should_run_stage(QaStage::LoginSync));
    assert!(!QaScenario::TimelineReconnect.should_run_stage(QaStage::Timeline));
    assert!(!QaScenario::TimelineReconnect.should_run_stage(QaStage::SendQueue));

    assert!(QaScenario::TimelineStress.should_run_stage(QaStage::LoginSync));
    assert!(QaScenario::TimelineStress.should_run_stage(QaStage::RoomSpace));
    assert!(QaScenario::TimelineStress.should_run_stage(QaStage::Timeline));
    assert!(QaScenario::TimelineStress.should_run_stage(QaStage::TimelineStress));
    assert!(!QaScenario::TimelineStress.should_run_stage(QaStage::Activity));
    assert!(!QaScenario::TimelineStress.should_run_stage(QaStage::EditRedactSearch));

    assert!(QaScenario::Activity.should_run_stage(QaStage::LoginSync));
    assert!(QaScenario::Activity.should_run_stage(QaStage::RoomSpace));
    assert!(QaScenario::Activity.should_run_stage(QaStage::Timeline));
    assert!(QaScenario::Activity.should_run_stage(QaStage::Activity));
    assert!(QaScenario::Activity.suppress_matrix_identifiers());
    assert!(!QaScenario::Activity.should_run_stage(QaStage::Composer));
    assert!(!QaScenario::Activity.should_run_stage(QaStage::Reply));

    assert!(QaScenario::CredentialHealth.should_run_stage(QaStage::Safety));
    assert!(QaScenario::CredentialHealth.should_run_stage(QaStage::LoginSync));
    assert!(QaScenario::CredentialHealth.should_run_stage(QaStage::CredentialHealth));
    assert!(!QaScenario::CredentialHealth.should_run_stage(QaStage::RoomSpace));
    assert!(QaScenario::CredentialHealth.suppress_matrix_identifiers());

    assert!(QaScenario::NativeAttention.should_run_stage(QaStage::Safety));
    assert!(QaScenario::NativeAttention.should_run_stage(QaStage::LoginSync));
    assert!(QaScenario::NativeAttention.should_run_stage(QaStage::NativeAttention));
    assert!(!QaScenario::NativeAttention.should_run_stage(QaStage::RoomSpace));
    assert!(QaScenario::NativeAttention.suppress_matrix_identifiers());

    assert!(QaScenario::Reply.should_run_stage(QaStage::LoginSync));
    assert!(QaScenario::Reply.should_run_stage(QaStage::RoomSpace));
    assert!(QaScenario::Reply.should_run_stage(QaStage::Timeline));
    assert!(QaScenario::Reply.should_run_stage(QaStage::Reply));
    assert!(!QaScenario::Reply.should_run_stage(QaStage::EditRedactSearch));

    assert!(QaScenario::Media.should_run_stage(QaStage::Safety));
    assert!(QaScenario::Media.should_run_stage(QaStage::LoginSync));
    assert!(QaScenario::Media.should_run_stage(QaStage::RoomSpace));
    assert!(QaScenario::Media.should_run_stage(QaStage::Timeline));
    assert!(QaScenario::Media.should_run_stage(QaStage::Media));
    assert!(!QaScenario::Media.should_run_stage(QaStage::LiveSignals));
    assert!(!QaScenario::Media.should_run_stage(QaStage::Thread));
    assert!(!QaScenario::Media.should_run_stage(QaStage::EditRedactSearch));

    assert!(QaScenario::LiveSignals.should_run_stage(QaStage::Safety));
    assert!(QaScenario::LiveSignals.should_run_stage(QaStage::LoginSync));
    assert!(QaScenario::LiveSignals.should_run_stage(QaStage::RoomSpace));
    assert!(QaScenario::LiveSignals.should_run_stage(QaStage::Timeline));
    assert!(QaScenario::LiveSignals.should_run_stage(QaStage::LiveSignals));
    assert!(!QaScenario::LiveSignals.should_run_stage(QaStage::Media));
    assert!(!QaScenario::LiveSignals.should_run_stage(QaStage::Thread));
    assert!(!QaScenario::LiveSignals.should_run_stage(QaStage::EditRedactSearch));

    assert!(QaScenario::Thread.should_run_stage(QaStage::Safety));
    assert!(QaScenario::Thread.should_run_stage(QaStage::LoginSync));
    assert!(QaScenario::Thread.should_run_stage(QaStage::RoomSpace));
    assert!(QaScenario::Thread.should_run_stage(QaStage::Timeline));
    assert!(QaScenario::Thread.should_run_stage(QaStage::Reply));
    assert!(QaScenario::Thread.should_run_stage(QaStage::Thread));
    assert!(!QaScenario::Thread.should_run_stage(QaStage::Media));
    assert!(!QaScenario::Thread.should_run_stage(QaStage::EditRedactSearch));

    assert!(QaScenario::Directory.should_run_stage(QaStage::Safety));
    assert!(QaScenario::Directory.should_run_stage(QaStage::LoginSync));
    assert!(QaScenario::Directory.should_run_stage(QaStage::Directory));
    assert!(!QaScenario::Directory.should_run_stage(QaStage::Timeline));
    assert!(!QaScenario::Directory.should_run_stage(QaStage::Reply));

    assert!(QaScenario::RoomManagement.should_run_stage(QaStage::Safety));
    assert!(QaScenario::RoomManagement.should_run_stage(QaStage::LoginSync));
    assert!(QaScenario::RoomManagement.should_run_stage(QaStage::RoomSpace));
    assert!(QaScenario::RoomManagement.should_run_stage(QaStage::RoomManagement));
    assert!(!QaScenario::RoomManagement.should_run_stage(QaStage::Timeline));
    assert!(!QaScenario::RoomManagement.should_run_stage(QaStage::Reply));

    assert!(QaScenario::LinkPreview.should_run_stage(QaStage::Safety));
    assert!(QaScenario::LinkPreview.should_run_stage(QaStage::LoginSync));
    assert!(QaScenario::LinkPreview.should_run_stage(QaStage::RoomSpace));
    assert!(QaScenario::LinkPreview.should_run_stage(QaStage::Timeline));
    assert!(QaScenario::LinkPreview.should_run_stage(QaStage::Composer));
    assert!(QaScenario::LinkPreview.should_run_stage(QaStage::LinkPreview));
    assert!(!QaScenario::LinkPreview.should_run_stage(QaStage::Reply));
    assert!(QaScenario::LinkPreview.suppress_matrix_identifiers());

    assert!(QaScenario::All.should_run_stage(QaStage::Safety));
    assert!(QaScenario::All.should_run_stage(QaStage::LoginSync));
    assert!(QaScenario::All.should_run_stage(QaStage::E2eeTrust));
    assert!(QaScenario::All.should_run_stage(QaStage::InvitesDm));
    assert!(QaScenario::All.should_run_stage(QaStage::RoomSpace));
    assert!(QaScenario::All.should_run_stage(QaStage::Directory));
    assert!(QaScenario::All.should_run_stage(QaStage::RoomManagement));
    assert!(QaScenario::All.should_run_stage(QaStage::Timeline));
    assert!(!QaScenario::All.should_run_stage(QaStage::TimelineReconnect));
    assert!(!QaScenario::All.should_run_stage(QaStage::TimelineStress));
    assert!(QaScenario::All.should_run_stage(QaStage::Activity));
    assert!(QaScenario::All.should_run_stage(QaStage::CredentialHealth));
    assert!(QaScenario::All.should_run_stage(QaStage::Reply));
    assert!(QaScenario::All.should_run_stage(QaStage::Media));
    assert!(QaScenario::All.should_run_stage(QaStage::LiveSignals));
    assert!(QaScenario::All.should_run_stage(QaStage::Thread));
    assert!(QaScenario::All.should_run_stage(QaStage::EditRedactSearch));
    assert!(QaScenario::All.should_run_stage(QaStage::ScheduledSend));
    assert!(QaScenario::All.should_run_stage(QaStage::SendQueue));
    assert!(QaScenario::All.should_run_stage(QaStage::RestoreCleanup));
    assert!(QaScenario::All.should_run_stage(QaStage::LinkPreview));
}

#[test]
fn implemented_final_tokens_include_thread() {
    assert_eq!(
        &implemented_final_tokens()[..],
        &[
            "safety=ok",
            "login_sync=ok",
            "session_status_checking=ok",
            "session_status_ready=ok",
            "session_status_device=ok",
            "session_status=ok",
            "credential_health=ok",
            "fail_closed=ok",
            "notification_candidate=ok",
            "badge_state=ok",
            "suppress_focus=ok",
            "clear_badge=ok",
            "invite_recv=ok",
            "invite_accept=ok",
            "invite_decline=ok",
            "member_list=ok",
            "dm_start=ok",
            "dm_space_scope=ok",
            "room_space=ok",
            "directory_query=ok",
            "directory_join=ok",
            "room_settings=ok",
            "moderation=ok",
            "permission_guard=ok",
            "space_access_create_membership=ok",
            "space_access_target_without_permission=ok",
            "space_access_history=ok",
            "space_access_history_values=ok",
            "space_access_second_client=ok",
            "space_access_restricted_restore=ok",
            "space_access_two_parent=ok",
            "space_access=ok",
            "space_topic=ok",
            "space_add_existing=ok",
            "space_leave_children=ok",
            "timeline=ok",
            "timeline_nav=ok",
            "hide_redacted=ok",
            "activity_recent=ok",
            "activity_unread=ok",
            "activity_resolution=ok",
            "activity_markread=ok",
            "mention_send=ok",
            "markdown_send=ok",
            "slash_command=ok",
            "ime_guard=ok",
            "reply=ok",
            "reply_quote=ok",
            "anchored_backward_history=ok",
            "anchored_forward_live_end=ok",
            "anchored_live_tail=ok",
            "pin_event=ok",
            "pinned_state=ok",
            "unpin_event=ok",
            "thread_reply_quote_lifecycle=ok",
            "thread_projection_lifecycle=stable",
            "thread_summary=ok",
            "thread_recv=ok",
            "thread_delivery=recorded",
            "thread_chip_dot=ok",
            "thread_chip_dot_cleared=ok",
            "thread_room_badge=ok",
            "thread_room_badge_cleared=ok",
            "thread_room_badge_main_read_kept=ok",
            "thread_paginate=end_reached",
            "thread_search_select=ok",
            "send_media=ok",
            "media_caption=ok",
            "image_compress=ok",
            "upload_staging=ok",
            "media_gallery=ok",
            "recv_media=ok",
            "media_caption_edit=ok",
            "media_gallery_history_window_excludes_media=ok",
            "media_gallery_history_reached_start=ok",
            "media_gallery_history_download=ok",
            "media_gallery_history=ok",
            "read_receipt=ok",
            "fully_read=ok",
            "typing=ok",
            "presence=ok",
            "live_signals=ok",
            "edit_redact_search=ok",
            "crawl_backfill=ok",
            "crawl_no_media_bytes=ok",
            "crawl_throttle=ok",
            "crawl_failure=ok",
            "history_export_full=ok",
            "history_export_period=ok",
            "history_export_period_fallback=ok",
            "history_export_utd_counted=ok",
            "history_export_cancel=ok",
            "history_export_space=ok",
            "history_export_attachments=ok",
            "history_export_resume=ok",
            "room_history_export=ok",
            "scheduled_capability=matches_server",
            "scheduled_create=ok",
            "scheduled_reschedule=ok",
            "scheduled_cancel=ok",
            "scheduled_fire=ok",
            "scheduled_thread_reply=ok",
            "send_fail=ok",
            "resend=ok",
            "cancel_send=ok",
            "fifo=ok",
            "unsent_restart=ok",
            "display_projection_reset_fallbacks=0",
            "joined_room_restore=ok",
            "e2ee_second_device_decrypt=ok",
            "e2ee_multi_user_multi_device_decrypt=ok",
            "e2ee_unverified_peer_send_nonblocking=ok",
            "e2ee_blocked_device_withheld=ok",
            "e2ee_trust=ok",
            "restore_cleanup=ok",
            "link_preview_global=ok",
            "link_preview_room=ok",
            "link_preview_e2ee_default=ok",
            "link_preview_hide=ok",
            "notification_delivery_file_credential_store=ok",
            "notification_delivery_unfocused=ok",
            "notification_delivery_channel_off=ok",
            "notification_delivery_dwell=ok",
            "notification_delivery_request=ok",
            "notification_delivery_body=ok",
            "notification_delivery_read_cancels=ok",
            "notification_delivery_rearm=ok",
            "notification_delivery_min_interval=ok",
            "notification_delivery_watched_room=ok",
            "notification_delivery_watched_space=ok",
            "notification_delivery_secret_hygiene=ok",
            "notification_delivery_secret_binding=ok",
            "notification_delivery_prefix=ok",
            "notification_delivery_prefix_no_consent=ok",
            "notification_delivery_prefix_option_off=ok",
            "notification_delivery_prefix_no_text=ok",
            "notification_delivery_prefix_consent_cleared=ok",
            "notification_delivery_prefix_endpoint_cleared=ok",
            "notification_delivery_prefix_hygiene=ok",
            "notification_delivery_serverchan_configured=ok",
            "notification_delivery_serverchan_sendkey_drops_consent=ok",
            "notification_delivery_serverchan_request=ok",
            "notification_delivery_serverchan_no_text=ok",
            "notification_delivery_serverchan_secret_hygiene=ok",
            "notification_delivery=ok",
        ][..]
    );
}

#[test]
fn parse_env_flag_accepts_only_explicit_boolean_values() {
    for (value, expected) in [
        ("1", true),
        ("true", true),
        ("TRUE", true),
        ("0", false),
        ("false", false),
        ("FALSE", false),
        ("", false),
    ] {
        assert_eq!(parse_env_flag("QA_FLAG", value), Ok(expected));
    }

    assert!(parse_env_flag("QA_FLAG", "yes").is_err());
}

#[test]
fn final_tokens_follow_the_requested_scenario_including_composer() {
    assert_eq!(final_tokens_for_scenario(QaScenario::Safety), ["safety=ok"]);
    assert_eq!(
        final_tokens_for_scenario(QaScenario::LoginSync),
        ["safety=ok", "login_sync=ok", "restore_cleanup=ok"]
    );
    assert_eq!(
        final_tokens_for_scenario(QaScenario::Composer),
        [
            "safety=ok",
            "login_sync=ok",
            "room_space=ok",
            "timeline=ok",
            "timeline_nav=ok",
            "hide_redacted=ok",
            "mention_send=ok",
            "markdown_send=ok",
            "slash_command=ok",
            "ime_guard=ok",
            "restore_cleanup=ok",
        ]
    );
    assert_eq!(
        final_tokens_for_scenario(QaScenario::RoomSpace),
        [
            "safety=ok",
            "login_sync=ok",
            "room_space=ok",
            "restore_cleanup=ok"
        ]
    );
    assert_eq!(
        final_tokens_for_scenario(QaScenario::InvitesDm),
        [
            "safety=ok",
            "login_sync=ok",
            "invite_recv=ok",
            "invite_accept=ok",
            "invite_decline=ok",
            "member_list=ok",
            "dm_start=ok",
            "dm_space_scope=ok",
            "restore_cleanup=ok",
        ]
    );
    assert_eq!(
        final_tokens_for_scenario(QaScenario::Timeline),
        [
            "safety=ok",
            "login_sync=ok",
            "room_space=ok",
            "timeline=ok",
            "timeline_nav=ok",
            "hide_redacted=ok",
            "restore_cleanup=ok",
        ]
    );
    assert_eq!(
        final_tokens_for_scenario(QaScenario::TimelineReconnect),
        [
            "safety=ok",
            "timeline_reconnect_recv_after_reconnect=ok",
            "live_catchup_checkpoint=ok",
            "live_catchup_gap_repaired=ok",
            "timeline_reconnect=ok",
        ]
    );
    assert_eq!(
        final_tokens_for_scenario(QaScenario::TimelineStress),
        [
            "safety=ok",
            "login_sync=ok",
            "room_space=ok",
            "timeline=ok",
            "timeline_nav=ok",
            "hide_redacted=ok",
            "timeline_stress=ok",
            "stress_no_blank=ok",
            "stress_space_scope=ok",
            "restore_cleanup=ok",
        ]
    );
    assert_eq!(
        final_tokens_for_scenario(QaScenario::Activity),
        [
            "safety=ok",
            "login_sync=ok",
            "room_space=ok",
            "timeline=ok",
            "timeline_nav=ok",
            "hide_redacted=ok",
            "activity_recent=ok",
            "activity_unread=ok",
            "activity_resolution=ok",
            "activity_markread=ok",
            "restore_cleanup=ok",
        ]
    );
    assert_eq!(
        final_tokens_for_scenario(QaScenario::CredentialHealth),
        [
            "safety=ok",
            "login_sync=ok",
            "credential_health=ok",
            "fail_closed=ok",
            "restore_cleanup=ok",
        ]
    );
    assert_eq!(
        final_tokens_for_scenario(QaScenario::NativeAttention),
        [
            "safety=ok",
            "login_sync=ok",
            "notification_candidate=ok",
            "badge_state=ok",
            "suppress_focus=ok",
            "clear_badge=ok",
            "restore_cleanup=ok",
        ]
    );
    assert_eq!(
        final_tokens_for_scenario(QaScenario::Directory),
        [
            "safety=ok",
            "login_sync=ok",
            "directory_query=ok",
            "directory_join=ok",
            "restore_cleanup=ok",
        ]
    );
    assert_eq!(
        final_tokens_for_scenario(QaScenario::Reply),
        [
            "safety=ok",
            "login_sync=ok",
            "room_space=ok",
            "timeline=ok",
            "timeline_nav=ok",
            "hide_redacted=ok",
            "mention_send=ok",
            "markdown_send=ok",
            "slash_command=ok",
            "ime_guard=ok",
            "reply=ok",
            "reply_quote=ok",
            "anchored_backward_history=ok",
            "anchored_forward_live_end=ok",
            "anchored_live_tail=ok",
            "pin_event=ok",
            "pinned_state=ok",
            "unpin_event=ok",
            "restore_cleanup=ok",
        ]
    );
    assert_eq!(
        final_tokens_for_scenario(QaScenario::Media),
        [
            "safety=ok",
            "login_sync=ok",
            "room_space=ok",
            "timeline=ok",
            "timeline_nav=ok",
            "hide_redacted=ok",
            "send_media=ok",
            "media_caption=ok",
            "image_compress=ok",
            "upload_staging=ok",
            "media_gallery=ok",
            "recv_media=ok",
            "media_caption_edit=ok",
            "media_gallery_history_window_excludes_media=ok",
            "media_gallery_history_reached_start=ok",
            "media_gallery_history_download=ok",
            "media_gallery_history=ok",
            "restore_cleanup=ok",
        ]
    );
    assert_eq!(
        final_tokens_for_scenario(QaScenario::LiveSignals),
        [
            "safety=ok",
            "login_sync=ok",
            "room_space=ok",
            "timeline=ok",
            "timeline_nav=ok",
            "hide_redacted=ok",
            "read_receipt=ok",
            "fully_read=ok",
            "typing=ok",
            "presence=ok",
            "live_signals=ok",
            "restore_cleanup=ok",
        ]
    );
    assert_eq!(
        final_tokens_for_scenario(QaScenario::Thread),
        [
            "safety=ok",
            "login_sync=ok",
            "room_space=ok",
            "timeline=ok",
            "timeline_nav=ok",
            "hide_redacted=ok",
            "reply=ok",
            "reply_quote=ok",
            "anchored_backward_history=ok",
            "anchored_forward_live_end=ok",
            "anchored_live_tail=ok",
            "pin_event=ok",
            "pinned_state=ok",
            "unpin_event=ok",
            "thread_reply_quote_lifecycle=ok",
            "thread_projection_lifecycle=stable",
            "thread_summary=ok",
            "thread_recv=ok",
            "thread_delivery=recorded",
            "thread_chip_dot=ok",
            "thread_chip_dot_cleared=ok",
            "thread_room_badge=ok",
            "thread_room_badge_cleared=ok",
            "thread_room_badge_main_read_kept=ok",
            "thread_paginate=end_reached",
            "thread_search_select=ok",
            "restore_cleanup=ok",
        ]
    );
    assert_eq!(
        final_tokens_for_scenario(QaScenario::EditRedactSearch),
        [
            "safety=ok",
            "login_sync=ok",
            "room_space=ok",
            "timeline=ok",
            "timeline_nav=ok",
            "hide_redacted=ok",
            "edit_redact_search=ok",
            "restore_cleanup=ok",
        ]
    );
    assert_eq!(
        final_tokens_for_scenario(QaScenario::SearchCrawler),
        [
            "safety=ok",
            "login_sync=ok",
            "room_space=ok",
            "timeline=ok",
            "timeline_nav=ok",
            "hide_redacted=ok",
            "edit_redact_search=ok",
            "crawl_backfill=ok",
            "crawl_no_media_bytes=ok",
            "crawl_throttle=ok",
            "crawl_failure=ok",
            "restore_cleanup=ok",
        ]
    );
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
    assert_eq!(
        final_tokens_for_scenario(QaScenario::All),
        implemented_final_tokens()
    );
    assert_eq!(
        final_tokens_for_scenario(QaScenario::E2eeTrust),
        [
            "safety=ok",
            "login_sync=ok",
            "joined_room_restore=ok",
            "e2ee_second_device_decrypt=ok",
            "e2ee_multi_user_multi_device_decrypt=ok",
            "e2ee_unverified_peer_send_nonblocking=ok",
            "e2ee_blocked_device_withheld=ok",
            "e2ee_trust=ok",
            "restore_cleanup=ok",
        ]
    );
}

#[test]
fn implemented_final_tokens_include_safety() {
    assert_eq!(
        &implemented_final_tokens()[..],
        &[
            "safety=ok",
            "login_sync=ok",
            "session_status_checking=ok",
            "session_status_ready=ok",
            "session_status_device=ok",
            "session_status=ok",
            "credential_health=ok",
            "fail_closed=ok",
            "notification_candidate=ok",
            "badge_state=ok",
            "suppress_focus=ok",
            "clear_badge=ok",
            "invite_recv=ok",
            "invite_accept=ok",
            "invite_decline=ok",
            "member_list=ok",
            "dm_start=ok",
            "dm_space_scope=ok",
            "room_space=ok",
            "directory_query=ok",
            "directory_join=ok",
            "room_settings=ok",
            "moderation=ok",
            "permission_guard=ok",
            "space_access_create_membership=ok",
            "space_access_target_without_permission=ok",
            "space_access_history=ok",
            "space_access_history_values=ok",
            "space_access_second_client=ok",
            "space_access_restricted_restore=ok",
            "space_access_two_parent=ok",
            "space_access=ok",
            "space_topic=ok",
            "space_add_existing=ok",
            "space_leave_children=ok",
            "timeline=ok",
            "timeline_nav=ok",
            "hide_redacted=ok",
            "activity_recent=ok",
            "activity_unread=ok",
            "activity_resolution=ok",
            "activity_markread=ok",
            "mention_send=ok",
            "markdown_send=ok",
            "slash_command=ok",
            "ime_guard=ok",
            "reply=ok",
            "reply_quote=ok",
            "anchored_backward_history=ok",
            "anchored_forward_live_end=ok",
            "anchored_live_tail=ok",
            "pin_event=ok",
            "pinned_state=ok",
            "unpin_event=ok",
            "thread_reply_quote_lifecycle=ok",
            "thread_projection_lifecycle=stable",
            "thread_summary=ok",
            "thread_recv=ok",
            "thread_delivery=recorded",
            "thread_chip_dot=ok",
            "thread_chip_dot_cleared=ok",
            "thread_room_badge=ok",
            "thread_room_badge_cleared=ok",
            "thread_room_badge_main_read_kept=ok",
            "thread_paginate=end_reached",
            "thread_search_select=ok",
            "send_media=ok",
            "media_caption=ok",
            "image_compress=ok",
            "upload_staging=ok",
            "media_gallery=ok",
            "recv_media=ok",
            "media_caption_edit=ok",
            "media_gallery_history_window_excludes_media=ok",
            "media_gallery_history_reached_start=ok",
            "media_gallery_history_download=ok",
            "media_gallery_history=ok",
            "read_receipt=ok",
            "fully_read=ok",
            "typing=ok",
            "presence=ok",
            "live_signals=ok",
            "edit_redact_search=ok",
            "crawl_backfill=ok",
            "crawl_no_media_bytes=ok",
            "crawl_throttle=ok",
            "crawl_failure=ok",
            "history_export_full=ok",
            "history_export_period=ok",
            "history_export_period_fallback=ok",
            "history_export_utd_counted=ok",
            "history_export_cancel=ok",
            "history_export_space=ok",
            "history_export_attachments=ok",
            "history_export_resume=ok",
            "room_history_export=ok",
            "scheduled_capability=matches_server",
            "scheduled_create=ok",
            "scheduled_reschedule=ok",
            "scheduled_cancel=ok",
            "scheduled_fire=ok",
            "scheduled_thread_reply=ok",
            "send_fail=ok",
            "resend=ok",
            "cancel_send=ok",
            "fifo=ok",
            "unsent_restart=ok",
            "display_projection_reset_fallbacks=0",
            "joined_room_restore=ok",
            "e2ee_second_device_decrypt=ok",
            "e2ee_multi_user_multi_device_decrypt=ok",
            "e2ee_unverified_peer_send_nonblocking=ok",
            "e2ee_blocked_device_withheld=ok",
            "e2ee_trust=ok",
            "restore_cleanup=ok",
            "link_preview_global=ok",
            "link_preview_room=ok",
            "link_preview_e2ee_default=ok",
            "link_preview_hide=ok",
            "notification_delivery_file_credential_store=ok",
            "notification_delivery_unfocused=ok",
            "notification_delivery_channel_off=ok",
            "notification_delivery_dwell=ok",
            "notification_delivery_request=ok",
            "notification_delivery_body=ok",
            "notification_delivery_read_cancels=ok",
            "notification_delivery_rearm=ok",
            "notification_delivery_min_interval=ok",
            "notification_delivery_watched_room=ok",
            "notification_delivery_watched_space=ok",
            "notification_delivery_secret_hygiene=ok",
            "notification_delivery_secret_binding=ok",
            "notification_delivery_prefix=ok",
            "notification_delivery_prefix_no_consent=ok",
            "notification_delivery_prefix_option_off=ok",
            "notification_delivery_prefix_no_text=ok",
            "notification_delivery_prefix_consent_cleared=ok",
            "notification_delivery_prefix_endpoint_cleared=ok",
            "notification_delivery_prefix_hygiene=ok",
            "notification_delivery_serverchan_configured=ok",
            "notification_delivery_serverchan_sendkey_drops_consent=ok",
            "notification_delivery_serverchan_request=ok",
            "notification_delivery_serverchan_no_text=ok",
            "notification_delivery_serverchan_secret_hygiene=ok",
            "notification_delivery=ok",
        ][..]
    );
}

#[test]
fn room_history_export_is_registered_with_private_safe_tokens() {
    assert_eq!(
        stages_for_scenario(QaScenario::RoomHistoryExport),
        [
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
            QaStage::RoomHistoryExport,
        ]
    );
    let tokens = final_tokens_for_scenario(QaScenario::RoomHistoryExport);
    for token in [
        "history_export_full=ok",
        "history_export_period=ok",
        "history_export_period_fallback=ok",
        "history_export_utd_counted=ok",
        "history_export_cancel=ok",
        "history_export_space=ok",
        "history_export_attachments=ok",
        "history_export_resume=ok",
        "room_history_export=ok",
        "restore_cleanup=ok",
    ] {
        assert!(tokens.contains(&token), "{token}");
    }
    assert!(QaScenario::All.should_run_stage(QaStage::RoomHistoryExport));
    assert!(!QaScenario::RoomHistoryExport.should_run_stage(QaStage::EditRedactSearch));
}

// #2245: `QaScenario::coverage` drives the headless local QA runner's fixed-SDK
// skip and its `--core` admission guards. These two sets are the behaviour the
// runner hand-maintained (the skip chain in `runForServer` and one `if` per
// guarded name in `run`) before the classification lived in the registry, so
// deriving them may not change which stage runs for any accepted name. Moving a
// scenario between the classes changes QA behaviour: update this test, the JS pin
// in `scripts/check-headless-qa-lanes.test.mjs` (which compares the same two sets
// against every registered name), and `docs/agents/qa-lanes.md` together.
//
// `registry_tests.rs` may not `include_str!` Rust sources (the test structure
// guard rejects that), so the names are spelled out here and the *registered*
// set is checked by the JS pin.
#[test]
fn coverage_pins_the_runner_sdk_skip_and_core_guards() {
    let core_only = [
        "timeline_stress",
        "history_key_recovery_window",
        "scroll_back_cached_history",
        "inactive_room_history",
        "notification_delivery",
        "avatar_demand",
        "account_notifications",
        "user_verification",
        "saved_messages",
        "image_packs",
        "polls",
        "gif_picker",
        "search_indexing_policy",
    ];
    // Scenario names that require `--core` but still run the fixed SDK suite.
    let requiring_core = [
        "redact_edit_convergence",
        "search_crawler_catchup",
        "read_state_convergence",
        "hidden_state_acl",
        "thread_late_joiner",
        "thread_receipt_fresh_session",
        "mcp_message_actions",
        "cached_read_before_first_sync",
    ];
    for name in core_only {
        let scenario = QaScenario::from_env_value(name).unwrap();
        assert_eq!(scenario.coverage(), QaCoverage::CoreOnly, "{name}");
        // Skipping the fixed SDK suite without the Core stage would leave the
        // name with no coverage at all, so `CoreOnly` implies `--core`.
        assert!(
            scenario.coverage().requires_core(),
            "{name} requires --core"
        );
    }
    for name in requiring_core {
        let scenario = QaScenario::from_env_value(name).unwrap();
        assert_eq!(
            scenario.coverage(),
            QaCoverage::SdkSuiteRequiringCore,
            "{name}"
        );
        assert!(!scenario.coverage().skips_fixed_sdk_suite(), "{name}");
    }
    // The two classifications recorded as decisions in docs/agents/qa-lanes.md:
    // both keep running the fixed SDK suite and stay admitted without `--core`.
    for name in ["safety", "e2ee_login_store", "timeline", "all"] {
        let scenario = QaScenario::from_env_value(name).unwrap();
        assert_eq!(scenario.coverage(), QaCoverage::SdkSuite, "{name}");
        assert!(!scenario.coverage().skips_fixed_sdk_suite(), "{name}");
        assert!(!scenario.coverage().requires_core(), "{name}");
    }
}

#[test]
fn thread_room_read_final_tokens_include_thread_room_read_and_badge_cleared() {
    let tokens = final_tokens_for_scenario(QaScenario::ThreadRoomRead);
    assert!(tokens.contains(&"thread_room_read=ok"));
    assert!(tokens.contains(&"thread_room_badge_cleared=ok"));
}

#[test]
fn saved_messages_is_registered_with_private_safe_final_tokens() {
    let scenario = QaScenario::from_env_value("saved_messages").unwrap();
    assert_eq!(scenario, QaScenario::SavedMessages);
    assert_eq!(scenario.coverage(), QaCoverage::CoreOnly);
    assert_eq!(
        stages_for_scenario(scenario),
        [QaStage::Safety, QaStage::SavedMessages]
    );
    assert!(!QaScenario::All.should_run_stage(QaStage::SavedMessages));
    assert_eq!(
        final_tokens_for_scenario(scenario),
        [
            "safety=ok",
            "saved_messages_initial_empty=ok",
            "saved_messages_save_order=ok",
            "saved_messages_duplicate_idempotent=ok",
            "saved_messages_payload_minimal=ok",
            "saved_messages_unsave=ok",
            "saved_messages_unsave_not_saved=ok",
            "saved_messages_reload_persisted=ok",
            "saved_messages_remote_sync=ok",
            "saved_messages=ok",
        ]
    );
    let report = scenario_report("local", scenario);
    assert!(report.contains("saved_messages=ok"));
    assert!(!report.contains('@'));
    assert!(!report.contains('!'));
    assert!(!report.contains('$'));
}

#[test]
fn image_packs_is_registered_with_private_safe_final_tokens() {
    let scenario = QaScenario::from_env_value("image_packs").unwrap();
    assert_eq!(scenario, QaScenario::ImagePacks);
    assert_eq!(scenario.coverage(), QaCoverage::CoreOnly);
    assert_eq!(
        stages_for_scenario(scenario),
        [QaStage::Safety, QaStage::ImagePacks]
    );
    assert!(!QaScenario::All.should_run_stage(QaStage::ImagePacks));
    assert_eq!(
        final_tokens_for_scenario(scenario),
        [
            "safety=ok",
            "image_packs_initial_empty=ok",
            "image_packs_account_crud=ok",
            "image_packs_room_state=ok",
            "image_packs_import_export=ok",
            "image_packs_send_sticker=ok",
            "image_packs_composer_shortcode=ok",
            "image_packs_reaction_shortcode=ok",
            "image_packs_reload_persisted=ok",
            "image_packs=ok",
        ]
    );
    let report = scenario_report("local", scenario);
    assert!(report.contains("image_packs=ok"));
    assert!(!report.contains('@'));
    assert!(!report.contains('!'));
    assert!(!report.contains('$'));
}

#[test]
fn polls_is_registered_with_private_safe_final_tokens() {
    let scenario = QaScenario::from_env_value("polls").unwrap();
    assert_eq!(scenario, QaScenario::Polls);
    assert_eq!(scenario.coverage(), QaCoverage::CoreOnly);
    assert_eq!(
        stages_for_scenario(scenario),
        [QaStage::Safety, QaStage::Polls]
    );
    assert!(!QaScenario::All.should_run_stage(QaStage::Polls));
    assert_eq!(
        final_tokens_for_scenario(scenario),
        [
            "safety=ok",
            "poll_create=ok",
            "poll_vote=ok",
            "poll_end=ok",
            "poll_undisclosed=ok",
            "polls=ok",
        ]
    );
    let report = scenario_report("local", scenario);
    assert!(report.contains("poll_create=ok"));
    assert!(report.contains("poll_vote=ok"));
    assert!(report.contains("poll_end=ok"));
    assert!(report.contains("poll_undisclosed=ok"));
    assert!(report.contains("polls=ok"));
    assert!(!report.contains('@'));
    assert!(!report.contains('!'));
    assert!(!report.contains('$'));
}

#[test]
fn gif_picker_is_registered_with_private_safe_final_tokens() {
    let scenario = QaScenario::from_env_value("gif_picker").unwrap();
    assert_eq!(scenario, QaScenario::GifPicker);
    assert_eq!(scenario.coverage(), QaCoverage::CoreOnly);
    assert_eq!(
        stages_for_scenario(scenario),
        [QaStage::Safety, QaStage::GifPicker]
    );
    assert!(!QaScenario::All.should_run_stage(QaStage::GifPicker));
    assert_eq!(
        final_tokens_for_scenario(scenario),
        [
            "safety=ok",
            "gif_default_off=ok",
            "gif_key_configured=ok",
            "gif_provider_query=ok",
            "gif_remote_media_fetch=ok",
            "gif_send_provider_url=ok",
            "gif_upload_animated=ok",
            "gif_picker=ok",
        ]
    );
    let report = scenario_report("local", scenario);
    assert!(report.contains("gif_default_off=ok"));
    assert!(report.contains("gif_key_configured=ok"));
    assert!(report.contains("gif_provider_query=ok"));
    assert!(report.contains("gif_remote_media_fetch=ok"));
    assert!(report.contains("gif_send_provider_url=ok"));
    assert!(report.contains("gif_upload_animated=ok"));
    assert!(report.contains("gif_picker=ok"));
    assert!(!report.contains('@'));
    assert!(!report.contains('!'));
    assert!(!report.contains('$'));
}

#[test]
fn every_stage_in_all_has_a_private_safe_slug_and_bounded_timeout() {
    let outer_runner_budget = Duration::from_secs(600);
    let mut seen = std::collections::BTreeSet::new();
    for stage in stages_for_scenario(QaScenario::All) {
        let slug = stage.slug();
        assert!(!slug.is_empty(), "empty slug for {stage:?}");
        assert!(
            slug.chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_'),
            "stage slug {slug:?} for {stage:?} must be lowercase snake_case"
        );
        assert!(seen.insert(slug), "duplicate stage slug: {slug}");
        let timeout = stage.stage_timeout();
        assert!(
            timeout >= EVENT_TIMEOUT,
            "stage {slug} timeout {timeout:?} must cover EVENT_TIMEOUT"
        );
        assert!(
            !timeout.is_zero() && timeout < outer_runner_budget,
            "stage {slug} timeout {timeout:?} must be strictly below the 600 s single-scenario ceiling"
        );
    }
    assert!(seen.contains("scheduled_send"));
    assert!(seen.contains("reply"));
    assert!(seen.contains("restore_cleanup"));
    assert_eq!(QaStage::ScheduledSend.slug(), "scheduled_send");
    assert_eq!(
        QaStage::ScheduledSend.stage_timeout(),
        AGGREGATE_STAGE_TIMEOUT
    );
    assert!(QaStage::LoginSync.stage_timeout() >= LOGIN_EVENT_TIMEOUT);
    assert_eq!(QaStage::LoginSync.stage_timeout(), EXTENDED_STAGE_TIMEOUT);
    assert_eq!(
        QaStage::RoomHistoryExport.stage_timeout(),
        EXTENDED_STAGE_TIMEOUT
    );
    assert_eq!(QaStage::SendQueue.stage_timeout(), SEND_QUEUE_EVENT_TIMEOUT);
    assert_eq!(
        QaStage::TimelineStress.stage_timeout(),
        TIMELINE_STRESS_STAGE_TIMEOUT
    );
    assert!(QaStage::TimelineStress.stage_timeout() < outer_runner_budget);
}

#[tokio::test(start_paused = true)]
async fn run_stage_with_timeout_fails_deterministically_naming_the_hanging_stage() {
    let ok = crate::orchestrator::run_stage_with_timeout(
        QaStage::ScheduledSend,
        Duration::from_secs(180),
        async { Ok::<_, String>(42usize) },
    )
    .await;
    assert_eq!(ok, Ok(42));

    let inner_err = crate::orchestrator::run_stage_with_timeout(
        QaStage::ScheduledSend,
        Duration::from_secs(180),
        async { Err::<(), String>("scheduled_send fire: timed out".to_owned()) },
    )
    .await;
    assert_eq!(inner_err, Err("scheduled_send fire: timed out".to_owned()));

    let started = tokio::time::Instant::now();
    let error = crate::orchestrator::run_stage_with_timeout(
        QaStage::ScheduledSend,
        AGGREGATE_STAGE_TIMEOUT,
        std::future::pending::<Result<(), String>>(),
    )
    .await
    .expect_err("a hung stage must fail deterministically at its per-stage budget");
    assert_eq!(started.elapsed(), AGGREGATE_STAGE_TIMEOUT);
    assert_eq!(
        error,
        "stage scheduled_send timed out: exceeded 180s per-stage budget"
    );
    let clause = error.split(':').next().unwrap_or("");
    assert_eq!(clause, "stage scheduled_send timed out");
    assert!(!clause.chars().any(|ch| ch.is_ascii_digit()));

    let named_started = tokio::time::Instant::now();
    let named_error = crate::orchestrator::run_named_stage_with_timeout(
        "login_sync_b",
        EXTENDED_STAGE_TIMEOUT,
        std::future::pending::<Result<(), String>>(),
    )
    .await
    .expect_err("a hung named stage must fail deterministically at its budget");
    assert_eq!(named_started.elapsed(), EXTENDED_STAGE_TIMEOUT);
    assert_eq!(
        named_error,
        "stage login_sync_b timed out: exceeded 240s per-stage budget"
    );
}
