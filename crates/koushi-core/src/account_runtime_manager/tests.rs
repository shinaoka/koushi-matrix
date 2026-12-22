use std::time::Duration;

use koushi_protocol::{AccountKey, CoreCommand, SessionKeyId, command::AppCommand};
use koushi_state::{AppearanceSettings, SettingsPatch, ThemePreference};
use koushi_store::{CredentialStoreBackend, FileCredentialStore};

use super::*;

#[test]
fn only_account_tabs_are_accounts() {
    assert!(AccountTabId::from_string("account:@user:example.invalid".to_owned()).is_account());
    assert!(!AccountTabId::from_string("add:1".to_owned()).is_account());
}

fn session(user_id: &str) -> SessionInfo {
    SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: user_id.to_owned(),
        device_id: format!("DEVICE-{}", user_id.trim_start_matches('@')),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    }
}

async fn wait_for(
    connection: &mut CoreConnection,
    predicate: impl Fn(&koushi_state::AppState) -> bool,
) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if predicate(&connection.snapshot()) {
                return;
            }
            assert!(connection.next_versioned_snapshot().await.is_some());
        }
    })
    .await
    .expect("account runtime state should settle");
}

#[tokio::test]
async fn shutdown_waits_for_a_child_owned_by_an_in_flight_lifecycle_operation() {
    let data_dir = tempfile::tempdir().expect("data directory");
    let manager = AccountRuntimeManager::new(
        StoreActor::new(data_dir.path()),
        SettingsStore::new(data_dir.path()),
        Arc::new(|| Arc::new(crate::native_artifact::NativeArtifactRegistry::new())),
    );
    // A removal owns this child until cleanup finishes, despite the empty tab list.
    let operation = manager.operation_gate.lock().await;
    let retiring_runtime = manager.state.lock().unwrap().tabs.remove(0).runtime;
    let mut shutdown = std::pin::pin!(manager.shutdown_all_checked());
    let waits_for_operation =
        std::future::poll_fn(|cx| std::task::Poll::Ready(shutdown.as_mut().poll(cx).is_pending()))
            .await;
    retiring_runtime
        .shutdown_checked()
        .await
        .expect("child cleanup");
    drop(operation);
    if waits_for_operation {
        shutdown.await.expect("manager shutdown");
    }
    assert!(
        waits_for_operation,
        "shutdown must wait for the lifecycle owner"
    );
}

#[tokio::test]
async fn shutdown_is_terminal_for_runtime_creation_and_restoration() {
    let data_dir = tempfile::tempdir().expect("data directory");
    let manager = AccountRuntimeManager::new(
        StoreActor::new(data_dir.path()),
        SettingsStore::new(data_dir.path()),
        Arc::new(|| Arc::new(crate::native_artifact::NativeArtifactRegistry::new())),
    );
    manager.shutdown_all_checked().await.expect("shutdown");
    assert_eq!(
        manager.add_account_tab().await,
        Err(koushi_protocol::CoreFailure::ShutdownFailed)
    );
    assert_eq!(
        manager.restore_saved_accounts().await,
        Err(koushi_protocol::CoreFailure::ShutdownFailed)
    );
    assert!(manager.tab_descriptors().is_empty());
    manager
        .shutdown_all_checked()
        .await
        .expect("repeated shutdown");
}

#[tokio::test]
async fn repeated_shutdown_preserves_incomplete_child_cleanup() {
    let data_dir = tempfile::tempdir().expect("data directory");
    let manager = AccountRuntimeManager::new(
        StoreActor::new(data_dir.path()),
        SettingsStore::new(data_dir.path()),
        Arc::new(|| Arc::new(crate::native_artifact::NativeArtifactRegistry::new())),
    );
    manager.state.lock().unwrap().tabs[0]
        .runtime
        .shutdown_handle()
        .abort();
    assert_eq!(
        manager.shutdown_all_checked().await,
        Err(CoreShutdownError::Incomplete)
    );
    assert_eq!(
        manager.shutdown_all_checked().await,
        Err(CoreShutdownError::Incomplete)
    );
}

#[tokio::test]
async fn restored_account_media_cache_directories_are_tab_scoped() {
    let data_dir = tempfile::tempdir().expect("data directory");
    let credential_dir = tempfile::tempdir().expect("credential directory");
    let store = StoreActor::with_backend(
        CredentialStoreBackend::FileDir(FileCredentialStore::new(credential_dir.path())),
        data_dir.path().to_path_buf(),
    );
    let alice = SessionKeyId {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@alice:example.invalid".to_owned(),
        device_id: "DEVICE-alice".to_owned(),
    };
    let bob = SessionKeyId {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@bob:example.invalid".to_owned(),
        device_id: "DEVICE-bob".to_owned(),
    };
    let mut index = store.load_saved_session_index().expect("session index");
    index.upsert(alice.clone());
    index.upsert(bob.clone());
    assert!(index.select_account(&AccountKey(alice.user_id.clone())));
    store
        .save_saved_session_index(&index)
        .expect("save signed-in accounts");

    let native_artifact_factory: Arc<dyn Fn() -> Arc<dyn NativeArtifactPort> + Send + Sync> =
        Arc::new(|| Arc::new(crate::native_artifact::NativeArtifactRegistry::new()));
    let manager = AccountRuntimeManager::new(
        store,
        SettingsStore::new(data_dir.path()),
        native_artifact_factory,
    );
    manager
        .restore_saved_accounts()
        .await
        .expect("restore account tabs");
    let tabs = manager.tab_descriptors();
    let alice_tab = tabs
        .iter()
        .find(|tab| tab.account_key.as_ref() == Some(&AccountKey(alice.user_id.clone())))
        .expect("Alice tab");
    let bob_tab = tabs
        .iter()
        .find(|tab| tab.account_key.as_ref() == Some(&AccountKey(bob.user_id.clone())))
        .expect("Bob tab");
    let alice_cache = manager
        .media_cache_dir_for_tab(&alice_tab.id)
        .expect("Alice media cache");
    let bob_cache = manager
        .media_cache_dir_for_tab(&bob_tab.id)
        .expect("Bob media cache");
    assert_ne!(alice_cache, bob_cache);
    assert!(manager.media_cache_dirs().contains(&alice_cache));
    assert!(manager.media_cache_dirs().contains(&bob_cache));
    manager.shutdown_all().await;
}

#[tokio::test]
async fn binding_selected_account_creates_and_selects_its_saved_tab_before_session_persist() {
    let data_dir = tempfile::tempdir().expect("data directory");
    let credential_dir = tempfile::tempdir().expect("credential directory");
    let store = StoreActor::with_backend(
        CredentialStoreBackend::FileDir(FileCredentialStore::new(credential_dir.path())),
        data_dir.path().to_path_buf(),
    );
    let alice = AccountKey("@alice:example.invalid".to_owned());
    let bob = AccountKey("@bob:example.invalid".to_owned());
    let mut index = store.load_saved_session_index().expect("session index");
    index.ensure_account_tab(alice.clone(), "https://example.invalid");
    assert!(index.select_account(&alice));
    store
        .save_saved_session_index(&index)
        .expect("save initial account tab");

    let native_artifact_factory: Arc<dyn Fn() -> Arc<dyn NativeArtifactPort> + Send + Sync> =
        Arc::new(|| Arc::new(crate::native_artifact::NativeArtifactRegistry::new()));
    let manager = AccountRuntimeManager::new(
        store.clone(),
        SettingsStore::new(data_dir.path()),
        native_artifact_factory,
    );
    manager
        .restore_saved_accounts()
        .await
        .expect("restore initial account tab");
    let bob_tab = manager.add_account_tab().await.expect("add account tab");
    assert_eq!(
        manager
            .bind_authenticated_session(&bob_tab, &session(&bob.0))
            .await
            .expect("bind new account"),
        BindAccountOutcome::Bound(bob_tab.clone())
    );

    let index = store
        .load_saved_session_index()
        .expect("reload account tabs");
    assert_eq!(index.tabs().len(), 2);
    assert_eq!(index.selected_account(), Some(&bob));
    assert!(
        index.sessions().is_empty(),
        "binding precedes credential persist"
    );
    manager.shutdown_all().await;
}

#[tokio::test]
async fn rebinding_a_retained_tab_refreshes_a_changed_device_identity() {
    let data_dir = tempfile::tempdir().expect("data directory");
    let credential_dir = tempfile::tempdir().expect("credential directory");
    let store = StoreActor::with_backend(
        CredentialStoreBackend::FileDir(FileCredentialStore::new(credential_dir.path())),
        data_dir.path().to_path_buf(),
    );
    let native_artifact_factory: Arc<dyn Fn() -> Arc<dyn NativeArtifactPort> + Send + Sync> =
        Arc::new(|| Arc::new(crate::native_artifact::NativeArtifactRegistry::new()));
    let manager = AccountRuntimeManager::new(
        store,
        SettingsStore::new(data_dir.path()),
        native_artifact_factory,
    );
    let tab_id = manager.selected_tab_id();
    let first_session = session("@alice:example.invalid");

    assert_eq!(
        manager
            .bind_authenticated_session(&tab_id, &first_session)
            .await
            .expect("bind the first device"),
        BindAccountOutcome::Bound(tab_id.clone())
    );
    assert!(manager.is_session_binding_current(&tab_id, &first_session));

    let changed_device = SessionInfo {
        device_id: "ALICE-SECOND-DEVICE".to_owned(),
        ..first_session.clone()
    };
    assert!(!manager.is_session_binding_current(&tab_id, &changed_device));
    assert_eq!(
        manager
            .bind_authenticated_session(&tab_id, &changed_device)
            .await
            .expect("refresh the retained account tab"),
        BindAccountOutcome::Bound(tab_id.clone())
    );
    assert!(manager.is_session_binding_current(&tab_id, &changed_device));

    manager.shutdown_all().await;
}

#[tokio::test]
async fn signed_out_account_tab_rejects_a_different_authenticated_identity() {
    let data_dir = tempfile::tempdir().expect("data directory");
    let credential_dir = tempfile::tempdir().expect("credential directory");
    let store = StoreActor::with_backend(
        CredentialStoreBackend::FileDir(FileCredentialStore::new(credential_dir.path())),
        data_dir.path().to_path_buf(),
    );
    let alice = AccountKey("@alice:example.invalid".to_owned());
    let bob = AccountKey("@bob:example.invalid".to_owned());
    let mut index = store.load_saved_session_index().expect("session index");
    index.ensure_account_tab(alice.clone(), "https://example.invalid");
    assert!(index.select_account(&alice));
    store
        .save_saved_session_index(&index)
        .expect("save Alice tab");

    let native_artifact_factory: Arc<dyn Fn() -> Arc<dyn NativeArtifactPort> + Send + Sync> =
        Arc::new(|| Arc::new(crate::native_artifact::NativeArtifactRegistry::new()));
    let manager = AccountRuntimeManager::new(
        store.clone(),
        SettingsStore::new(data_dir.path()),
        native_artifact_factory,
    );
    manager
        .restore_saved_accounts()
        .await
        .expect("restore Alice tab");
    let alice_tab = manager
        .tab_descriptors()
        .into_iter()
        .find(|tab| tab.account_key.as_ref() == Some(&alice))
        .expect("Alice tab");

    assert_eq!(
        manager
            .bind_authenticated_session(&alice_tab.id, &session(&bob.0))
            .await
            .expect("different identity is rejected without replacing the tab"),
        BindAccountOutcome::IdentityMismatch {
            expected: alice.clone(),
            actual: bob.clone(),
        }
    );
    assert_eq!(
        manager
            .tab_descriptors()
            .into_iter()
            .find(|tab| tab.id == alice_tab.id)
            .and_then(|tab| tab.account_key),
        Some(alice.clone())
    );
    let index = store
        .load_saved_session_index()
        .expect("reload account tabs");
    assert_eq!(index.tabs().len(), 1);
    assert_eq!(index.selected_account(), Some(&alice));
    manager.shutdown_all().await;
}

#[tokio::test]
async fn duplicate_password_login_reuses_the_existing_account_tab() {
    let data_dir = tempfile::tempdir().expect("data directory");
    let credential_dir = tempfile::tempdir().expect("credential directory");
    let store = StoreActor::with_backend(
        CredentialStoreBackend::FileDir(FileCredentialStore::new(credential_dir.path())),
        data_dir.path().to_path_buf(),
    );
    let native_artifact_factory: Arc<dyn Fn() -> Arc<dyn NativeArtifactPort> + Send + Sync> =
        Arc::new(|| Arc::new(crate::native_artifact::NativeArtifactRegistry::new()));
    let manager = AccountRuntimeManager::new(
        store,
        SettingsStore::new(data_dir.path()),
        native_artifact_factory,
    );
    let bob_tab = manager.selected_tab_id();
    manager
        .bind_authenticated_session(&bob_tab, &session("@bob:example.invalid"))
        .await
        .expect("bind Bob");
    let add_tab = manager.add_account_tab().await.expect("add account tab");

    assert_eq!(
        manager.account_tab_for_existing_password_login(
            &add_tab,
            "https://example.invalid/",
            "@bob:example.invalid"
        ),
        Some(bob_tab.clone())
    );
    assert_eq!(
        manager.account_tab_for_existing_password_login(&add_tab, "https://example.invalid", "bob"),
        Some(bob_tab.clone())
    );
    assert_eq!(
        manager.account_tab_for_existing_password_login(&bob_tab, "https://example.invalid", "bob"),
        None,
        "the tab that owns the saved device may reauthenticate it"
    );
    assert_eq!(
        manager.account_tab_for_existing_password_login(&add_tab, "https://other.invalid", "bob"),
        None
    );
    assert_eq!(
        manager.account_tab_for_existing_password_login(
            &add_tab,
            "example.invalid",
            "@bob:example.invalid"
        ),
        Some(bob_tab.clone()),
        "a Matrix ID matches even when its domain delegates to another homeserver URL"
    );
    manager.shutdown_all().await;
}

#[tokio::test]
async fn cancelling_an_add_account_tab_returns_to_the_previous_account() {
    let data_dir = tempfile::tempdir().expect("data directory");
    let credential_dir = tempfile::tempdir().expect("credential directory");
    let store = StoreActor::with_backend(
        CredentialStoreBackend::FileDir(FileCredentialStore::new(credential_dir.path())),
        data_dir.path().to_path_buf(),
    );
    let native_artifact_factory: Arc<dyn Fn() -> Arc<dyn NativeArtifactPort> + Send + Sync> =
        Arc::new(|| Arc::new(crate::native_artifact::NativeArtifactRegistry::new()));
    let manager = AccountRuntimeManager::new(
        store,
        SettingsStore::new(data_dir.path()),
        native_artifact_factory,
    );
    let only_tab = manager.selected_tab_id();
    assert!(
        !manager
            .cancel_add_account_tab(&only_tab)
            .await
            .expect("cancel only tab"),
        "the last tab stays as the sign-in surface"
    );
    manager
        .bind_authenticated_session(&only_tab, &session("@bob:example.invalid"))
        .await
        .expect("bind Bob");
    let bob_tab = only_tab;
    assert!(
        !manager
            .cancel_add_account_tab(&bob_tab)
            .await
            .expect("cancel bound tab"),
        "a bound account tab is never cancelled"
    );

    let add_tab = manager.add_account_tab().await.expect("add account tab");
    assert_eq!(manager.selected_tab_id(), add_tab);
    assert!(
        manager
            .cancel_add_account_tab(&add_tab)
            .await
            .expect("cancel add tab")
    );
    assert_eq!(manager.selected_tab_id(), bob_tab);
    let descriptors = manager.tab_descriptors();
    assert_eq!(descriptors.len(), 1);
    assert_eq!(
        descriptors[0].account_key,
        Some(AccountKey("@bob:example.invalid".to_owned()))
    );
    assert!(
        !manager
            .cancel_add_account_tab(&add_tab)
            .await
            .expect("cancel removed tab")
    );
    manager.shutdown_all().await;
}

#[tokio::test]
async fn account_runtimes_isolate_account_settings_and_share_app_settings() {
    let data_dir = tempfile::tempdir().expect("data directory");
    let credential_dir = tempfile::tempdir().expect("credential directory");
    let store = StoreActor::with_backend(
        CredentialStoreBackend::FileDir(FileCredentialStore::new(credential_dir.path())),
        data_dir.path().to_path_buf(),
    );
    let mut index = store.load_saved_session_index().expect("session index");
    let alice = AccountKey("@alice:example.invalid".to_owned());
    let bob = AccountKey("@bob:example.invalid".to_owned());
    index.ensure_account_tab(alice.clone(), "https://example.invalid");
    index.ensure_account_tab(bob.clone(), "https://example.invalid");
    assert!(index.select_account(&alice));
    store
        .save_saved_session_index(&index)
        .expect("save tab order");

    let settings = SettingsStore::new(data_dir.path());
    let native_artifact_factory: Arc<dyn Fn() -> Arc<dyn NativeArtifactPort> + Send + Sync> =
        Arc::new(|| Arc::new(crate::native_artifact::NativeArtifactRegistry::new()));
    let manager =
        AccountRuntimeManager::new(store.clone(), settings, native_artifact_factory.clone());
    manager
        .restore_saved_accounts()
        .await
        .expect("restore account tabs");

    let tabs = manager.tab_descriptors();
    assert_eq!(tabs.len(), 2);
    let alice_tab = tabs
        .iter()
        .find(|tab| tab.account_key.as_ref() == Some(&alice))
        .expect("Alice runtime")
        .clone();
    let bob_tab = tabs
        .iter()
        .find(|tab| tab.account_key.as_ref() == Some(&bob))
        .expect("Bob runtime")
        .clone();
    assert_ne!(alice_tab.id, bob_tab.id);
    let mut alice_connection = manager
        .tab_connection(&alice_tab.id)
        .expect("Alice connection");
    let mut bob_connection = manager.tab_connection(&bob_tab.id).expect("Bob connection");

    // The index above retains signed-out tabs, not authenticated sessions.
    // Install synthetic session projections before exercising account writes.
    // Move the owned tabs out only to avoid holding the manager mutex on await.
    let runtime_tabs = std::mem::take(&mut manager.state.lock().unwrap().tabs);
    for tab in &runtime_tabs {
        tab.runtime
            .inject_actions(vec![
                koushi_state::AppAction::RestoreSessionRequested,
                koushi_state::AppAction::RestoreSessionSucceeded(session(
                    &tab.descriptor.account_key.as_ref().unwrap().0,
                )),
                koushi_state::AppAction::CurrentDeviceTrustChanged(
                    koushi_state::CurrentDeviceTrustState::Verified,
                ),
            ])
            .await;
    }
    manager.state.lock().unwrap().tabs = runtime_tabs;
    for connection in [&mut alice_connection, &mut bob_connection] {
        wait_for(connection, |snapshot| {
            matches!(snapshot.session, SessionState::Ready(_))
        })
        .await;
    }

    let mut alice_notifications = alice_connection.snapshot().settings.values.notifications;
    alice_notifications.send_typing_notifications = false;
    alice_connection
        .command(CoreCommand::App(AppCommand::UpdateSettings {
            request_id: alice_connection.next_request_id(),
            patch: SettingsPatch {
                scope: Some(koushi_state::SettingsPatchScope::Account),
                notifications: Some(alice_notifications),
                ..SettingsPatch::default()
            },
        }))
        .await
        .expect("update Alice account settings");
    wait_for(&mut alice_connection, |snapshot| {
        !snapshot
            .settings
            .values
            .notifications
            .send_typing_notifications
            && snapshot.settings.persistence == koushi_state::SettingsPersistenceState::Idle
    })
    .await;
    assert!(
        alice_connection.snapshot().errors.is_empty(),
        "account settings must persist successfully"
    );
    assert!(
        !store
            .load_account_settings(&crate::store::session_key_id_from_info(&session(&alice.0)))
            .expect("persisted Alice settings")
            .notifications
            .send_typing_notifications
    );
    assert!(
        !alice_connection
            .snapshot()
            .settings
            .values
            .notifications
            .send_typing_notifications
    );
    assert!(
        bob_connection
            .snapshot()
            .settings
            .values
            .notifications
            .send_typing_notifications
    );

    let appearance = AppearanceSettings {
        theme: ThemePreference::Light,
        ..AppearanceSettings::default()
    };
    let mut crawler_settings = alice_connection.snapshot().settings.values.search_crawler;
    crawler_settings.speed = koushi_state::SearchCrawlerSpeed::Slow;
    alice_connection
        .command(CoreCommand::App(AppCommand::UpdateSettings {
            request_id: alice_connection.next_request_id(),
            patch: SettingsPatch {
                scope: Some(koushi_state::SettingsPatchScope::App),
                appearance: Some(appearance),
                search_crawler: Some(crawler_settings),
                room_history: Some(koushi_state::RoomHistorySettings {
                    inactive_room_capacity: 7,
                }),
                ..SettingsPatch::default()
            },
        }))
        .await
        .expect("update shared app settings");
    // `command` returns once the command is queued. Bob observing the shared
    // watch update does not imply Alice has published her own snapshot yet
    // (#1139), so wait for each runtime independently before asserting.
    wait_for(&mut alice_connection, |snapshot| {
        snapshot.settings.values.appearance.theme == ThemePreference::Light
            && snapshot.settings.values.search_crawler.speed
                == koushi_state::SearchCrawlerSpeed::Slow
            && snapshot.settings.values.room_history.inactive_room_capacity == 7
            && snapshot.settings.persistence == koushi_state::SettingsPersistenceState::Idle
    })
    .await;
    wait_for(&mut bob_connection, |snapshot| {
        snapshot.settings.values.appearance.theme == ThemePreference::Light
            && snapshot.settings.values.search_crawler.speed
                == koushi_state::SearchCrawlerSpeed::Slow
            && snapshot.settings.values.room_history.inactive_room_capacity == 7
    })
    .await;
    assert_eq!(
        alice_connection.snapshot().settings.values.appearance.theme,
        ThemePreference::Light
    );
    assert_eq!(
        bob_connection.snapshot().settings.values.appearance.theme,
        ThemePreference::Light
    );
    assert_eq!(
        alice_connection
            .snapshot()
            .settings
            .values
            .search_crawler
            .speed,
        koushi_state::SearchCrawlerSpeed::Slow
    );
    assert_eq!(
        bob_connection
            .snapshot()
            .settings
            .values
            .search_crawler
            .speed,
        koushi_state::SearchCrawlerSpeed::Slow
    );
    assert_eq!(
        alice_connection
            .snapshot()
            .settings
            .values
            .room_history
            .inactive_room_capacity,
        7
    );
    assert_eq!(
        bob_connection
            .snapshot()
            .settings
            .values
            .room_history
            .inactive_room_capacity,
        7
    );
    let alice_work = manager.account_work.for_account(alice_tab.id.as_str());
    let bob_work = manager.account_work.for_account(bob_tab.id.as_str());
    drop(
        alice_work
            .acquire(crate::account_work::AccountWorkKind::SearchCrawl)
            .await,
    );
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(250),
            bob_work.acquire(crate::account_work::AccountWorkKind::MediaPrefetch),
        )
        .await
        .is_err(),
        "App Settings speed must rate-limit background work across accounts"
    );

    let selected = manager.selected_tab_id();
    assert_eq!(selected.as_str(), alice_tab.id.as_str());
    assert!(manager.select_tab(&bob_tab.id).await.expect("select Bob"));
    assert_eq!(manager.selected_tab_id(), bob_tab.id);
    assert_eq!(
        store
            .load_saved_session_index()
            .expect("reload tab order")
            .selected_account(),
        Some(&bob)
    );
    drop(alice_connection);
    drop(bob_connection);
    manager.shutdown_all().await;

    let manager = AccountRuntimeManager::new(
        store.clone(),
        SettingsStore::new(data_dir.path()),
        native_artifact_factory,
    );
    manager
        .restore_saved_accounts()
        .await
        .expect("restore selected account tab");
    assert_eq!(manager.selected_tab_id(), bob_tab.id);
    let restored_bob_tab = manager
        .tab_descriptors()
        .into_iter()
        .find(|tab| tab.account_key.as_ref() == Some(&bob))
        .expect("restored Bob tab");

    let add_tab = manager.add_account_tab().await.expect("add account tab");
    assert_eq!(
        manager
            .add_account_tab()
            .await
            .expect("reuse unfinished tab"),
        add_tab
    );
    assert_eq!(
        manager
            .bind_authenticated_session(&add_tab, &session(&bob.0))
            .await
            .expect("duplicate account binding"),
        BindAccountOutcome::Duplicate(bob_tab.id.clone())
    );
    assert!(
        manager
            .remove_signed_out_tab(&restored_bob_tab.id)
            .await
            .expect("remove Bob")
    );
    assert_eq!(manager.selected_tab_id(), add_tab);
    manager.shutdown_all().await;
}

#[tokio::test]
async fn account_selection_diagnostics_cover_add_cancel_and_removal_fallbacks() {
    use koushi_diagnostics::{NavigationCause, NavigationStage};
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let store = StoreActor::with_backend(
        CredentialStoreBackend::FileDir(FileCredentialStore::new(credentials.path())),
        data.path().to_path_buf(),
    );
    let manager = AccountRuntimeManager::new(
        store,
        SettingsStore::new(data.path()),
        Arc::new(|| Arc::new(crate::native_artifact::NativeArtifactRegistry::new())),
    );
    let original = manager.selected_tab_id();
    manager
        .bind_authenticated_session(&original, &session("@diagnostic-original:example.invalid"))
        .await
        .unwrap();
    let add = manager.add_account_tab().await.unwrap();
    assert!(manager.select_tab(&original).await.unwrap());
    assert_eq!(manager.add_account_tab().await.unwrap(), add);
    assert!(manager.cancel_add_account_tab(&add).await.unwrap());
    let replacement = manager.add_account_tab().await.unwrap();
    manager
        .bind_authenticated_session(
            &replacement,
            &session("@diagnostic-removal:example.invalid"),
        )
        .await
        .unwrap();
    assert!(manager.remove_signed_out_tab(&replacement).await.unwrap());
    assert_eq!(manager.selected_tab_id(), original);
    assert!(manager.remove_signed_out_tab(&original).await.unwrap());
    assert_eq!(manager.tab_descriptors().len(), 1);
    let records = manager
        .state
        .lock()
        .unwrap()
        .selection_diagnostics
        .lock()
        .unwrap()
        .clone();
    let selected = records
        .iter()
        .filter(|record| {
            record.cause == NavigationCause::SelectAccount
                && record.stage == NavigationStage::Committed
        })
        .count();
    let fallback = records
        .iter()
        .filter(|record| {
            record.cause == NavigationCause::AccountFallback
                && record.stage == NavigationStage::Committed
                && record.authoritative_transition
        })
        .count();
    assert!(
        selected == 4,
        "new and existing add-account selections must be diagnosed"
    );
    assert!(
        fallback == 3,
        "cancel, removal, and final-tab replacement must be diagnosed"
    );
    manager.shutdown_all().await;
}

/// #2110: removing an account from the device drops its agent role, so the same
/// user id added later as an ordinary account does not silently become an agent;
/// another account's role stays.
#[tokio::test]
async fn removing_an_account_drops_its_agent_role() {
    use koushi_state::{AgentAccountPatch, AgentAccountRole, SettingsPatch, SettingsPatchScope};
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let store = StoreActor::with_backend(
        CredentialStoreBackend::FileDir(FileCredentialStore::new(credentials.path())),
        data.path().to_path_buf(),
    );
    let settings = SettingsStore::new(data.path());
    let manager = AccountRuntimeManager::new(
        store,
        settings.clone(),
        Arc::new(|| Arc::new(crate::native_artifact::NativeArtifactRegistry::new())),
    );
    let original = manager.selected_tab_id();
    manager
        .bind_authenticated_session(&original, &session("@keep:example.invalid"))
        .await
        .unwrap();
    let removed_tab = manager.add_account_tab().await.unwrap();
    manager
        .bind_authenticated_session(&removed_tab, &session("@gone:example.invalid"))
        .await
        .unwrap();
    for user in ["@keep:example.invalid", "@gone:example.invalid"] {
        settings
            .save_patch(&SettingsPatch {
                scope: Some(SettingsPatchScope::App),
                agent_account: Some(AgentAccountPatch {
                    user_id: user.to_owned(),
                    role: Some(AgentAccountRole { hide_tab: true }),
                }),
                ..SettingsPatch::default()
            })
            .unwrap();
    }
    assert!(manager.remove_signed_out_tab(&removed_tab).await.unwrap());
    let roles = SettingsStore::new(data.path())
        .load()
        .unwrap()
        .agent_accounts;
    assert_eq!(roles.role_for("@gone:example.invalid"), None);
    assert!(roles.role_for("@keep:example.invalid").is_some());
    manager.shutdown_all().await;
}

fn seed_cache_entry(cache_root: &std::path::Path, index: usize) -> String {
    let source_ref = crate::media_download_ref::media_download_ref(
        "1111111111111111",
        &format!("{:016}", index + 1),
    );
    let path = crate::media_download_ref::media_download_cache_path(cache_root, &source_ref)
        .expect("valid cache ref");
    std::fs::create_dir_all(path.parent().expect("room dir")).expect("room dir");
    std::fs::write(&path, format!("payload-{index}")).expect("seed cache entry");
    source_ref
}

fn session_epoch(manager: &AccountRuntimeManager, id: &AccountTabId) -> u64 {
    manager
        .tab_connection_without_events(id)
        .expect("live tab")
        .snapshot()
        .session_disclosure_epoch
}

/// #2605 AC8 through the account manager — the state the Tauri
/// `hold_downloaded_media` / `renew_downloaded_media_lease` /
/// `release_downloaded_media` commands call — with a fake monotonic clock.
/// Leases carry the tab's real session epoch: 64 live holds reject the 65th
/// without evicting any; another account's session can neither renew nor
/// release them; one tick before the 30-minute inactivity expiry holds and
/// exactly at it expires; a reader renewed on the 10-minute heartbeat survives
/// its original deadline and expires 30 minutes after its last renewal; and
/// logout, a lost renderer and shutdown release the session's leases at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ac8_leases_follow_the_account_session_through_the_manager_path() {
    use crate::timeline::{
        MEDIA_CACHE_LEASE_MAX_AGE, MEDIA_CACHE_LEASE_MAX_COUNT, MEDIA_CACHE_LEASE_RENEW_INTERVAL,
        MediaCacheLeaseError, live_lease_count,
    };
    let _lease_guard = crate::timeline::lease_registry_test_guard_async().await;
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let store = StoreActor::with_backend(
        CredentialStoreBackend::FileDir(FileCredentialStore::new(credentials.path())),
        data.path().to_path_buf(),
    );
    let manager = AccountRuntimeManager::new(
        store,
        SettingsStore::new(data.path()),
        Arc::new(|| Arc::new(crate::native_artifact::NativeArtifactRegistry::new())),
    );
    let alice = manager.selected_tab_id();
    manager
        .bind_authenticated_session(&alice, &session("@lease-alice:example.invalid"))
        .await
        .unwrap();
    let bob = manager.add_account_tab().await.unwrap();
    manager
        .bind_authenticated_session(&bob, &session("@lease-bob:example.invalid"))
        .await
        .unwrap();
    let alice_root = manager
        .media_cache_dir_for_tab(&alice)
        .expect("alice cache");
    let bob_root = manager.media_cache_dir_for_tab(&bob).expect("bob cache");
    assert_ne!(alice_root, bob_root);
    let alice_refs = (0..=MEDIA_CACHE_LEASE_MAX_COUNT)
        .map(|index| seed_cache_entry(&alice_root, index))
        .collect::<Vec<_>>();
    let bob_ref = seed_cache_entry(&bob_root, 0);
    assert_eq!(live_lease_count(), 0, "no other test holds a lease");

    // Fixed fake-clock origin; every step below names its instant.
    let t0 = std::time::Instant::now();
    let minutes = |m: u64| std::time::Duration::from_secs(m * 60);

    // 64 live holds under alice's session; the 65th is a typed refusal.
    let leases = alice_refs[..MEDIA_CACHE_LEASE_MAX_COUNT]
        .iter()
        .map(|source_ref| {
            manager
                .hold_downloaded_media_at(&alice, source_ref, t0)
                .expect("within capacity")
                .expect("cached entry")
        })
        .collect::<Vec<_>>();
    assert_eq!(leases.len(), 64);
    assert_eq!(
        manager.hold_downloaded_media_at(&alice, &alice_refs[64], t0),
        Err(MediaCacheLeaseError::Capacity)
    );
    assert_eq!(live_lease_count(), 64, "the 65th evicted none of the 64");
    // A ref that does not resolve to a cached file holds nothing.
    assert_eq!(
        manager.hold_downloaded_media_at(
            &alice,
            &crate::media_download_ref::media_download_ref("1111111111111111", "9999999999999999"),
            t0
        ),
        Ok(None)
    );

    // Another account's session can neither renew nor release alice's lease.
    assert_eq!(
        manager.renew_downloaded_media_lease_at(&bob, leases[0], t0),
        Err(MediaCacheLeaseError::InvalidOrExpired)
    );
    assert!(!manager.release_downloaded_media(&bob, leases[0]));
    assert_eq!(live_lease_count(), 64);

    // Release one (a second release is a no-op) and the retry succeeds.
    assert!(manager.release_downloaded_media(&alice, leases[0]));
    assert!(!manager.release_downloaded_media(&alice, leases[0]));
    let lease65 = manager
        .hold_downloaded_media_at(&alice, &alice_refs[64], t0)
        .expect("a slot was freed")
        .expect("cached entry");
    assert_eq!(live_lease_count(), 64);

    // Heartbeat renewal at 10 min; a renewal one tick before the 30-minute
    // deadline is still accepted.
    let reader = leases[1];
    let tick_reader = leases[2];
    assert_eq!(
        manager.renew_downloaded_media_lease_at(
            &alice,
            reader,
            t0 + MEDIA_CACHE_LEASE_RENEW_INTERVAL
        ),
        Ok(())
    );
    let one_tick_before = t0 + MEDIA_CACHE_LEASE_MAX_AGE - std::time::Duration::from_nanos(1);
    assert_eq!(
        manager.renew_downloaded_media_lease_at(&alice, tick_reader, one_tick_before),
        Ok(())
    );
    assert_eq!(live_lease_count(), 64, "nothing expires one tick early");

    // Exactly at 30 min every lease without a renewal expires.
    assert_eq!(
        manager.renew_downloaded_media_lease_at(&alice, lease65, t0 + MEDIA_CACHE_LEASE_MAX_AGE),
        Err(MediaCacheLeaseError::InvalidOrExpired)
    );
    assert_eq!(live_lease_count(), 2, "only the two renewed readers remain");

    // The 10-minute reader survives its original deadline when it renews at
    // 35 min; losing renewal expires it exactly 30 min after that.
    assert_eq!(
        manager.renew_downloaded_media_lease_at(&alice, reader, t0 + minutes(35)),
        Ok(())
    );
    assert_eq!(
        manager.renew_downloaded_media_lease_at(
            &alice,
            reader,
            t0 + minutes(35) + MEDIA_CACHE_LEASE_MAX_AGE
        ),
        Err(MediaCacheLeaseError::InvalidOrExpired)
    );
    assert_eq!(live_lease_count(), 0, "both readers lost their renewal");

    // Logout: alice's session epoch changes and the runtime releases her
    // leases at once; bob's session keeps his.
    let t1 = t0 + minutes(70);
    let alice_lease = manager
        .hold_downloaded_media_at(&alice, &alice_refs[3], t1)
        .unwrap()
        .unwrap();
    let bob_lease = manager
        .hold_downloaded_media_at(&bob, &bob_ref, t1)
        .unwrap()
        .unwrap();
    assert_eq!(live_lease_count(), 2);
    let before = session_epoch(&manager, &alice);
    let injector = {
        let state = manager.state.lock().unwrap();
        state
            .tabs
            .iter()
            .find(|tab| tab.descriptor.id == alice)
            .unwrap()
            .runtime
            .action_injector()
    };
    injector
        .send(vec![
            koushi_state::AppAction::LogoutRequested,
            koushi_state::AppAction::LogoutFinished,
        ])
        .await
        .unwrap();
    let mut alice_connection = manager.tab_connection(&alice).unwrap();
    wait_for(&mut alice_connection, |state| {
        state.session_disclosure_epoch != before && state.session == SessionState::SignedOut
    })
    .await;
    drop(alice_connection);
    drop(injector);
    assert_eq!(live_lease_count(), 1, "logout released alice's lease");
    assert_eq!(
        manager.renew_downloaded_media_lease_at(&alice, alice_lease, t1),
        Err(MediaCacheLeaseError::InvalidOrExpired),
        "the new session cannot renew the old session's lease"
    );
    assert!(!manager.release_downloaded_media(&alice, alice_lease));
    assert_eq!(
        manager.renew_downloaded_media_lease_at(&bob, bob_lease, t1),
        Ok(())
    );

    // A lost renderer drops every live tab's session leases.
    manager
        .hold_downloaded_media_at(&alice, &alice_refs[4], t1)
        .unwrap()
        .unwrap();
    assert_eq!(live_lease_count(), 2);
    assert_eq!(manager.release_renderer_media_leases(), 2);
    assert_eq!(live_lease_count(), 0);

    // Shutdown ends every session.
    manager
        .hold_downloaded_media_at(&bob, &bob_ref, t1)
        .unwrap()
        .unwrap();
    assert_eq!(live_lease_count(), 1);
    manager.shutdown_all().await;
    assert_eq!(live_lease_count(), 0, "shutdown released the last lease");
}

/// #2605 F1: if logout (epoch flip), renderer lease release, or tab removal
/// lands between reading the tab's lease scope and acquiring the lease, the
/// post-acquire recheck under the manager lock releases the stale lease
/// immediately and returns `Ok(None)` so it cannot survive until expiry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn f1_hold_releases_lease_immediately_when_scope_flips_before_acquire() {
    use crate::timeline::live_lease_count;
    let _lease_guard = crate::timeline::lease_registry_test_guard_async().await;
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let store = StoreActor::with_backend(
        CredentialStoreBackend::FileDir(FileCredentialStore::new(credentials.path())),
        data.path().to_path_buf(),
    );
    let manager = AccountRuntimeManager::new(
        store,
        SettingsStore::new(data.path()),
        Arc::new(|| Arc::new(crate::native_artifact::NativeArtifactRegistry::new())),
    );
    let alice = manager.selected_tab_id();
    manager
        .bind_authenticated_session(&alice, &session("@race-alice:example.invalid"))
        .await
        .unwrap();
    let bob = manager.add_account_tab().await.unwrap();
    manager
        .bind_authenticated_session(&bob, &session("@race-bob:example.invalid"))
        .await
        .unwrap();
    let alice_root = manager
        .media_cache_dir_for_tab(&alice)
        .expect("alice cache");
    let bob_root = manager.media_cache_dir_for_tab(&bob).expect("bob cache");
    let alice_ref = seed_cache_entry(&alice_root, 0);
    let bob_ref = seed_cache_entry(&bob_root, 0);
    assert_eq!(live_lease_count(), 0);

    let t0 = std::time::Instant::now();

    // 1. Session epoch flips (logout) between the scope read and the acquire.
    let epoch_before = session_epoch(&manager, &alice);
    let raced_logout =
        manager.hold_downloaded_media_with_race_point(&alice, &alice_ref, t0, || {
            tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current().block_on(async {
                    let injector = {
                        let state = manager.state.lock().unwrap();
                        state
                            .tabs
                            .iter()
                            .find(|tab| tab.descriptor.id == alice)
                            .unwrap()
                            .runtime
                            .action_injector()
                    };
                    injector
                        .send(vec![
                            koushi_state::AppAction::LogoutRequested,
                            koushi_state::AppAction::LogoutFinished,
                        ])
                        .await
                        .unwrap();
                    let mut connection = manager.tab_connection(&alice).unwrap();
                    wait_for(&mut connection, |state| {
                        state.session_disclosure_epoch != epoch_before
                            && state.session == SessionState::SignedOut
                    })
                    .await;
                });
            });
        });
    assert_eq!(
        raced_logout,
        Ok(None),
        "an epoch flip between scope read and acquire must be refused"
    );
    assert_eq!(
        live_lease_count(),
        0,
        "the stale lease must be released immediately, not left until expiry"
    );

    // 2. Renderer release lands between the scope read and the acquire.
    let raced_renderer = manager.hold_downloaded_media_with_race_point(&bob, &bob_ref, t0, || {
        assert_eq!(manager.release_renderer_media_leases(), 0);
    });
    assert_eq!(
        raced_renderer,
        Ok(None),
        "a renderer release between scope read and acquire must be refused"
    );
    assert_eq!(
        live_lease_count(),
        0,
        "a lease acquired across renderer release must not survive"
    );

    // 3. Tab removal lands between the scope read and the acquire.
    let raced_removal = manager.hold_downloaded_media_with_race_point(&bob, &bob_ref, t0, || {
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                assert!(manager.remove_signed_out_tab(&bob).await.unwrap());
            });
        });
    });
    assert_eq!(
        raced_removal,
        Ok(None),
        "tab removal between scope read and acquire must be refused"
    );
    assert_eq!(
        live_lease_count(),
        0,
        "a lease acquired for a removed tab must be released immediately"
    );

    // Control: with no concurrent change, the remaining live tab acquires and
    // releases cleanly.
    let held = manager
        .hold_downloaded_media_at(&alice, &alice_ref, t0)
        .expect("within capacity")
        .expect("cached entry");
    assert_eq!(live_lease_count(), 1);
    assert!(manager.release_downloaded_media(&alice, held));
    assert_eq!(live_lease_count(), 0);

    manager.shutdown_all().await;
}

/// #2605 F1 (review at ddf8b2a7): the reducer advances the session epoch and
/// retires the previous epoch's leases *before* the runtime publishes the new
/// snapshot. A hold that reads the old epoch from the still-published snapshot
/// and acquires inside that window must be refused by the live epoch fence,
/// not admitted because the snapshot recheck still matches.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn f1_hold_refused_when_acquire_lands_between_sweep_and_snapshot_publication() {
    use crate::timeline::live_lease_count;
    let _lease_guard = crate::timeline::lease_registry_test_guard_async().await;
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let store = StoreActor::with_backend(
        CredentialStoreBackend::FileDir(FileCredentialStore::new(credentials.path())),
        data.path().to_path_buf(),
    );
    let manager = AccountRuntimeManager::new(
        store,
        SettingsStore::new(data.path()),
        Arc::new(|| Arc::new(crate::native_artifact::NativeArtifactRegistry::new())),
    );
    let alice = manager.selected_tab_id();
    manager
        .bind_authenticated_session(&alice, &session("@fence-alice:example.invalid"))
        .await
        .unwrap();
    let alice_root = manager
        .media_cache_dir_for_tab(&alice)
        .expect("alice cache");
    let alice_ref = seed_cache_entry(&alice_root, 0);
    assert_eq!(live_lease_count(), 0);
    let t0 = std::time::Instant::now();
    let published_epoch = session_epoch(&manager, &alice);

    // The reducer's sweep of the old epoch, with the snapshot not yet
    // republished: the published snapshot still carries `published_epoch`.
    let raced = manager.hold_downloaded_media_with_race_point(&alice, &alice_ref, t0, || {
        crate::timeline::retire_media_cache_session(published_epoch);
        assert_eq!(session_epoch(&manager, &alice), published_epoch);
    });
    assert_eq!(
        raced,
        Ok(None),
        "an acquire after the sweep but before publication must be refused"
    );
    assert_eq!(
        live_lease_count(),
        0,
        "no old-epoch lease may survive the sweep"
    );
    // Neither may a later hold against the unchanged published snapshot.
    assert_eq!(
        manager.hold_downloaded_media_at(&alice, &alice_ref, t0),
        Ok(None)
    );
    assert_eq!(live_lease_count(), 0);

    manager.shutdown_all().await;
}
