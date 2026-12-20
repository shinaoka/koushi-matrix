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
            offset: 0,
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
            offset: 0,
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
            offset: 0,
        },
    );
    let _ = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 101,
            query_kind: GifQueryKind::Search,
            offset: 0,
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
        let url = format!("https://media.giphy.com/media/item{index:04}/giphy.gif");
        let _ = reduce(
            &mut state,
            AppAction::GifRemoteMediaRequested { url: url.clone() },
        );
        let _ = reduce(
            &mut state,
            AppAction::GifRemoteMediaUpdated {
                url,
                media_state: GifRemoteMediaState::Ready {
                    source_ref: format!("gif-remote/{index:016x}"),
                    width: Some(480),
                    height: Some(270),
                    byte_count: 1234,
                },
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

#[test]
fn gif_picker_load_more_appends_pages_and_fresh_query_replaces_results() {
    let mut state = AppState::default();
    enable_gif_picker(&mut state);

    let _ = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 10,
            query_kind: GifQueryKind::Search,
            offset: 0,
        },
    );
    let _ = reduce(
        &mut state,
        AppAction::GifPickerQuerySucceeded {
            request_id: 10,
            query_kind: GifQueryKind::Search,
            results: vec![sample_result("a")],
            has_more: true,
            next_offset: 24,
        },
    );

    // A continuation request keeps the current page visible while loading.
    let continuation_effects = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 11,
            query_kind: GifQueryKind::Search,
            offset: 24,
        },
    );
    assert_eq!(
        continuation_effects,
        vec![AppEffect::EmitUiEvent(UiEvent::GifPickerChanged)]
    );
    assert!(matches!(
        &state.gif_picker.search,
        GifPickerSearchState::LoadingMore {
            request_id: 11,
            query_kind: GifQueryKind::Search,
            results,
            has_more: true,
            next_offset: 24,
            requested_offset: 24,
        } if results.len() == 1 && results[0].id == "a"
    ));

    // A stale completion from the previous page request is ignored.
    let stale = reduce(
        &mut state,
        AppAction::GifPickerQuerySucceeded {
            request_id: 10,
            query_kind: GifQueryKind::Search,
            results: vec![sample_result("stale")],
            has_more: false,
            next_offset: 48,
        },
    );
    assert!(stale.is_empty());
    assert!(matches!(
        &state.gif_picker.search,
        GifPickerSearchState::LoadingMore { request_id: 11, .. }
    ));

    let _ = reduce(
        &mut state,
        AppAction::GifPickerQuerySucceeded {
            request_id: 11,
            query_kind: GifQueryKind::Search,
            results: vec![sample_result("b"), sample_result("c")],
            has_more: false,
            next_offset: 48,
        },
    );
    match &state.gif_picker.search {
        GifPickerSearchState::Ready {
            request_id,
            query_kind,
            results,
            has_more,
            next_offset,
        } => {
            assert_eq!(*request_id, 11);
            assert_eq!(*query_kind, GifQueryKind::Search);
            assert_eq!(
                results
                    .iter()
                    .map(|result| result.id.as_str())
                    .collect::<Vec<_>>(),
                vec!["a", "b", "c"]
            );
            assert!(!has_more);
            assert_eq!(*next_offset, 48);
        }
        other => panic!("expected ready appended results, got {other:?}"),
    }

    // A fresh query still replaces the accumulated pages.
    let _ = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 12,
            query_kind: GifQueryKind::Search,
            offset: 0,
        },
    );
    assert!(matches!(
        state.gif_picker.search,
        GifPickerSearchState::Loading {
            request_id: 12,
            query_kind: GifQueryKind::Search,
        }
    ));
    let _ = reduce(
        &mut state,
        AppAction::GifPickerQuerySucceeded {
            request_id: 12,
            query_kind: GifQueryKind::Search,
            results: vec![sample_result("d")],
            has_more: true,
            next_offset: 1,
        },
    );
    match &state.gif_picker.search {
        GifPickerSearchState::Ready { results, .. } => {
            assert_eq!(
                results
                    .iter()
                    .map(|result| result.id.as_str())
                    .collect::<Vec<_>>(),
                vec!["d"]
            );
        }
        other => panic!("expected fresh page replacement, got {other:?}"),
    }
}

#[test]
fn gif_picker_continuation_requires_matching_query_kind_offset_and_has_more() {
    let mut state = AppState::default();
    enable_gif_picker(&mut state);

    let _ = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 1,
            query_kind: GifQueryKind::Search,
            offset: 0,
        },
    );
    let _ = reduce(
        &mut state,
        AppAction::GifPickerQuerySucceeded {
            request_id: 1,
            query_kind: GifQueryKind::Search,
            results: vec![sample_result("a")],
            has_more: true,
            next_offset: 24,
        },
    );

    // Wrong offset for the current page is ignored and preserves the ready state.
    let wrong_offset = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 2,
            query_kind: GifQueryKind::Search,
            offset: 48,
        },
    );
    assert!(wrong_offset.is_empty());
    assert!(matches!(
        &state.gif_picker.search,
        GifPickerSearchState::Ready {
            request_id: 1,
            next_offset: 24,
            ..
        }
    ));

    // Wrong query kind for the current page is ignored.
    let wrong_kind = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 3,
            query_kind: GifQueryKind::Trending,
            offset: 24,
        },
    );
    assert!(wrong_kind.is_empty());
    assert!(matches!(
        &state.gif_picker.search,
        GifPickerSearchState::Ready {
            request_id: 1,
            next_offset: 24,
            ..
        }
    ));

    // Matching continuation succeeds, then no further continuation is valid.
    let _ = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 4,
            query_kind: GifQueryKind::Search,
            offset: 24,
        },
    );
    let stale_while_loading_more = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 5,
            query_kind: GifQueryKind::Search,
            offset: 48,
        },
    );
    assert!(stale_while_loading_more.is_empty());
    assert!(matches!(
        &state.gif_picker.search,
        GifPickerSearchState::LoadingMore {
            request_id: 4,
            requested_offset: 24,
            ..
        }
    ));
    let _ = reduce(
        &mut state,
        AppAction::GifPickerQuerySucceeded {
            request_id: 4,
            query_kind: GifQueryKind::Search,
            results: vec![sample_result("b")],
            has_more: false,
            next_offset: 48,
        },
    );
    let after_last_page = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 6,
            query_kind: GifQueryKind::Search,
            offset: 48,
        },
    );
    assert!(after_last_page.is_empty());
    match &state.gif_picker.search {
        GifPickerSearchState::Ready {
            results,
            has_more: false,
            next_offset: 48,
            ..
        } => assert_eq!(results.len(), 2),
        other => panic!("expected ready state at last page, got {other:?}"),
    }
}

#[test]
fn gif_picker_load_more_failure_and_request_fencing_preserve_current_page() {
    let mut state = AppState::default();
    enable_gif_picker(&mut state);

    let _ = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 10,
            query_kind: GifQueryKind::Search,
            offset: 0,
        },
    );
    let _ = reduce(
        &mut state,
        AppAction::GifPickerQuerySucceeded {
            request_id: 10,
            query_kind: GifQueryKind::Search,
            results: vec![sample_result("a")],
            has_more: true,
            next_offset: 24,
        },
    );

    let _ = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 20,
            query_kind: GifQueryKind::Search,
            offset: 24,
        },
    );
    // A newer continuation request fences the older one.
    let _ = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 21,
            query_kind: GifQueryKind::Search,
            offset: 24,
        },
    );
    let stale_success = reduce(
        &mut state,
        AppAction::GifPickerQuerySucceeded {
            request_id: 20,
            query_kind: GifQueryKind::Search,
            results: vec![sample_result("stale")],
            has_more: false,
            next_offset: 48,
        },
    );
    assert!(stale_success.is_empty());
    let stale_failure = reduce(
        &mut state,
        AppAction::GifPickerQueryFailed {
            request_id: 20,
            query_kind: GifQueryKind::Search,
            failure_kind: GifPickerFailureKind::Timeout,
        },
    );
    assert!(stale_failure.is_empty());
    assert!(matches!(
        &state.gif_picker.search,
        GifPickerSearchState::LoadingMore {
            request_id: 21,
            results,
            ..
        } if results.len() == 1 && results[0].id == "a"
    ));

    // The active continuation failing restores the current page for retry.
    let failed_effects = reduce(
        &mut state,
        AppAction::GifPickerQueryFailed {
            request_id: 21,
            query_kind: GifQueryKind::Search,
            failure_kind: GifPickerFailureKind::Timeout,
        },
    );
    assert_eq!(
        failed_effects,
        vec![AppEffect::EmitUiEvent(UiEvent::GifPickerChanged)]
    );
    match &state.gif_picker.search {
        GifPickerSearchState::Ready {
            results,
            has_more: true,
            next_offset: 24,
            ..
        } => {
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].id, "a");
        }
        other => panic!("expected current page restored after failure, got {other:?}"),
    }

    // A fresh query during an in-flight continuation discards old results and
    // fences the continuation completion.
    let _ = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 30,
            query_kind: GifQueryKind::Search,
            offset: 24,
        },
    );
    let _ = reduce(
        &mut state,
        AppAction::GifPickerQueryRequested {
            request_id: 31,
            query_kind: GifQueryKind::Search,
            offset: 0,
        },
    );
    let fenced = reduce(
        &mut state,
        AppAction::GifPickerQuerySucceeded {
            request_id: 30,
            query_kind: GifQueryKind::Search,
            results: vec![sample_result("fenced")],
            has_more: false,
            next_offset: 48,
        },
    );
    assert!(fenced.is_empty());
    assert!(matches!(
        state.gif_picker.search,
        GifPickerSearchState::Loading { request_id: 31, .. }
    ));
}
