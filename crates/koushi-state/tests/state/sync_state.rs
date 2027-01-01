use koushi_state::{
    AppAction, AppEffect, AppState, SYNC_REASON_STALLED, SessionInfo, SessionState,
    SyncLifecycleStatus, SyncState, UiEvent, reduce,
};

fn session_info() -> SessionInfo {
    SessionInfo {
        homeserver: "https://matrix.org".to_owned(),
        user_id: "@user:matrix.org".to_owned(),
        device_id: "DEVICE".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    }
}

fn ready_state(sync: SyncState) -> AppState {
    AppState {
        session: SessionState::Ready(session_info()),
        sync,
        ..AppState::default()
    }
}

#[test]
fn sync_status_projection_converges_from_stopped_to_running() {
    let mut state = ready_state(SyncState::Stopped);

    let effects = reduce(
        &mut state,
        AppAction::SyncStatusChanged {
            generation: 1,
            status: SyncLifecycleStatus::Running,
        },
    );

    assert_eq!(state.sync, SyncState::Running);
    assert_eq!(state.sync_generation, 1);
    assert_eq!(
        effects,
        vec![
            AppEffect::EmitUiEvent(UiEvent::RoomListChanged),
            AppEffect::SyncConnectivityChanged { proven: true },
            // #1009: an unchecked Ready session arms its initial status check.
            AppEffect::ArmCurrentSessionStatusCheck {
                token: 1,
                due_at_ms: 0,
            },
        ]
    );
}

#[test]
fn sync_status_projection_discards_stale_generations() {
    let mut state = ready_state(SyncState::Running);
    state.sync_generation = 3;

    let effects = reduce(
        &mut state,
        AppAction::SyncStatusChanged {
            generation: 3,
            status: SyncLifecycleStatus::Stopped,
        },
    );

    assert_eq!(state.sync, SyncState::Running);
    assert_eq!(state.sync_generation, 3);
    assert!(effects.is_empty());
}

#[test]
fn sync_status_projection_normalizes_when_session_not_sync_capable() {
    let mut state = AppState {
        session: SessionState::Locked(session_info()),
        sync: SyncState::Running,
        ..AppState::default()
    };

    let effects = reduce(
        &mut state,
        AppAction::SyncStatusChanged {
            generation: 4,
            status: SyncLifecycleStatus::Reconnecting {
                reason: "network_offline".to_owned(),
            },
        },
    );

    assert_eq!(state.sync, SyncState::Stopped);
    assert_eq!(state.sync_generation, 4);
    assert_eq!(
        effects,
        vec![
            AppEffect::EmitUiEvent(UiEvent::RoomListChanged),
            AppEffect::SyncConnectivityChanged { proven: false },
        ]
    );
}

#[test]
fn sync_reconnecting_from_running_updates_state() {
    let mut state = ready_state(SyncState::Running);

    let effects = reduce(
        &mut state,
        AppAction::SyncReconnecting {
            reason: "network_offline".to_owned(),
        },
    );

    assert_eq!(
        state.sync,
        SyncState::Reconnecting {
            reason: "network_offline".to_owned()
        }
    );
    assert_eq!(
        effects,
        vec![AppEffect::EmitUiEvent(UiEvent::RoomListChanged)]
    );
}

#[test]
fn sync_reconnecting_does_not_restart_stopped_sync() {
    let mut state = ready_state(SyncState::Stopped);

    let effects = reduce(
        &mut state,
        AppAction::SyncReconnecting {
            reason: "network_offline".to_owned(),
        },
    );

    assert_eq!(state.sync, SyncState::Stopped);
    assert!(effects.is_empty());
}

#[test]
fn app_state_wire_has_no_redundant_sync_mode() {
    let value = serde_json::to_value(AppState::default()).expect("serialize app state");

    assert!(value.get("sync_mode").is_none());
}

// Diagnostic characterization for #860, using the production reducer.
#[test]
fn issue860_running_before_promotion_is_swallowed_but_fresh_projection_recovers() {
    let mut state = AppState {
        session: SessionState::Provisional {
            info: session_info(),
            phase: koushi_state::ProvisionalPhase::CheckingTrust,
        },
        ..AppState::default()
    };
    let effects = reduce(
        &mut state,
        AppAction::SyncStatusChanged {
            generation: 1,
            status: SyncLifecycleStatus::Running,
        },
    );
    assert!(effects.is_empty());
    assert_eq!(state.sync, SyncState::Stopped);
    let effects = reduce(
        &mut state,
        AppAction::AuthoritativeDeviceTrustChanged {
            generation: 2,
            transition_id: 1,
            trust: koushi_state::CurrentDeviceTrustState::Verified,
        },
    );
    assert!(matches!(state.session, SessionState::Ready(_)));
    assert_eq!(state.sync, SyncState::Starting);
    assert_eq!(
        state.secure_backup_gate,
        koushi_state::SecureBackupGateState::Checking
    );
    assert!(effects.contains(&AppEffect::StartSync));
    assert!(effects.contains(&AppEffect::InspectSecureBackup));
    assert!(!effects.contains(&AppEffect::SyncConnectivityChanged { proven: true }));
    let effects = reduce(
        &mut state,
        AppAction::SyncStatusChanged {
            generation: 1,
            status: SyncLifecycleStatus::Running,
        },
    );
    assert!(effects.is_empty());
    assert_eq!(state.sync, SyncState::Starting);
    let effects = reduce(
        &mut state,
        AppAction::SyncStatusChanged {
            generation: 2,
            status: SyncLifecycleStatus::Running,
        },
    );
    assert!(effects.contains(&AppEffect::SyncConnectivityChanged { proven: true }));
    assert_eq!(state.sync, SyncState::Running);
}

/// #2894: offline → stalled → failed → retried. Each stage changes the state
/// once, connectivity is lost once and regained once, and only the stages that
/// need the user offer a retry. A failed status starts nothing by itself.
#[test]
fn stalled_sync_offers_a_retry_without_repeated_ui_events() {
    let reconnecting = |reason: &str| SyncLifecycleStatus::Reconnecting {
        reason: reason.to_owned(),
    };
    let failed = |reason: &str| SyncLifecycleStatus::Failed {
        reason: reason.to_owned(),
    };
    let ui_event = AppEffect::EmitUiEvent(UiEvent::RoomListChanged);
    let mut state = ready_state(SyncState::Running);
    let mut generation = 0;
    let mut project = |state: &mut AppState, status| {
        generation += 1;
        reduce(state, AppAction::SyncStatusChanged { generation, status })
    };

    assert_eq!(
        project(&mut state, reconnecting("network_offline")),
        [
            ui_event.clone(),
            AppEffect::SyncConnectivityChanged { proven: false }
        ]
    );
    assert!(!state.sync.offers_retry(), "the SDK heals this by itself");

    assert_eq!(
        project(&mut state, reconnecting(SYNC_REASON_STALLED)),
        std::slice::from_ref(&ui_event)
    );
    assert!(state.sync.offers_retry());
    assert!(project(&mut state, reconnecting(SYNC_REASON_STALLED)).is_empty());

    assert_eq!(
        project(&mut state, failed("sync_failed_internal")),
        [ui_event]
    );
    assert!(state.sync.offers_retry());

    project(&mut state, SyncLifecycleStatus::Starting);
    assert!(!state.sync.offers_retry(), "the retry is under way");
    assert!(
        project(&mut state, SyncLifecycleStatus::Running)
            .contains(&AppEffect::SyncConnectivityChanged { proven: true })
    );
    assert!(!state.sync.offers_retry());

    project(&mut state, failed("sync_failed_auth"));
    assert!(!state.sync.offers_retry(), "a sign-in is needed instead");
}
