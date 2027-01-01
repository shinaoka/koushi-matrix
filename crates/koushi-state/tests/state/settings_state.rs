use koushi_state::{
    AppAction, AppEffect, AppSettingsValues, AppState, AppearanceSettings, ComposerSendShortcut,
    ComposerSettings, DisplaySettings, EmojiPreference, FontPreference, KeyboardSettings,
    LocaleSettings, MediaSettings, NotificationSettings, RoomHistorySettings, RoomListSort,
    RoomSummary, SettingsPatch, SettingsPatchScope, SettingsPersistenceState, SettingsValues,
    TextDirectionPreference, ThemePreference, ThreadListOrder, UiEvent, WebViewSettings,
    WindowSettings, reduce,
};

fn dark_theme_patch() -> SettingsPatch {
    SettingsPatch {
        appearance: Some(AppearanceSettings {
            theme: ThemePreference::Dark,
            ..AppearanceSettings::default()
        }),
        ..SettingsPatch::default()
    }
}

#[test]
fn app_state_carries_default_non_secret_settings() {
    let state = AppState::default();

    assert_eq!(
        state.settings.values.appearance.theme,
        ThemePreference::System
    );
    assert_eq!(
        state.settings.values.keyboard.composer_send_shortcut,
        ComposerSendShortcut::Enter
    );
    assert_eq!(state.settings.values.locale.language_tag, None);
    assert_eq!(
        state.settings.values.locale.text_direction,
        TextDirectionPreference::Auto
    );
    assert_eq!(state.settings.values.typography.font, FontPreference::Inter);
    assert_eq!(
        state.settings.values.typography.emoji,
        EmojiPreference::System
    );
    assert_eq!(
        state.settings.values.notifications,
        NotificationSettings::default()
    );
    assert_eq!(
        state.settings.values.display,
        DisplaySettings {
            code_block_wrap: true,
            hide_redacted: false,
            show_room_and_member_changes: true,
            url_previews_enabled: true,
            encrypted_url_previews_enabled: false,
        }
    );
    assert_eq!(
        state.settings.values.media,
        MediaSettings {
            ..MediaSettings::default()
        }
    );
    assert_eq!(state.settings.persistence, SettingsPersistenceState::Idle);
}

#[test]
fn settings_loaded_replaces_values_without_requiring_a_session() {
    let mut state = AppState::default();
    let values = SettingsValues {
        locale: LocaleSettings {
            language_tag: Some("ja-JP".to_owned()),
            text_direction: TextDirectionPreference::Auto,
        },
        appearance: AppearanceSettings {
            theme: ThemePreference::Light,
            ..AppearanceSettings::default()
        },
        typography: koushi_state::TypographySettings {
            font: FontPreference::Inter,
            emoji: EmojiPreference::TwemojiColr,
        },
        keyboard: KeyboardSettings {
            composer_send_shortcut: ComposerSendShortcut::ModEnter,
        },
        composer: ComposerSettings::default(),
        quick_reactions: koushi_state::QuickReactionsSettings::default(),
        notifications: NotificationSettings {
            desktop_notifications: false,
            sound: false,
            badges: true,
            message_previews: false,
            send_read_receipts: true,
            send_typing_notifications: true,
        },
        display: DisplaySettings {
            code_block_wrap: false,
            hide_redacted: true,
            show_room_and_member_changes: true,
            url_previews_enabled: true,
            encrypted_url_previews_enabled: true,
        },
        delivery: Box::default(),
        media: MediaSettings {
            ..MediaSettings::default()
        },
        gif_picker: Default::default(),
        thread_list_order: ThreadListOrder::LatestReply,
        room_list_sort: RoomListSort::Activity,
        search_crawler: koushi_state::SearchCrawlerSettings::default(),
        sidebar: koushi_state::SidebarSettings::default(),
        window: WindowSettings::default(),
        webview: WebViewSettings::default(),
        room_history: RoomHistorySettings::default(),
        updates: Default::default(),
        mcp: Default::default(),
        agent_accounts: Default::default(),
        legacy_frontend_preferences_imported: false,
    };

    let effects = reduce(
        &mut state,
        AppAction::SettingsLoaded {
            values: values.clone(),
        },
    );

    assert_eq!(state.settings.values, values);
    assert_eq!(
        effects,
        vec![
            AppEffect::EmitUiEvent(UiEvent::SettingsChanged),
            AppEffect::EmitUiEvent(UiEvent::RoomListChanged),
        ]
    );
}

#[test]
fn settings_values_deserialize_empty_display_as_default() {
    let values = serde_json::from_str::<SettingsValues>(
        r#"{
  "locale": { "language_tag": null, "text_direction": "auto" },
  "appearance": { "theme": "system" },
  "typography": { "font": "system", "emoji": "system" },
  "keyboard": { "composer_send_shortcut": "enter" },
  "notifications": { "desktop_notifications": true, "sound": true, "badges": true },
  "display": {}
}
"#,
    )
    .expect("empty display object should deserialize");

    assert_eq!(values.display, DisplaySettings::default());
}

/// A settings file written before #2041 has no key for the preference, and the
/// reader keeps seeing state changes: the default is on. #2166: a deleted
/// message likewise keeps its placeholder, so a missing `hide_redacted` is off.
#[test]
fn settings_values_deserialize_legacy_display_without_hide_redacted_as_default_off() {
    let values = serde_json::from_str::<SettingsValues>(
        r#"{
  "locale": { "language_tag": null, "text_direction": "auto" },
  "appearance": { "theme": "system" },
  "typography": { "font": "system", "emoji": "system" },
  "keyboard": { "composer_send_shortcut": "enter" },
  "notifications": { "desktop_notifications": true, "sound": true, "badges": true },
  "display": { "code_block_wrap": false }
}
"#,
    )
    .expect("legacy display object should deserialize");

    assert_eq!(
        values.display,
        DisplaySettings {
            code_block_wrap: false,
            hide_redacted: false,
            show_room_and_member_changes: true,
            url_previews_enabled: true,
            encrypted_url_previews_enabled: false,
        }
    );
    assert!(
        values.display.show_room_and_member_changes,
        "#2041: a file without the key keeps room and member changes visible"
    );
}

/// #2041: the preference is an app-scoped display setting, so it reaches both
/// the stored values and the projection the settings panel reads.
#[test]
fn show_room_and_member_changes_patch_is_rust_owned_and_persisted() {
    let mut state = AppState::default();
    let display_settings = DisplaySettings {
        show_room_and_member_changes: false,
        ..DisplaySettings::default()
    };

    let effects = reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 91,
            patch: SettingsPatch {
                display: Some(display_settings.clone()),
                ..SettingsPatch::default()
            },
        },
    );

    assert!(!state.settings.values.display.show_room_and_member_changes);
    assert!(
        !state
            .settings
            .values
            .app_settings()
            .display
            .show_room_and_member_changes
    );
    assert_eq!(
        state.settings.persistence,
        SettingsPersistenceState::Saving { request_id: 91 }
    );
    assert_eq!(
        effects,
        vec![
            AppEffect::PersistSettings {
                request_id: 91,
                values: state.settings.values.clone(),
                patch: Box::new(SettingsPatch {
                    display: Some(display_settings),
                    ..SettingsPatch::default()
                }),
            },
            AppEffect::EmitUiEvent(UiEvent::SettingsChanged),
        ]
    );
}

#[test]
fn display_settings_deserialize_legacy_without_url_previews_as_defaults() {
    let display = serde_json::from_str::<DisplaySettings>(
        r#"{ "code_block_wrap": true, "hide_redacted": false }"#,
    )
    .expect("legacy display object should deserialize");

    assert!(display.url_previews_enabled);
    assert!(!display.encrypted_url_previews_enabled);
}

#[test]
fn display_settings_deserialize_preserves_explicit_encrypted_url_preview_opt_in() {
    let display = serde_json::from_str::<DisplaySettings>(
        r#"{ "code_block_wrap": true, "hide_redacted": true, "url_previews_enabled": true, "encrypted_url_previews_enabled": true }"#,
    )
    .expect("display object with explicit opt-in should deserialize");

    assert!(display.encrypted_url_previews_enabled);
}

#[test]
fn settings_values_deserialize_legacy_without_media_as_default_ask() {
    let values = serde_json::from_str::<SettingsValues>(
        r#"{
  "locale": { "language_tag": null, "text_direction": "auto" },
  "appearance": { "theme": "system" },
  "typography": { "font": "system", "emoji": "system" },
  "keyboard": { "composer_send_shortcut": "enter" },
  "notifications": { "desktop_notifications": true, "sound": true, "badges": true },
  "display": { "code_block_wrap": true, "hide_redacted": false }
}
"#,
    )
    .expect("legacy settings without media should deserialize");

    assert_eq!(
        values.media,
        MediaSettings {
            ..MediaSettings::default()
        }
    );
}

#[test]
fn settings_values_deserialize_legacy_without_composer_as_default_math_on() {
    let values = serde_json::from_str::<SettingsValues>(
        r#"{
  "locale": { "language_tag": null, "text_direction": "auto" },
  "appearance": { "theme": "system" },
  "typography": { "font": "system", "emoji": "system" },
  "keyboard": { "composer_send_shortcut": "enter" },
  "notifications": { "desktop_notifications": true, "sound": true, "badges": true },
  "display": { "code_block_wrap": true, "hide_redacted": true },
  "media": {},
  "timeline": { "auto_load_older_messages": true, "thread_root_order": { "kind": "rootEvent" } }
}
"#,
    )
    .expect("legacy settings without composer should deserialize");

    assert_eq!(
        values.composer,
        ComposerSettings {
            math_mode: true,
            ..ComposerSettings::default()
        }
    );
}

#[test]
fn notification_settings_patch_is_rust_owned_and_persisted() {
    let mut state = AppState::default();
    let notification_settings = NotificationSettings {
        desktop_notifications: false,
        sound: false,
        badges: false,
        message_previews: true,
        send_read_receipts: false,
        send_typing_notifications: false,
    };

    let effects = reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 77,
            patch: SettingsPatch {
                notifications: Some(notification_settings.clone()),
                ..SettingsPatch::default()
            },
        },
    );

    assert_eq!(state.settings.values.notifications, notification_settings);
    assert_eq!(
        state.settings.persistence,
        SettingsPersistenceState::Saving { request_id: 77 }
    );
    assert_eq!(
        effects,
        vec![
            AppEffect::PersistSettings {
                request_id: 77,
                values: state.settings.values.clone(),
                patch: Box::new(SettingsPatch {
                    notifications: Some(notification_settings.clone()),
                    ..SettingsPatch::default()
                }),
            },
            AppEffect::EmitUiEvent(UiEvent::SettingsChanged),
        ]
    );
}

#[test]
fn code_block_wrap_patch_is_rust_owned_and_persisted() {
    let mut state = AppState::default();
    let display_settings = DisplaySettings {
        code_block_wrap: false,
        hide_redacted: false,
        show_room_and_member_changes: true,
        url_previews_enabled: true,
        encrypted_url_previews_enabled: false,
    };

    let effects = reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 78,
            patch: SettingsPatch {
                display: Some(display_settings.clone()),
                ..SettingsPatch::default()
            },
        },
    );

    assert_eq!(state.settings.values.display, display_settings);
    assert_eq!(
        state.settings.persistence,
        SettingsPersistenceState::Saving { request_id: 78 }
    );
    assert_eq!(
        effects,
        vec![
            AppEffect::PersistSettings {
                request_id: 78,
                values: state.settings.values.clone(),
                patch: Box::new(SettingsPatch {
                    display: Some(display_settings.clone()),
                    ..SettingsPatch::default()
                }),
            },
            AppEffect::EmitUiEvent(UiEvent::SettingsChanged),
        ]
    );
}

#[test]
fn hide_redacted_patch_is_rust_owned_and_persisted() {
    let mut state = AppState::default();
    let display_settings = DisplaySettings {
        code_block_wrap: true,
        hide_redacted: true,
        show_room_and_member_changes: true,
        url_previews_enabled: true,
        encrypted_url_previews_enabled: false,
    };

    let effects = reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 79,
            patch: SettingsPatch {
                display: Some(display_settings.clone()),
                ..SettingsPatch::default()
            },
        },
    );

    assert_eq!(state.settings.values.display, display_settings);
    assert_eq!(
        state.settings.persistence,
        SettingsPersistenceState::Saving { request_id: 79 }
    );
    assert_eq!(
        effects,
        vec![
            AppEffect::PersistSettings {
                request_id: 79,
                values: state.settings.values.clone(),
                patch: Box::new(SettingsPatch {
                    display: Some(display_settings.clone()),
                    ..SettingsPatch::default()
                }),
            },
            AppEffect::EmitUiEvent(UiEvent::SettingsChanged),
        ]
    );
}

#[test]
fn composer_math_mode_patch_is_rust_owned_and_persisted() {
    let mut state = AppState::default();
    let composer_settings = ComposerSettings {
        math_mode: false,
        ..ComposerSettings::default()
    };

    let effects = reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 82,
            patch: SettingsPatch {
                composer: Some(composer_settings.clone()),
                ..SettingsPatch::default()
            },
        },
    );

    assert_eq!(state.settings.values.composer, composer_settings);
    assert_eq!(
        state.settings.persistence,
        SettingsPersistenceState::Saving { request_id: 82 }
    );
    assert_eq!(
        effects,
        vec![
            AppEffect::PersistSettings {
                request_id: 82,
                values: state.settings.values.clone(),
                patch: Box::new(SettingsPatch {
                    composer: Some(composer_settings.clone()),
                    ..SettingsPatch::default()
                }),
            },
            AppEffect::EmitUiEvent(UiEvent::SettingsChanged),
        ]
    );
}

#[test]
fn image_upload_compression_patch_is_rust_owned_and_persisted() {
    let mut state = AppState::default();
    let media_settings = MediaSettings {
        ..MediaSettings::default()
    };

    let effects = reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 80,
            patch: SettingsPatch {
                media: Some(media_settings.clone()),
                ..SettingsPatch::default()
            },
        },
    );

    assert_eq!(state.settings.values.media, media_settings);
    assert_eq!(
        state.settings.persistence,
        SettingsPersistenceState::Saving { request_id: 80 }
    );
    assert_eq!(
        effects,
        vec![
            AppEffect::PersistSettings {
                request_id: 80,
                values: state.settings.values.clone(),
                patch: Box::new(SettingsPatch {
                    media: Some(media_settings.clone()),
                    ..SettingsPatch::default()
                }),
            },
            AppEffect::EmitUiEvent(UiEvent::SettingsChanged),
        ]
    );
}

#[test]
fn settings_update_is_optimistic_and_emits_a_persist_effect() {
    let mut state = AppState::default();

    let effects = reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 42,
            patch: dark_theme_patch(),
        },
    );

    assert_eq!(
        state.settings.values.appearance.theme,
        ThemePreference::Dark
    );
    assert_eq!(
        state.settings.persistence,
        SettingsPersistenceState::Saving { request_id: 42 }
    );
    assert_eq!(
        effects,
        vec![
            AppEffect::PersistSettings {
                request_id: 42,
                values: state.settings.values.clone(),
                patch: Box::new(dark_theme_patch()),
            },
            AppEffect::EmitUiEvent(UiEvent::SettingsChanged),
        ]
    );
}

#[test]
fn thread_list_ordering_setting_defaults_to_latest_reply() {
    let values = SettingsValues::default();
    assert_eq!(values.thread_list_order, ThreadListOrder::LatestReply);
}

#[test]
fn room_list_sort_setting_defaults_to_recent_and_still_reads_activity_and_locale() {
    let values = SettingsValues::default();
    // #542: recent conversation order is the product default; `Activity` is
    // retained for a settings document an older build persisted.
    assert_eq!(values.room_list_sort, RoomListSort::RecentFirst);

    let mut state = AppState::default();
    reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 90,
            patch: SettingsPatch {
                room_list_sort: Some(RoomListSort::RecentFirst),
                thread_list_order: Some(ThreadListOrder::RootChronology),
                ..SettingsPatch::default()
            },
        },
    );
    assert_eq!(
        state.settings.values.room_list_sort,
        RoomListSort::RecentFirst
    );
    assert_eq!(
        state.settings.values.thread_list_order,
        ThreadListOrder::RootChronology
    );
}

#[test]
fn settings_persist_settle_requires_matching_request_id() {
    let mut state = AppState::default();

    reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 7,
            patch: dark_theme_patch(),
        },
    );

    let stale = reduce(&mut state, AppAction::SettingsPersisted { request_id: 999 });
    assert_eq!(stale, Vec::new());
    assert_eq!(
        state.settings.persistence,
        SettingsPersistenceState::Saving { request_id: 7 }
    );

    let matched = reduce(&mut state, AppAction::SettingsPersisted { request_id: 7 });
    assert_eq!(state.settings.persistence, SettingsPersistenceState::Idle);
    assert_eq!(
        matched,
        vec![AppEffect::EmitUiEvent(UiEvent::SettingsChanged)]
    );
}

#[test]
fn settings_load_and_persist_failures_are_private_data_free() {
    let mut state = AppState::default();

    reduce(
        &mut state,
        AppAction::SettingsLoadFailed {
            message: "settings file is corrupt".to_owned(),
        },
    );
    assert_eq!(state.settings.values, SettingsValues::default());
    assert_eq!(state.errors[0].code, "settings_load_failed");
    assert!(!state.errors[0].message.contains("@"));

    reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 3,
            patch: dark_theme_patch(),
        },
    );
    reduce(
        &mut state,
        AppAction::SettingsPersistFailed {
            request_id: 3,
            message: "settings file could not be saved".to_owned(),
        },
    );
    assert_eq!(state.settings.persistence, SettingsPersistenceState::Idle);
    assert!(
        state
            .errors
            .iter()
            .any(|error| error.code == "settings_persist_failed")
    );
}

fn test_room(room_id: &str, display_name: &str, activity_timestamp_ms: u64) -> RoomSummary {
    RoomSummary {
        display_name_placeholder: None,
        display_label_placeholder: None,
        room_id: room_id.to_owned(),
        display_name: display_name.to_owned(),
        display_label: display_name.to_owned(),
        original_display_label: display_name.to_owned(),
        avatar: None,
        is_dm: false,
        dm_user_ids: Vec::new(),
        tags: koushi_state::RoomTags::default(),
        unread_count: 0,
        notification_count: 0,
        highlight_count: 0,
        thread_unread_count: 0,
        thread_highlight_count: 0,
        marked_unread: false,
        recency_stamp: Some(activity_timestamp_ms),
        conversation_activity: Some(koushi_state::ConversationActivity {
            timestamp_ms: activity_timestamp_ms,
            source: koushi_state::ConversationActivitySource::Message,
        }),
        latest_event: None,
        parent_space_ids: Vec::new(),
        dm_space_ids: Vec::new(),
        is_encrypted: false,
        joined_members: 0,
    }
}

#[test]
fn settings_loaded_recomputes_room_list_projection_and_sorts_open_threads() {
    let mut state = AppState {
        rooms: vec![
            test_room("!alpha:example.invalid", "Alpha", 100),
            test_room("!beta:example.invalid", "Beta", 200),
        ]
        .into(),
        threads_list: koushi_state::ThreadsListState::Open {
            room_id: "!alpha:example.invalid".to_owned(),
            request_id: 1,
            items: vec![
                koushi_state::ThreadsListItem {
                    root_preview_formulas: Vec::new(),
                    latest_preview_formulas: Vec::new(),
                    room_id: "room-a".to_owned(),
                    root_event_id: "$latest:example.invalid".to_owned(),
                    root_sender: "@bob:example.invalid".to_owned(),
                    root_sender_label: None,
                    root_body_preview: None,
                    root_timestamp_ms: Some(200),
                    latest_event_id: Some("$latest:example.invalid".to_owned()),
                    latest_sender: Some("@bob:example.invalid".to_owned()),
                    latest_sender_label: None,
                    latest_body_preview: None,
                    latest_timestamp_ms: Some(200),
                    reply_count: 0,
                    unread_count: 0,
                },
                koushi_state::ThreadsListItem {
                    root_preview_formulas: Vec::new(),
                    latest_preview_formulas: Vec::new(),
                    room_id: "room-a".to_owned(),
                    root_event_id: "$older:example.invalid".to_owned(),
                    root_sender: "@bob:example.invalid".to_owned(),
                    root_sender_label: None,
                    root_body_preview: None,
                    root_timestamp_ms: Some(100),
                    latest_event_id: Some("$older:example.invalid".to_owned()),
                    latest_sender: Some("@bob:example.invalid".to_owned()),
                    latest_sender_label: None,
                    latest_body_preview: None,
                    latest_timestamp_ms: Some(100),
                    reply_count: 0,
                    unread_count: 0,
                },
            ],
            is_paginating: false,
            end_reached: true,
        },
        ..Default::default()
    };

    let values = SettingsValues {
        room_list_sort: RoomListSort::NormalLocale,
        thread_list_order: ThreadListOrder::RootChronology,
        ..SettingsValues::default()
    };
    let effects = reduce(
        &mut state,
        AppAction::SettingsLoaded {
            values: values.clone(),
        },
    );

    assert_eq!(state.settings.values, values);
    assert!(
        effects.contains(&AppEffect::EmitUiEvent(UiEvent::RoomListChanged)),
        "expected RoomListChanged after settings load"
    );
    assert!(
        effects.contains(&AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged)),
        "expected ThreadsListChanged after settings load"
    );
    assert_eq!(
        state
            .room_list
            .items
            .iter()
            .map(|item| item.room_id.clone())
            .collect::<Vec<_>>(),
        vec!["!alpha:example.invalid", "!beta:example.invalid"]
    );
    assert_eq!(
        state
            .threads_list
            .items()
            .iter()
            .map(|item| item.root_event_id.clone())
            .collect::<Vec<_>>(),
        vec!["$older:example.invalid", "$latest:example.invalid"]
    );
}

#[test]
fn settings_update_recomputes_room_list_projection_and_resorts_open_threads() {
    let mut state = AppState {
        rooms: vec![
            test_room("!alpha:example.invalid", "Alpha", 100),
            test_room("!beta:example.invalid", "Beta", 200),
        ]
        .into(),
        threads_list: koushi_state::ThreadsListState::Open {
            room_id: "!alpha:example.invalid".to_owned(),
            request_id: 1,
            items: vec![
                koushi_state::ThreadsListItem {
                    root_preview_formulas: Vec::new(),
                    latest_preview_formulas: Vec::new(),
                    room_id: "room-a".to_owned(),
                    root_event_id: "$latest:example.invalid".to_owned(),
                    root_sender: "@bob:example.invalid".to_owned(),
                    root_sender_label: None,
                    root_body_preview: None,
                    root_timestamp_ms: Some(200),
                    latest_event_id: Some("$latest:example.invalid".to_owned()),
                    latest_sender: Some("@bob:example.invalid".to_owned()),
                    latest_sender_label: None,
                    latest_body_preview: None,
                    latest_timestamp_ms: Some(200),
                    reply_count: 0,
                    unread_count: 0,
                },
                koushi_state::ThreadsListItem {
                    root_preview_formulas: Vec::new(),
                    latest_preview_formulas: Vec::new(),
                    room_id: "room-a".to_owned(),
                    root_event_id: "$older:example.invalid".to_owned(),
                    root_sender: "@bob:example.invalid".to_owned(),
                    root_sender_label: None,
                    root_body_preview: None,
                    root_timestamp_ms: Some(100),
                    latest_event_id: Some("$older:example.invalid".to_owned()),
                    latest_sender: Some("@bob:example.invalid".to_owned()),
                    latest_sender_label: None,
                    latest_body_preview: None,
                    latest_timestamp_ms: Some(100),
                    reply_count: 0,
                    unread_count: 0,
                },
            ],
            is_paginating: false,
            end_reached: true,
        },
        ..Default::default()
    };

    reduce(
        &mut state,
        AppAction::SettingsLoaded {
            values: SettingsValues::default(),
        },
    );
    assert_eq!(
        state
            .room_list
            .items
            .iter()
            .map(|item| item.room_id.clone())
            .collect::<Vec<_>>(),
        vec!["!beta:example.invalid", "!alpha:example.invalid"]
    );

    let effects = reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 42,
            patch: SettingsPatch {
                room_list_sort: Some(RoomListSort::NormalLocale),
                thread_list_order: Some(ThreadListOrder::RootChronology),
                ..SettingsPatch::default()
            },
        },
    );

    assert!(
        effects.contains(&AppEffect::EmitUiEvent(UiEvent::RoomListChanged)),
        "expected RoomListChanged after sort settings update"
    );
    assert!(
        effects.contains(&AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged)),
        "expected ThreadsListChanged after thread order settings update"
    );
    assert_eq!(
        state
            .room_list
            .items
            .iter()
            .map(|item| item.room_id.clone())
            .collect::<Vec<_>>(),
        vec!["!alpha:example.invalid", "!beta:example.invalid"]
    );
    assert_eq!(
        state
            .threads_list
            .items()
            .iter()
            .map(|item| item.root_event_id.clone())
            .collect::<Vec<_>>(),
        vec!["$older:example.invalid", "$latest:example.invalid"]
    );
}

#[test]
fn settings_update_without_sort_changes_does_not_emit_room_or_threads_list_events() {
    let mut state = AppState {
        rooms: vec![
            test_room("!alpha:example.invalid", "Alpha", 100),
            test_room("!beta:example.invalid", "Beta", 200),
        ]
        .into(),
        ..Default::default()
    };

    reduce(
        &mut state,
        AppAction::SettingsLoaded {
            values: SettingsValues::default(),
        },
    );

    let effects = reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 43,
            patch: SettingsPatch {
                appearance: Some(AppearanceSettings {
                    theme: ThemePreference::Dark,
                    ..AppearanceSettings::default()
                }),
                ..SettingsPatch::default()
            },
        },
    );

    assert!(
        !effects.contains(&AppEffect::EmitUiEvent(UiEvent::RoomListChanged)),
        "expected no RoomListChanged when sort is unchanged"
    );
    assert!(
        !effects.contains(&AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged)),
        "expected no ThreadsListChanged when order is unchanged"
    );
}

#[test]
fn close_to_tray_defaults_on_persists_and_backfills_for_legacy_stores() {
    // Default is close-to-hide enabled (overview.md, "Desktop Window Lifecycle
    // And Tray").
    let mut state = AppState::default();
    assert!(state.settings.values.window.close_to_tray);
    assert_eq!(state.settings.values.window, WindowSettings::default());

    // Opting out is a normal settings patch; the reducer persists the whole
    // value set, so persistence needs no dedicated transport.
    let effects = reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 805,
            patch: SettingsPatch {
                window: Some(WindowSettings {
                    close_to_tray: false,
                    ..Default::default()
                }),
                ..SettingsPatch::default()
            },
        },
    );
    assert!(!state.settings.values.window.close_to_tray);
    assert!(effects.iter().any(|effect| matches!(
        effect,
        AppEffect::PersistSettings { request_id: 805, values, .. }
            if !values.window.close_to_tray
    )));

    // Whole-SettingsValues serde is the persistence format, so the opted-out
    // choice survives a save/load round trip.
    let json =
        serde_json::to_string(&state.settings.values).expect("settings values should serialize");
    let restored =
        serde_json::from_str::<SettingsValues>(&json).expect("settings values should deserialize");
    assert!(!restored.window.close_to_tray);

    // A settings file written before the section existed picks up the default.
    let legacy = serde_json::from_str::<SettingsValues>(
        r#"{
          "locale": {"language_tag": null, "text_direction": "auto"},
          "appearance": {"theme": "system"},
          "typography": {"font": "system", "emoji": "system", "density": "comfortable"},
          "keyboard": {"composer_send_shortcut": "enter"}
        }"#,
    )
    .expect("legacy settings should deserialize");
    assert!(legacy.window.close_to_tray);
}

#[test]
fn clear_webkit_memory_cache_hourly_defaults_on_persists_and_backfills_for_legacy_stores() {
    let mut state = AppState::default();
    assert!(state.settings.values.webview.clear_memory_cache_hourly);
    assert_eq!(state.settings.values.webview, WebViewSettings::default());

    let effects = reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 806,
            patch: SettingsPatch {
                webview: Some(WebViewSettings {
                    clear_memory_cache_hourly: false,
                }),
                ..SettingsPatch::default()
            },
        },
    );
    assert!(!state.settings.values.webview.clear_memory_cache_hourly);
    assert!(effects.iter().any(|effect| matches!(
        effect,
        AppEffect::PersistSettings { request_id: 806, values, .. }
            if !values.webview.clear_memory_cache_hourly
    )));

    let json =
        serde_json::to_string(&state.settings.values).expect("settings values should serialize");
    let restored =
        serde_json::from_str::<SettingsValues>(&json).expect("settings values should deserialize");
    assert!(!restored.webview.clear_memory_cache_hourly);

    let legacy = serde_json::from_str::<SettingsValues>(
        r#"{
          "locale": {"language_tag": null, "text_direction": "auto"},
          "appearance": {"theme": "system"},
          "typography": {"font": "system", "emoji": "system", "density": "comfortable"},
          "keyboard": {"composer_send_shortcut": "enter"}
        }"#,
    )
    .expect("legacy settings should deserialize");
    assert!(legacy.webview.clear_memory_cache_hourly);

    let empty_section = serde_json::from_str::<WebViewSettings>(r#"{}"#)
        .expect("empty webview settings object should default on");
    assert!(empty_section.clear_memory_cache_hourly);
}

#[test]
fn inactive_room_history_capacity_defaults_migrates_and_clamps() {
    // #2614: Rust owns the setting, its default and its supported range.
    let mut state = AppState::default();
    assert_eq!(
        state.settings.values.room_history.inactive_room_capacity,
        20
    );
    assert_eq!(
        state.settings.values.app_settings().room_history,
        RoomHistorySettings::default()
    );

    let effects = reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 2614,
            patch: SettingsPatch {
                scope: Some(SettingsPatchScope::App),
                room_history: Some(RoomHistorySettings {
                    inactive_room_capacity: 0,
                }),
                ..SettingsPatch::default()
            },
        },
    );
    // #2615: the limit is committed-only; the snapshot keeps the previous
    // effective value until the write succeeds.
    assert_eq!(
        state.settings.values.room_history.inactive_room_capacity,
        20
    );
    assert!(effects.iter().any(|effect| matches!(
        effect,
        AppEffect::PersistSettings { request_id: 2614, values, .. }
            if values.room_history.inactive_room_capacity == 0
    )));
    let _ = reduce(
        &mut state,
        AppAction::RoomHistoryCommitted {
            room_history: RoomHistorySettings {
                inactive_room_capacity: 0,
            },
        },
    );
    assert_eq!(state.settings.values.room_history.inactive_room_capacity, 0);

    // A patch above the supported maximum is clamped in Rust.
    let _ = reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 2615,
            patch: SettingsPatch {
                scope: Some(SettingsPatchScope::App),
                room_history: Some(RoomHistorySettings {
                    inactive_room_capacity: 5_000,
                }),
                ..SettingsPatch::default()
            },
        },
    );
    assert_eq!(state.settings.values.room_history.inactive_room_capacity, 0);
    let _ = reduce(
        &mut state,
        AppAction::RoomHistoryCommitted {
            room_history: RoomHistorySettings {
                inactive_room_capacity: 5_000,
            },
        },
    );
    assert_eq!(
        state.settings.values.room_history.inactive_room_capacity,
        RoomHistorySettings::MAX_INACTIVE_ROOM_CAPACITY
    );

    // An account-scoped patch never changes this app-scope setting.
    let _ = reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 2616,
            patch: SettingsPatch {
                scope: Some(SettingsPatchScope::Account),
                room_history: Some(RoomHistorySettings {
                    inactive_room_capacity: 3,
                }),
                ..SettingsPatch::default()
            },
        },
    );
    assert_eq!(
        state.settings.values.room_history.inactive_room_capacity,
        200
    );

    // Persistence round trip.
    let json = serde_json::to_string(&state.settings.values.app_settings()).unwrap();
    let restored = serde_json::from_str::<AppSettingsValues>(&json).unwrap();
    assert_eq!(restored.room_history.inactive_room_capacity, 200);

    // Missing, malformed and out-of-range stored values migrate.
    let legacy = serde_json::from_str::<AppSettingsValues>(r#"{}"#).unwrap();
    assert_eq!(legacy.room_history.inactive_room_capacity, 20);
    for (stored, expected) in [
        (r#"{"room_history": {}}"#, 20),
        (r#"{"room_history": null}"#, 20),
        (
            r#"{"room_history": {"inactive_room_capacity": "many"}}"#,
            20,
        ),
        (r#"{"room_history": {"inactive_room_capacity": -1}}"#, 20),
        (r#"{"room_history": {"inactive_room_capacity": 7}}"#, 7),
        (
            r#"{"room_history": {"inactive_room_capacity": 99999999999}}"#,
            200,
        ),
    ] {
        let values = serde_json::from_str::<AppSettingsValues>(stored).unwrap();
        assert_eq!(
            values.room_history.inactive_room_capacity, expected,
            "{stored}"
        );
        let values = serde_json::from_str::<SettingsValues>(&format!(
            r#"{{"locale": {{"language_tag": null, "text_direction": "auto"}},
                "appearance": {{"theme": "system"}},
                "typography": {{"font": "system", "emoji": "system", "density": "comfortable"}},
                "keyboard": {{"composer_send_shortcut": "enter"}},
                {}"#,
            &stored[1..]
        ))
        .unwrap();
        assert_eq!(
            values.room_history.inactive_room_capacity, expected,
            "{stored}"
        );
    }
}

#[test]
fn sign_out_preserves_app_level_settings_for_the_next_save() {
    // #1057: settings.json is app-level, not account-scoped. Signing out must
    // not reset the in-memory values, or the next whole-struct save would
    // overwrite the saved language (and every other preference) with defaults.
    let mut state = AppState {
        session: koushi_state::SessionState::Ready(koushi_state::SessionInfo {
            homeserver: "https://matrix.example.org".to_owned(),
            user_id: "@user:example.invalid".to_owned(),
            device_id: "DEVICE".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        ..AppState::default()
    };
    let loaded = SettingsValues {
        locale: LocaleSettings {
            language_tag: Some("ja-JP".to_owned()),
            text_direction: TextDirectionPreference::Auto,
        },
        appearance: AppearanceSettings {
            theme: ThemePreference::Dark,
            ..AppearanceSettings::default()
        },
        ..SettingsValues::default()
    };
    reduce(
        &mut state,
        AppAction::SettingsLoaded {
            values: loaded.clone(),
        },
    );

    reduce(&mut state, AppAction::LogoutRequested);
    reduce(&mut state, AppAction::LogoutFinished);

    assert!(matches!(
        state.session,
        koushi_state::SessionState::SignedOut
    ));
    assert_eq!(state.settings.values, loaded);
    assert_eq!(
        koushi_state::resolve_catalog_locale(&state.settings.values.locale),
        koushi_state::CatalogLocale::Ja
    );

    let effects = reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 7,
            patch: SettingsPatch {
                appearance: Some(AppearanceSettings {
                    theme: ThemePreference::Dark,
                    density: koushi_state::DisplayDensity::Comfortable,
                }),
                ..SettingsPatch::default()
            },
        },
    );

    let persisted = effects
        .iter()
        .find_map(|effect| match effect {
            AppEffect::PersistSettings { values, .. } => Some(values),
            _ => None,
        })
        .expect("settings update persists");
    assert_eq!(persisted.locale.language_tag.as_deref(), Some("ja-JP"));
    assert_eq!(persisted.appearance.theme, ThemePreference::Dark);
    assert_eq!(
        persisted.appearance.density,
        koushi_state::DisplayDensity::Comfortable
    );
}

#[test]
fn retired_thread_placement_is_ignored_when_loading_and_saving_settings() {
    for order in ["latestReply", "rootEvent"] {
        let mut stored = serde_json::to_value(koushi_state::AppSettingsValues::default()).unwrap();
        stored["timeline"] = serde_json::json!({
            "thread_root_order": {"kind": order},
            "auto_load_older_messages": false
        });
        let restored: koushi_state::AppSettingsValues = serde_json::from_value(stored).unwrap();
        let saved = serde_json::to_value(restored).unwrap();
        assert!(saved.get("timeline").is_none());
    }
}

/// #2166: hiding deleted messages is opt-in. A fresh install and a file with no
/// key leave the placeholder; an explicit stored value is read back verbatim
/// (the one-time reset of the retired default is the settings store's schema
/// migration, not the deserializer's).
#[test]
fn hide_redacted_is_opt_in_and_an_explicit_value_deserializes_verbatim() {
    assert!(!DisplaySettings::default().hide_redacted);
    assert!(
        !serde_json::from_str::<DisplaySettings>("{}")
            .expect("empty display")
            .hide_redacted
    );
    assert!(
        serde_json::from_str::<DisplaySettings>(r#"{ "hide_redacted": true }"#)
            .expect("explicit true")
            .hide_redacted
    );
}
