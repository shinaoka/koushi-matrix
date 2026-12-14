use std::time::Duration;

use koushi_core::runtime::CoreRuntime;
use koushi_core::settings::{SETTINGS_SCHEMA_VERSION, SettingsStore};
use koushi_protocol::{AppCommand, CoreCommand};
use koushi_state::{SettingsPatch, SettingsPatchScope, WebViewSettings};

#[test]
fn webview_memory_cache_setting_persists_and_broadcasts_updates() {
    let directory = tempfile::tempdir().unwrap();
    let store = SettingsStore::new(directory.path());
    let mut subscription = store.subscribe();
    assert!(subscription.borrow().webview.clear_memory_cache_hourly);

    store
        .save_patch(&SettingsPatch {
            scope: Some(SettingsPatchScope::App),
            webview: Some(WebViewSettings {
                clear_memory_cache_hourly: false,
            }),
            ..Default::default()
        })
        .unwrap();
    assert!(
        !subscription
            .borrow_and_update()
            .webview
            .clear_memory_cache_hourly
    );
    drop(store);

    let restored = SettingsStore::new(directory.path()).load().unwrap();
    assert!(!restored.webview.clear_memory_cache_hourly);
}

#[test]
fn existing_settings_file_without_webview_field_defaults_memory_cache_clear_on() {
    let directory = tempfile::tempdir().unwrap();
    let settings_dir = directory.path().join("settings");
    std::fs::create_dir_all(&settings_dir).unwrap();
    let legacy_json = serde_json::json!({
        "schema_version": SETTINGS_SCHEMA_VERSION,
        "locale": { "language_tag": null, "text_direction": "auto" },
        "appearance": { "theme": "system", "density": "comfortable" },
        "typography": { "font": "inter", "emoji": "system" },
        "keyboard": { "composer_send_shortcut": "enter" },
        "window": { "close_to_tray": true },
        "updates": { "auto_check": true, "include_prereleases": false }
    });
    std::fs::write(
        settings_dir.join("settings.json"),
        serde_json::to_string_pretty(&legacy_json).unwrap(),
    )
    .unwrap();

    let store = SettingsStore::new(directory.path());
    let loaded = store.load().unwrap();
    assert!(loaded.webview.clear_memory_cache_hourly);
    assert!(store.subscribe().borrow().webview.clear_memory_cache_hourly);
}

#[test]
fn existing_settings_file_with_clear_memory_cache_hourly_disabled_stays_disabled() {
    let directory = tempfile::tempdir().unwrap();
    let settings_dir = directory.path().join("settings");
    std::fs::create_dir_all(&settings_dir).unwrap();
    let saved_json = serde_json::json!({
        "schema_version": SETTINGS_SCHEMA_VERSION,
        "locale": { "language_tag": null, "text_direction": "auto" },
        "appearance": { "theme": "system", "density": "comfortable" },
        "typography": { "font": "inter", "emoji": "system" },
        "keyboard": { "composer_send_shortcut": "enter" },
        "window": { "close_to_tray": true },
        "webview": { "clear_memory_cache_hourly": false },
        "updates": { "auto_check": true, "include_prereleases": false }
    });
    std::fs::write(
        settings_dir.join("settings.json"),
        serde_json::to_string_pretty(&saved_json).unwrap(),
    )
    .unwrap();

    let store = SettingsStore::new(directory.path());
    let loaded = store.load().unwrap();
    assert!(!loaded.webview.clear_memory_cache_hourly);
    assert!(!store.subscribe().borrow().webview.clear_memory_cache_hourly);
}

#[test]
fn update_settings_carries_webview_memory_cache_preference_across_restart() {
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_stack_size(2 * 1024 * 1024)
        .enable_all()
        .build()
        .expect("test runtime");

    tokio_runtime.block_on(async {
        let data_dir = tempfile::tempdir().expect("runtime data directory");
        let core = CoreRuntime::start_with_data_dir(data_dir.path().to_owned());
        let mut connection = core.attach();
        assert!(
            connection
                .snapshot()
                .settings
                .values
                .webview
                .clear_memory_cache_hourly
        );

        let request_id = connection.next_request_id();
        connection
            .command(CoreCommand::App(AppCommand::UpdateSettings {
                request_id,
                patch: SettingsPatch {
                    scope: Some(SettingsPatchScope::App),
                    webview: Some(WebViewSettings {
                        clear_memory_cache_hourly: false,
                    }),
                    ..Default::default()
                },
            }))
            .await
            .expect("update_settings command");

        let settled = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let snapshot = connection.snapshot();
                if snapshot.settings.persistence == koushi_state::SettingsPersistenceState::Idle
                    && !snapshot.settings.values.webview.clear_memory_cache_hourly
                {
                    return snapshot;
                }
                connection
                    .next_versioned_snapshot()
                    .await
                    .expect("runtime snapshot stream should remain open");
            }
        })
        .await
        .expect("updated webview setting should reach the published snapshot");
        assert!(!settled.settings.values.webview.clear_memory_cache_hourly);

        drop(connection);
        core.shutdown().await;

        let restarted = CoreRuntime::start_with_data_dir(data_dir.path().to_owned());
        let restarted_conn = restarted.attach();
        assert!(
            !restarted_conn
                .snapshot()
                .settings
                .values
                .webview
                .clear_memory_cache_hourly
        );
        drop(restarted_conn);
        restarted.shutdown().await;
    });
}
