use koushi_state::{
    DEFAULT_QUICK_REACTIONS, MAX_QUICK_REACTIONS, QuickReactionsProfile, QuickReactionsSettings,
    SettingsPatch, SettingsPatchScope, SettingsValues, resolve_quick_reactions_profile,
};

#[test]
fn default_quick_reactions_use_recent_emojis_then_fallback_until_customized() {
    let mut values = SettingsValues::default();
    assert_eq!(values.quick_reactions.reactions, None);

    // Brand-new account with no recent emoji falls back to built-in common defaults.
    let initial = resolve_quick_reactions_profile(&values);
    assert!(!initial.is_customized);
    assert_eq!(
        initial.reactions,
        DEFAULT_QUICK_REACTIONS
            .iter()
            .map(|item| (*item).to_owned())
            .collect::<Vec<_>>()
    );

    // Recent emojis take priority over fallback defaults, without duplicating variation variants.
    values.composer.recent_emojis = vec!["🚀".to_owned(), "👍".to_owned(), "🔥".to_owned()];
    let with_recent = resolve_quick_reactions_profile(&values);
    assert!(!with_recent.is_customized);
    assert_eq!(with_recent.reactions.len(), DEFAULT_QUICK_REACTIONS.len());
    assert_eq!(&with_recent.reactions[..3], ["🚀", "👍", "🔥"]);
    assert!(
        !with_recent.reactions[3..]
            .iter()
            .any(|item| item == "👍\u{fe0f}"),
        "fallback thumbs-up should not duplicate recent bare thumbs-up: {:?}",
        with_recent.reactions
    );

    // Six or more recent emojis fill the entire default quick bar.
    values.composer.recent_emojis = vec![
        "😀".to_owned(),
        "🚀".to_owned(),
        "🔥".to_owned(),
        "💯".to_owned(),
        "🙏".to_owned(),
        "👏".to_owned(),
        "🤔".to_owned(),
    ];
    let full_recent = resolve_quick_reactions_profile(&values);
    assert!(!full_recent.is_customized);
    assert_eq!(
        full_recent.reactions,
        vec!["😀", "🚀", "🔥", "💯", "🙏", "👏"]
    );
}

#[test]
fn custom_quick_reactions_support_custom_text_reorder_remove_canonicalization_and_reset() {
    let mut values = SettingsValues::default();
    values.composer.recent_emojis = vec!["😀".to_owned(), "🚀".to_owned()];

    let mut raw = vec![
        "  LGTM  ".to_owned(),
        "".to_owned(),
        "   ".to_owned(),
        "LGTM".to_owned(),
        "bad\ncontrol".to_owned(),
        "a".repeat(33),
        "+1".to_owned(),
        "👍\u{fe0f}".to_owned(),
    ];
    raw.extend((0..20).map(|index| format!("tag-{index}")));

    values.apply_patch(SettingsPatch {
        scope: Some(SettingsPatchScope::App),
        quick_reactions: Some(QuickReactionsSettings {
            reactions: Some(raw),
        }),
        ..SettingsPatch::default()
    });

    let profile = resolve_quick_reactions_profile(&values);
    assert!(profile.is_customized);
    assert_eq!(profile.reactions.len(), MAX_QUICK_REACTIONS);
    assert_eq!(&profile.reactions[..3], ["LGTM", "+1", "👍\u{fe0f}"]);
    // Account-scoped recent emojis are preserved untouched.
    assert_eq!(values.composer.recent_emojis, vec!["😀", "🚀"]);

    // Reorder and remove via a new patch.
    values.apply_patch(SettingsPatch {
        scope: Some(SettingsPatchScope::App),
        quick_reactions: Some(QuickReactionsSettings {
            reactions: Some(vec!["+1".to_owned(), "LGTM".to_owned()]),
        }),
        ..SettingsPatch::default()
    });
    assert_eq!(
        resolve_quick_reactions_profile(&values),
        QuickReactionsProfile {
            reactions: vec!["+1".to_owned(), "LGTM".to_owned()],
            is_customized: true,
        }
    );

    // Explicit empty custom list is honored (bar shows only the trailing "…" button).
    values.apply_patch(SettingsPatch {
        scope: Some(SettingsPatchScope::App),
        quick_reactions: Some(QuickReactionsSettings {
            reactions: Some(Vec::new()),
        }),
        ..SettingsPatch::default()
    });
    assert_eq!(
        resolve_quick_reactions_profile(&values),
        QuickReactionsProfile {
            reactions: Vec::new(),
            is_customized: true,
        }
    );

    // Resetting to None returns to frequently-used emoji from Rust.
    values.apply_patch(SettingsPatch {
        scope: Some(SettingsPatchScope::App),
        quick_reactions: Some(QuickReactionsSettings { reactions: None }),
        ..SettingsPatch::default()
    });
    let reset = resolve_quick_reactions_profile(&values);
    assert!(!reset.is_customized);
    assert_eq!(&reset.reactions[..2], ["😀", "🚀"]);
}

#[test]
fn quick_reactions_scope_isolation_legacy_backfill_and_debug_redaction() {
    let legacy: SettingsValues = serde_json::from_value(serde_json::json!({
        "locale": { "language_tag": null, "text_direction": "auto" },
        "appearance": { "theme": "system" },
        "typography": { "font": "system", "emoji": "system" },
        "keyboard": { "composer_send_shortcut": "enter" }
    }))
    .expect("legacy settings should backfill quick_reactions");
    assert_eq!(legacy.quick_reactions.reactions, None);

    let mut values = SettingsValues::default();
    let account_patch = SettingsPatch {
        scope: Some(SettingsPatchScope::Account),
        quick_reactions: Some(QuickReactionsSettings {
            reactions: Some(vec!["secret-custom-reaction".to_owned()]),
        }),
        ..SettingsPatch::default()
    };
    assert!(!account_patch.affects_account_settings());
    values.apply_patch(account_patch);
    assert_eq!(
        values.quick_reactions.reactions, None,
        "account-scoped patch must not mutate app-scoped quick reactions"
    );

    values.apply_patch(SettingsPatch {
        scope: Some(SettingsPatchScope::App),
        quick_reactions: Some(QuickReactionsSettings {
            reactions: Some(vec!["private-custom-token".to_owned()]),
        }),
        ..SettingsPatch::default()
    });
    let settings_debug = format!("{values:?}");
    assert!(
        !settings_debug.contains("private-custom-token"),
        "SettingsValues Debug leaked quick reaction value: {settings_debug}"
    );
    let profile_debug = format!("{:?}", resolve_quick_reactions_profile(&values));
    assert!(
        !profile_debug.contains("private-custom-token"),
        "QuickReactionsProfile Debug leaked quick reaction value: {profile_debug}"
    );
}
