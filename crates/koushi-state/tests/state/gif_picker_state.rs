use koushi_state::{
    AppAction, AppEffect, AppState, GifContentRating, GifPickerFailureKind, GifPickerKeyMutation,
    GifPickerSearchState, GifPickerSettings, GifProviderKind, GifQueryKind, GifRemoteMediaState,
    GifSearchResult, MAX_GIF_PICKER_MEDIA_CACHE_ENTRIES, SettingsPatch, UiEvent, reduce,
};

fn sample_result(id: &str) -> GifSearchResult {
    GifSearchResult {
        id: id.to_owned(),
        title: "Synthetic GIF Title".to_owned(),
        media_url: format!("https://media.giphy.com/media/{id}/giphy.gif"),
        preview_url: format!("https://media.giphy.com/media/{id}/200w.gif"),
        width: 480,
        height: 270,
        preview_width: 200,
        preview_height: 112,
    }
}

fn enable_gif_picker(state: &mut AppState) {
    let _ = reduce(
        state,
        AppAction::SettingsUpdateRequested {
            request_id: 1,
            patch: SettingsPatch {
                gif_picker: Some(GifPickerSettings {
                    enabled: true,
                    provider: GifProviderKind::Giphy,
                    rating: GifContentRating::Pg,
                }),
                ..Default::default()
            },
        },
    );
}

#[test]
fn gif_picker_is_disabled_by_default_and_rejects_queries_when_off() {
    let mut state = AppState::default();
    assert!(!state.settings.values.gif_picker.enabled);
    assert_eq!(
        state.settings.values.gif_picker.provider,
        GifProviderKind::Giphy
    );
    assert_eq!(
        state.settings.values.gif_picker.rating,
        GifContentRating::Pg
    );
    assert!(!state.gif_picker.api_key_configured);

    let effects = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 10,
            query_kind: GifQueryKind::Trending,
        },
    );
    assert!(effects.contains(&AppEffect::EmitUiEvent(UiEvent::GifPickerChanged)));
    assert_eq!(
        state.gif_picker.search,
        GifPickerSearchState::Failed {
            request_id: 10,
            query_kind: GifQueryKind::Trending,
            failure_kind: GifPickerFailureKind::Disabled,
        }
    );

    let media_effects = reduce(
        &mut state,
        AppAction::GifRemoteMediaRequested {
            url: "https://media.giphy.com/media/abc/giphy.gif".to_owned(),
        },
    );
    assert!(media_effects.is_empty());
    assert!(state.gif_picker.media_cache.is_empty());
}

#[test]
fn gif_picker_key_mutation_correlates_request_id_and_clears_key_errors() {
    let mut state = AppState::default();
    enable_gif_picker(&mut state);

    let _ = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 5,
            query_kind: GifQueryKind::Trending,
        },
    );
    let _ = reduce(
        &mut state,
        AppAction::GifPickerQueryFailed {
            request_id: 5,
            query_kind: GifQueryKind::Trending,
            failure_kind: GifPickerFailureKind::MissingApiKey,
        },
    );

    let _ = reduce(
        &mut state,
        AppAction::GifPickerApiKeyMutationRequested {
            request_id: 20,
            saving: true,
        },
    );
    assert_eq!(
        state.gif_picker.key_mutation,
        GifPickerKeyMutation::Saving { request_id: 20 }
    );

    // Stale completion must be ignored.
    let stale = reduce(
        &mut state,
        AppAction::GifPickerApiKeyMutationSucceeded {
            request_id: 19,
            configured: true,
        },
    );
    assert!(stale.is_empty());
    assert!(!state.gif_picker.api_key_configured);

    // Matching completion marks configured and clears stale MissingApiKey search error.
    let ok = reduce(
        &mut state,
        AppAction::GifPickerApiKeyMutationSucceeded {
            request_id: 20,
            configured: true,
        },
    );
    assert_eq!(ok, vec![AppEffect::EmitUiEvent(UiEvent::GifPickerChanged)]);
    assert!(state.gif_picker.api_key_configured);
    assert_eq!(state.gif_picker.key_mutation, GifPickerKeyMutation::Idle);
    assert_eq!(state.gif_picker.search, GifPickerSearchState::Idle);
}

#[test]
fn gif_picker_query_ignores_stale_results_and_resets_when_disabled() {
    let mut state = AppState::default();
    enable_gif_picker(&mut state);

    let _ = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 100,
            query_kind: GifQueryKind::Search,
        },
    );
    let _ = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 101,
            query_kind: GifQueryKind::Search,
        },
    );

    // Stale 100 result must be ignored while 101 is active.
    let stale = reduce(
        &mut state,
        AppAction::GifPickerQuerySucceeded {
            request_id: 100,
            query_kind: GifQueryKind::Search,
            results: vec![sample_result("stale")],
            has_more: false,
            next_offset: 1,
        },
    );
    assert!(stale.is_empty());
    assert!(matches!(
        state.gif_picker.search,
        GifPickerSearchState::Loading {
            request_id: 101,
            ..
        }
    ));

    // Matching 101 settles Ready.
    let _ = reduce(
        &mut state,
        AppAction::GifPickerQuerySucceeded {
            request_id: 101,
            query_kind: GifQueryKind::Search,
            results: vec![sample_result("fresh")],
            has_more: true,
            next_offset: 24,
        },
    );
    assert!(matches!(
        state.gif_picker.search,
        GifPickerSearchState::Ready {
            request_id: 101,
            has_more: true,
            next_offset: 24,
            ..
        }
    ));

    // Cache a remote GIF entry.
    let _ = reduce(
        &mut state,
        AppAction::GifRemoteMediaUpdated {
            url: "https://media.giphy.com/media/fresh/giphy.gif".to_owned(),
            media_state: GifRemoteMediaState::Ready {
                source_ref: "gif-remote/0123456789abcdef".to_owned(),
                width: Some(480),
                height: Some(270),
                byte_count: 1234,
            },
        },
    );
    assert_eq!(state.gif_picker.media_cache.len(), 1);

    // Turning GIF picker off clears search results and remote media cache.
    let disable_effects = reduce(
        &mut state,
        AppAction::SettingsUpdateRequested {
            request_id: 102,
            patch: SettingsPatch {
                gif_picker: Some(GifPickerSettings {
                    enabled: false,
                    provider: GifProviderKind::Giphy,
                    rating: GifContentRating::Pg,
                }),
                ..Default::default()
            },
        },
    );
    assert!(disable_effects.contains(&AppEffect::EmitUiEvent(UiEvent::GifPickerChanged)));
    assert_eq!(state.gif_picker.search, GifPickerSearchState::Idle);
    assert!(state.gif_picker.media_cache.is_empty());
}

#[test]
fn gif_picker_media_cache_stays_bounded_and_debug_redacts_urls_and_titles() {
    let mut state = AppState::default();
    enable_gif_picker(&mut state);

    for index in 0..(MAX_GIF_PICKER_MEDIA_CACHE_ENTRIES + 12) {
        let _ = reduce(
            &mut state,
            AppAction::GifRemoteMediaRequested {
                url: format!("https://media.giphy.com/media/item{index:04}/giphy.gif"),
            },
        );
    }
    assert_eq!(
        state.gif_picker.media_cache.len(),
        MAX_GIF_PICKER_MEDIA_CACHE_ENTRIES
    );

    let result = sample_result("secretid");
    let debug = format!("{result:?}");
    assert!(!debug.contains("Synthetic GIF Title"));
    assert!(!debug.contains("https://media.giphy.com"));
    let state_debug = format!("{:?}", state.gif_picker);
    assert!(!state_debug.contains("https://media.giphy.com"));
}
