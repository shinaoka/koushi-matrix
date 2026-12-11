use std::time::Duration;

use koushi_core::runtime::CoreRuntime;
use koushi_core::settings::SettingsStore;
use koushi_protocol::{AppCommand, CoreCommand};
use koushi_state::{QuickReactionsSettings, SettingsPatch, SettingsPatchScope};

#[test]
fn quick_reactions_persist_across_settings_store_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let store = SettingsStore::new(directory.path());
    store
        .save_patch(&SettingsPatch {
            scope: Some(SettingsPatchScope::App),
            quick_reactions: Some(QuickReactionsSettings {
                reactions: Some(vec![
                    "LGTM".to_owned(),
                    "👍\u{fe0f}".to_owned(),
                    "+1".to_owned(),
                ]),
            }),
            ..Default::default()
        })
        .unwrap();
    drop(store);

    let restored = SettingsStore::new(directory.path()).load().unwrap();
    assert_eq!(
        restored.quick_reactions.reactions,
        Some(vec![
            "LGTM".to_owned(),
            "👍\u{fe0f}".to_owned(),
            "+1".to_owned(),
        ])
    );
}

#[test]
fn update_settings_carries_quick_reactions_into_snapshot_and_restart() {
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
        let request_id = connection.next_request_id();
        let expected = vec!["ship it".to_owned(), "🎉".to_owned()];

        connection
            .command(CoreCommand::App(AppCommand::UpdateSettings {
                request_id,
                patch: SettingsPatch {
                    scope: Some(SettingsPatchScope::App),
                    quick_reactions: Some(QuickReactionsSettings {
                        reactions: Some(expected.clone()),
                    }),
                    ..Default::default()
                },
            }))
            .await
            .expect("quick reactions update command");

        let settled = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let snapshot = connection.snapshot();
                if snapshot.settings.persistence == koushi_state::SettingsPersistenceState::Idle
                    && snapshot.settings.values.quick_reactions.reactions.as_ref()
                        == Some(&expected)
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
        .expect("quick reactions should reach the published snapshot");
        assert_eq!(
            settled.settings.values.quick_reactions.reactions.as_ref(),
            Some(&expected)
        );

        drop(connection);
        core.shutdown().await;

        let restarted = CoreRuntime::start_with_data_dir(data_dir.path().to_owned());
        let mut connection = restarted.attach();
        let loaded = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let snapshot = connection.snapshot();
                if snapshot.settings.persistence == koushi_state::SettingsPersistenceState::Idle
                    && snapshot.settings.values.quick_reactions.reactions.as_ref()
                        == Some(&expected)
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
        .expect("restarted app should load persisted quick reactions");
        assert_eq!(
            loaded.settings.values.quick_reactions.reactions.as_ref(),
            Some(&expected)
        );
        drop(connection);
        restarted.shutdown().await;
    });
}
