use koushi_core::{
    DirectAccountDataSource, SlidingSyncDiagnostics, SlidingSyncDiscoveryDiagnostic,
    SlidingSyncFailureDiagnostic, SlidingSyncFailureKind, SlidingSyncFailureOrigin,
    SlidingSyncFailureRetryability, SlidingSyncFailureStage, SlidingSyncFailureVariant,
    SlidingSyncHttpErrorSource, SlidingSyncHttpStatus, SlidingSyncLifecycle,
    SlidingSyncMatrixErrorKind, SlidingSyncProvisionalHandoffBucket, SlidingSyncSdkVersion,
};

#[test]
fn direct_classification_diagnostics_are_latest_wins() {
    let diagnostics = SlidingSyncDiagnostics::default();
    diagnostics.direct_classification_initialized(DirectAccountDataSource::LocalStore, 3, 4);
    diagnostics.direct_projection_recorded(2, 1, 1, 7, 0);
    diagnostics.direct_event_recorded(DirectAccountDataSource::SlidingSyncEvent, 4, 5, 1, 1, true);

    let snapshot = diagnostics.snapshot();
    assert_eq!(
        snapshot.direct_account_data_source,
        DirectAccountDataSource::SlidingSyncEvent
    );
    assert_eq!(snapshot.direct_mapped_room_count, 4);
    assert_eq!(snapshot.direct_target_count, 5);
    assert_eq!(snapshot.projected_dm_count, 2);
    assert_eq!(snapshot.explicit_dm_count, 1);
    assert_eq!(snapshot.fallback_dm_count, 1);
    assert_eq!(snapshot.direct_non_dm_count, 7);
    assert_eq!(snapshot.direct_invalid_entry_count, 0);
    assert_eq!(snapshot.direct_event_wake_count, 1);
    assert_eq!(snapshot.direct_event_applied_count, 1);
    assert!(snapshot.direct_event_stream_running);
}

#[test]
fn snapshot_is_latest_wins_and_tracks_actionable_sync_failure() {
    let diagnostics = SlidingSyncDiagnostics::default();

    diagnostics.record_discovery(SlidingSyncDiscoveryDiagnostic::supported());
    diagnostics.runtime_profile(SlidingSyncSdkVersion::Native);
    diagnostics.provisional_encryption_started();
    diagnostics.provisional_encryption_stopped();
    diagnostics.sync_started(7);
    diagnostics.sync_offline(SlidingSyncFailureDiagnostic {
        origin: SlidingSyncFailureOrigin::RoomList,
        kind: SlidingSyncFailureKind::Auth,
        stage: SlidingSyncFailureStage::RoomListSlidingSync,
        variant: SlidingSyncFailureVariant::Http,
        http_error_source: SlidingSyncHttpErrorSource::ServerResponse,
        http_status: SlidingSyncHttpStatus::BadRequest,
        matrix_error_kind: SlidingSyncMatrixErrorKind::BadJson,
        retryability: SlidingSyncFailureRetryability::Permanent,
    });

    let snapshot = diagnostics.snapshot();
    assert_eq!(snapshot.discovery_state.as_str(), "supported");
    assert_eq!(snapshot.lifecycle, SlidingSyncLifecycle::Reconnecting);
    assert_eq!(snapshot.committed_generation, 0);
    assert!(!snapshot.connectivity_proven);
    assert_eq!(snapshot.consecutive_failure_count, 1);
    assert_eq!(
        snapshot.last_failure_origin,
        SlidingSyncFailureOrigin::RoomList
    );
    assert_eq!(snapshot.last_failure_kind, SlidingSyncFailureKind::Auth);
    assert_eq!(
        snapshot.last_failure_stage,
        SlidingSyncFailureStage::RoomListSlidingSync
    );
    assert_eq!(
        snapshot.last_failure_variant,
        SlidingSyncFailureVariant::Http
    );
    assert_eq!(
        snapshot.last_http_error_source,
        SlidingSyncHttpErrorSource::ServerResponse
    );
    assert_eq!(snapshot.last_http_status, SlidingSyncHttpStatus::BadRequest);
    assert_eq!(
        snapshot.last_matrix_error_kind,
        SlidingSyncMatrixErrorKind::BadJson
    );
    assert_eq!(
        snapshot.last_failure_retryability,
        SlidingSyncFailureRetryability::Permanent
    );
    assert!(!snapshot.room_list_task_running);
    assert!(!snapshot.encryption_task_running);
    assert_eq!(
        snapshot.sdk_sliding_sync_version,
        SlidingSyncSdkVersion::Native
    );
    assert!(snapshot.provisional_encryption_started);
    assert!(!snapshot.provisional_first_response_seen);
    assert!(snapshot.provisional_stopped_before_first_response);
    assert_eq!(
        snapshot.provisional_to_normal_handoff_bucket,
        SlidingSyncProvisionalHandoffBucket::Under100Milliseconds
    );
    assert!(snapshot.room_list_share_pos);
    assert!(!snapshot.encryption_share_pos);

    diagnostics.response_committed(7, true);
    let recovered = diagnostics.snapshot();
    assert_eq!(recovered.lifecycle, SlidingSyncLifecycle::Running);
    assert!(recovered.connectivity_proven);
    assert_eq!(recovered.committed_generation, 7);
    assert_eq!(recovered.consecutive_failure_count, 0);
    assert!(recovered.pos_present);
    assert!(recovered.room_list_task_running);
    assert!(recovered.encryption_task_running);
}

/// #2894: reachability follows what the failure says about the server, and a
/// failure count survives a commit of the other connection.
#[test]
fn snapshot_separates_reachability_from_progress_during_a_stall() {
    let diagnostics = SlidingSyncDiagnostics::default();
    let failure = |http_error_source, http_status| SlidingSyncFailureDiagnostic {
        http_error_source,
        http_status,
        ..SlidingSyncFailureDiagnostic::default()
    };
    diagnostics.sync_started(7);
    for (source, status, reachable) in [
        (
            SlidingSyncHttpErrorSource::ServerResponse,
            SlidingSyncHttpStatus::BadRequest,
            true,
        ),
        // Not about the server: what was known stays.
        (
            SlidingSyncHttpErrorSource::None,
            SlidingSyncHttpStatus::None,
            true,
        ),
        (
            SlidingSyncHttpErrorSource::Transport,
            SlidingSyncHttpStatus::None,
            false,
        ),
        (
            SlidingSyncHttpErrorSource::None,
            SlidingSyncHttpStatus::None,
            false,
        ),
        (
            SlidingSyncHttpErrorSource::ServerResponse,
            SlidingSyncHttpStatus::ServerError,
            false,
        ),
    ] {
        diagnostics.sync_offline(failure(source, status));
        let snapshot = diagnostics.snapshot();
        assert_eq!(
            snapshot.server_reachable, reachable,
            "{source:?} {status:?}"
        );
        assert!(!snapshot.connectivity_proven);
    }
    diagnostics.workers_restarted(false);
    assert!(!diagnostics.snapshot().server_reachable);
    diagnostics.workers_restarted(true);
    assert!(diagnostics.snapshot().server_reachable);

    diagnostics.response_committed(7, true);
    diagnostics.sync_offline(SlidingSyncFailureDiagnostic::default());
    diagnostics.failures_without_progress(3);
    assert_eq!(diagnostics.snapshot().consecutive_failure_count, 3);
    diagnostics.failures_without_progress(1);
    assert_eq!(diagnostics.snapshot().consecutive_failure_count, 3);
}

#[test]
fn snapshot_serialization_has_no_channel_for_private_values() {
    let diagnostics = SlidingSyncDiagnostics::default();
    diagnostics.record_discovery(SlidingSyncDiscoveryDiagnostic::supported());
    diagnostics.direct_classification_initialized(DirectAccountDataSource::LocalStore, 3, 4);
    diagnostics.direct_projection_recorded(2, 1, 1, 7, 0);
    diagnostics.direct_event_recorded(DirectAccountDataSource::SlidingSyncEvent, 4, 5, 1, 1, true);
    diagnostics.sync_started(23);
    diagnostics.sync_offline(SlidingSyncFailureDiagnostic {
        origin: SlidingSyncFailureOrigin::Encryption,
        kind: SlidingSyncFailureKind::Store,
        stage: SlidingSyncFailureStage::EncryptionLock,
        ..SlidingSyncFailureDiagnostic::default()
    });

    let serialized = serde_json::to_string(&diagnostics.snapshot()).unwrap();
    for forbidden in [
        "https://matrix.example.invalid",
        "@alice:example.invalid",
        "!room:example.invalid",
        "$event:example.invalid",
        "secret-access-token",
        "raw-pos-value",
        "/Users/alice/private",
    ] {
        assert!(!serialized.contains(forbidden), "leaked {forbidden}");
    }
    assert!(serialized.contains("encryption"));
    assert!(serialized.contains("encryption_lock"));
    assert!(serialized.contains("sync_failed_store"));
}

/// #1634: the diagnostic ring is process-wide, so scoping a summary to one
/// runtime needs an owner that is stable for that runtime's clones and distinct
/// between runtimes sharing the process (the aggregate lane runs one
/// `CoreRuntime` per participant).
#[test]
fn diagnostics_owner_is_stable_per_lane_and_unique_per_runtime() {
    let first = SlidingSyncDiagnostics::default();
    let second = SlidingSyncDiagnostics::default();

    assert_eq!(first.owner(), first.clone().owner());
    assert_ne!(first.owner(), second.owner());
    assert_ne!(first.owner().get(), 0);
}
