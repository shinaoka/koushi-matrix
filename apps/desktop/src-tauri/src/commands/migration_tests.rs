//! The IPC half of the local-app key import (#1871, #1879): what happens when
//! Core refuses the staged keys. Synthetic staging only.

use crate::commands::migration::{
    import_staged_keys, ready_session_user_id, request_id_and_ready_user_id,
};
use koushi_core::{
    NativeArtifactPort, NativeArtifactRegistry,
    account_runtime_manager::AccountRuntimeManager,
    settings::SettingsStore,
    store::{StoreActor, TestCredentialStoreBackend},
};
use serde_json::json;
use std::sync::Arc;
use tokio::sync::{Mutex as TokioMutex, watch};

type NativeArtifactFactory = Arc<dyn Fn() -> Arc<dyn NativeArtifactPort> + Send + Sync>;

fn runtime_state(
    data_dir: &std::path::Path,
    registry: &Arc<NativeArtifactRegistry>,
) -> (Arc<AccountRuntimeManager>, super::CoreRuntimeState) {
    let factory: NativeArtifactFactory = {
        let registry = Arc::clone(registry);
        Arc::new(move || Arc::clone(&registry) as Arc<dyn NativeArtifactPort>)
    };
    let runtime = Arc::new(AccountRuntimeManager::new(
        StoreActor::with_backend(TestCredentialStoreBackend::in_memory(), data_dir),
        SettingsStore::new(data_dir),
        factory,
    ));
    let connections: crate::AccountConnections = Arc::new(TokioMutex::new(Default::default()));
    let (_, restore_ready) = watch::channel(true);
    let state = super::CoreRuntimeState {
        runtime: Arc::clone(&runtime),
        connection: crate::SelectedCoreConnection {
            runtime: Arc::clone(&runtime),
            connections: Arc::clone(&connections),
            restore_ready: restore_ready.clone(),
        },
        #[cfg(not(target_os = "macos"))]
        window_lifecycle_connection: crate::SelectedCoreConnection {
            runtime: Arc::clone(&runtime),
            connections,
            restore_ready,
        },
        timeline_items_count: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        _forwarder_task: std::sync::Mutex::new(None),
        startup_restore_task: std::sync::Mutex::new(None),
        account_tab_watchers: TokioMutex::new(Vec::new()),
        native_window_focused: std::sync::atomic::AtomicBool::new(false),
        native_window_focus_generation: std::sync::atomic::AtomicU64::new(0),
        viewport_sync_generation: crate::viewport_sync::ViewportSyncGeneration::default(),
        quit_stage: std::sync::atomic::AtomicU8::new(crate::QuitStage::Idle.repr()),
        restart_after_shutdown: std::sync::atomic::AtomicBool::new(false),
        reader_subscriptions: TokioMutex::new(std::collections::HashMap::new()),
    };
    (runtime, state)
}

/// #1879: a signed-out window rejects the import at admission. The staging file
/// is the only plaintext copy of those keys, so the rejection has to delete it
/// and the command has to fail instead of returning an admission for an import
/// Core never started.
#[tokio::test]
async fn a_rejected_import_deletes_the_staged_keys_and_does_not_return_an_admission() {
    let data_dir = tempfile::tempdir().expect("data directory");
    let registry = Arc::new(NativeArtifactRegistry::new());
    let (runtime, state) = runtime_state(data_dir.path(), &registry);
    let request_id = crate::commands::next_request_id_for(&state, None)
        .await
        .expect("request id for the selected tab");
    let staged = koushi_migration::stage(
        vec![json!({
            "algorithm": "m.megolm.v1.aes-sha2",
            "room_id": "!fixture:example.invalid",
            "sender_key": "Zml4dHVyZS1zZW5kZXIta2V5",
            "session_id": "Zml4dHVyZS1zZXNzaW9u",
            "session_key": "Zml4dHVyZS1zZXNzaW9uLWtleQ==",
            "sender_claimed_keys": {"ed25519": "Zml4dHVyZS1lZDI1NTE5"},
        })],
        koushi_migration::ElementImport::OptIn,
    )
    .expect("stage synthetic keys");
    let staging_path = staged.path.clone();

    let error = import_staged_keys(&state, request_id, &staged)
        .await
        .expect_err("a signed-out session must not admit a key import");

    assert_eq!(error, "migration_element_desktop_import_rejected");
    assert!(
        !staging_path.exists(),
        "a rejected import must not strand plaintext keys in the temporary directory"
    );
    assert!(registry.is_empty(), "no artifact registration may survive");
    // Allocating the request id cached this tab's connection, and a live
    // connection holds Core's shutdown until it drops — which is the same
    // reason the app itself releases the cached connections before shutting
    // Core down (`stop_core_state_for_exit`). Bound the wait so a teardown that
    // regresses fails here instead of wedging CI for hours.
    state.connection.clear_cached_connections().await;
    tokio::time::timeout(crate::CORE_EXIT_TIMEOUT, runtime.shutdown_all())
        .await
        .expect("Core shutdown must finish once the test releases its connection");
}

#[test]
fn ready_session_user_id_only_accepts_a_ready_session_with_a_user_id() {
    let session = |user_id: &str| koushi_state::SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: user_id.to_owned(),
        device_id: "DEVICE1".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::default(),
    };

    let signed_out = koushi_state::AppState::default();
    assert!(ready_session_user_id(&signed_out).is_err());

    let locked = koushi_state::AppState {
        session: koushi_state::SessionState::Locked(session("@alice:example.invalid")),
        ..Default::default()
    };
    assert!(ready_session_user_id(&locked).is_err());

    let blank_ready = koushi_state::AppState {
        session: koushi_state::SessionState::Ready(session("   ")),
        ..Default::default()
    };
    assert!(ready_session_user_id(&blank_ready).is_err());

    let ready = koushi_state::AppState {
        session: koushi_state::SessionState::Ready(session("@alice:example.invalid")),
        ..Default::default()
    };
    assert_eq!(
        ready_session_user_id(&ready).expect("ready user id"),
        "@alice:example.invalid"
    );
}

#[tokio::test]
async fn a_signed_out_window_is_rejected_before_launching_element() {
    let data_dir = tempfile::tempdir().expect("data directory");
    let registry = Arc::new(NativeArtifactRegistry::new());
    let (runtime, state) = runtime_state(data_dir.path(), &registry);

    let error = request_id_and_ready_user_id(&state, None)
        .await
        .expect_err("a signed-out window must be rejected before relaunching Element");

    assert_eq!(error, "migration_element_desktop_import_rejected");
    state.connection.clear_cached_connections().await;
    tokio::time::timeout(crate::CORE_EXIT_TIMEOUT, runtime.shutdown_all())
        .await
        .expect("Core shutdown must finish once the test releases its connection");
}
