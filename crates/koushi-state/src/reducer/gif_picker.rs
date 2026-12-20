//! Reducer transitions for the opt-in GIF picker (#2202).

use crate::{
    effect::{AppEffect, UiEvent},
    state::{
        AppState, GifPickerFailureKind, GifPickerKeyMutation, GifPickerSearchState, GifQueryKind,
        GifRemoteMediaState, GifSearchResult, MAX_GIF_PICKER_MEDIA_CACHE_ENTRIES,
    },
};

pub(crate) fn reset_picker_runtime_when_disabled(state: &mut AppState) -> bool {
    if state.settings.values.gif_picker.enabled {
        return false;
    }
    let changed = state.gif_picker.search != GifPickerSearchState::Idle
        || !state.gif_picker.media_cache.is_empty();
    if changed {
        state.gif_picker.search = GifPickerSearchState::Idle;
        state.gif_picker.media_cache.clear();
        state.gif_picker.media_cache_recency.clear();
    }
    changed
}

pub(crate) fn handle_api_key_hydrated(state: &mut AppState, configured: bool) -> Vec<AppEffect> {
    if state.gif_picker.api_key_configured == configured
        && state.gif_picker.key_mutation == GifPickerKeyMutation::Idle
    {
        return Vec::new();
    }
    state.gif_picker.api_key_configured = configured;
    if matches!(
        state.gif_picker.key_mutation,
        GifPickerKeyMutation::Failed { .. }
    ) {
        state.gif_picker.key_mutation = GifPickerKeyMutation::Idle;
    }
    vec![AppEffect::EmitUiEvent(UiEvent::GifPickerChanged)]
}

pub(crate) fn handle_api_key_mutation_requested(
    state: &mut AppState,
    request_id: u64,
    saving: bool,
) -> Vec<AppEffect> {
    state.gif_picker.key_mutation = if saving {
        GifPickerKeyMutation::Saving { request_id }
    } else {
        GifPickerKeyMutation::Clearing { request_id }
    };
    vec![AppEffect::EmitUiEvent(UiEvent::GifPickerChanged)]
}

pub(crate) fn handle_api_key_mutation_succeeded(
    state: &mut AppState,
    request_id: u64,
    configured: bool,
) -> Vec<AppEffect> {
    let matches_inflight = matches!(
        state.gif_picker.key_mutation,
        GifPickerKeyMutation::Saving { request_id: active }
            | GifPickerKeyMutation::Clearing { request_id: active }
            if active == request_id
    );
    if !matches_inflight {
        return Vec::new();
    }
    state.gif_picker.api_key_configured = configured;
    state.gif_picker.key_mutation = GifPickerKeyMutation::Idle;
    // Clear any stale MissingApiKey/InvalidApiKey search failure when key status changes.
    if matches!(
        state.gif_picker.search,
        GifPickerSearchState::Failed {
            failure_kind: GifPickerFailureKind::MissingApiKey | GifPickerFailureKind::InvalidApiKey,
            ..
        }
    ) {
        state.gif_picker.search = GifPickerSearchState::Idle;
    }
    vec![AppEffect::EmitUiEvent(UiEvent::GifPickerChanged)]
}

pub(crate) fn handle_api_key_mutation_failed(
    state: &mut AppState,
    request_id: u64,
    failure_kind: GifPickerFailureKind,
) -> Vec<AppEffect> {
    let matches_inflight = matches!(
        state.gif_picker.key_mutation,
        GifPickerKeyMutation::Saving { request_id: active }
            | GifPickerKeyMutation::Clearing { request_id: active }
            if active == request_id
    );
    if !matches_inflight {
        return Vec::new();
    }
    state.gif_picker.key_mutation = GifPickerKeyMutation::Failed { failure_kind };
    vec![AppEffect::EmitUiEvent(UiEvent::GifPickerChanged)]
}

pub(crate) fn handle_query_requested(
    state: &mut AppState,
    request_id: u64,
    query_kind: GifQueryKind,
    offset: u32,
) -> Vec<AppEffect> {
    if !state.settings.values.gif_picker.enabled {
        state.gif_picker.search = GifPickerSearchState::Failed {
            request_id,
            query_kind,
            failure_kind: GifPickerFailureKind::Disabled,
        };
        return vec![AppEffect::EmitUiEvent(UiEvent::GifPickerChanged)];
    }
    if offset > 0 {
        let continuation = match &state.gif_picker.search {
            GifPickerSearchState::Ready {
                query_kind: active_kind,
                results,
                has_more,
                next_offset,
                ..
            }
            | GifPickerSearchState::LoadingMore {
                query_kind: active_kind,
                results,
                has_more,
                next_offset,
                ..
            } if *has_more && *active_kind == query_kind && *next_offset == offset => {
                Some((results.clone(), *has_more, *next_offset))
            }
            _ => None,
        };
        let Some((results, has_more, next_offset)) = continuation else {
            // Mismatched query kind/offset or no further page: fence the request
            // without dropping the current page.
            return Vec::new();
        };
        state.gif_picker.search = GifPickerSearchState::LoadingMore {
            request_id,
            query_kind,
            results,
            has_more,
            next_offset,
            requested_offset: offset,
        };
        return vec![AppEffect::EmitUiEvent(UiEvent::GifPickerChanged)];
    }
    state.gif_picker.search = GifPickerSearchState::Loading {
        request_id,
        query_kind,
    };
    vec![AppEffect::EmitUiEvent(UiEvent::GifPickerChanged)]
}

pub(crate) fn handle_query_succeeded(
    state: &mut AppState,
    request_id: u64,
    query_kind: GifQueryKind,
    results: Vec<GifSearchResult>,
    has_more: bool,
    next_offset: u32,
) -> Vec<AppEffect> {
    if !state.settings.values.gif_picker.enabled {
        return Vec::new();
    }
    match &state.gif_picker.search {
        GifPickerSearchState::Loading {
            request_id: active, ..
        } if *active == request_id => {
            state.gif_picker.search = GifPickerSearchState::Ready {
                request_id,
                query_kind,
                results,
                has_more,
                next_offset,
            };
        }
        GifPickerSearchState::LoadingMore {
            request_id: active,
            query_kind: active_kind,
            results: previous,
            ..
        } if *active == request_id && *active_kind == query_kind => {
            let mut combined = previous.clone();
            combined.extend(results);
            state.gif_picker.search = GifPickerSearchState::Ready {
                request_id,
                query_kind,
                results: combined,
                has_more,
                next_offset,
            };
        }
        _ => return Vec::new(),
    }
    vec![AppEffect::EmitUiEvent(UiEvent::GifPickerChanged)]
}

pub(crate) fn handle_query_failed(
    state: &mut AppState,
    request_id: u64,
    query_kind: GifQueryKind,
    failure_kind: GifPickerFailureKind,
) -> Vec<AppEffect> {
    if !state.settings.values.gif_picker.enabled {
        return Vec::new();
    }
    match &state.gif_picker.search {
        GifPickerSearchState::Loading {
            request_id: active, ..
        } if *active == request_id => {
            state.gif_picker.search = GifPickerSearchState::Failed {
                request_id,
                query_kind,
                failure_kind,
            };
        }
        GifPickerSearchState::LoadingMore {
            request_id: active,
            query_kind: active_kind,
            results,
            has_more,
            next_offset,
            ..
        } if *active == request_id && *active_kind == query_kind => {
            // Keep the already loaded page available for another Load more.
            state.gif_picker.search = GifPickerSearchState::Ready {
                request_id,
                query_kind,
                results: results.clone(),
                has_more: *has_more,
                next_offset: *next_offset,
            };
        }
        _ => return Vec::new(),
    }
    vec![AppEffect::EmitUiEvent(UiEvent::GifPickerChanged)]
}

pub(crate) fn handle_search_reset(state: &mut AppState) -> Vec<AppEffect> {
    if state.gif_picker.search == GifPickerSearchState::Idle {
        return Vec::new();
    }
    state.gif_picker.search = GifPickerSearchState::Idle;
    vec![AppEffect::EmitUiEvent(UiEvent::GifPickerChanged)]
}

pub(crate) fn handle_remote_media_requested(state: &mut AppState, url: String) -> Vec<AppEffect> {
    if !state.settings.values.gif_picker.enabled {
        return Vec::new();
    }
    if matches!(
        state.gif_picker.media_cache.get(&url),
        Some(GifRemoteMediaState::Pending)
    ) {
        state.gif_picker.media_cache_recency.touch(&url);
        return Vec::new();
    }
    state.gif_picker.media_cache_recency.touch(&url);
    state
        .gif_picker
        .media_cache
        .insert(url, GifRemoteMediaState::Pending);
    enforce_media_cache_bound(state);
    vec![AppEffect::EmitUiEvent(UiEvent::GifPickerChanged)]
}

pub(crate) fn handle_remote_media_updated(
    state: &mut AppState,
    url: String,
    media_state: GifRemoteMediaState,
) -> Vec<AppEffect> {
    if !state.settings.values.gif_picker.enabled {
        return Vec::new();
    }
    if state.gif_picker.media_cache.get(&url) == Some(&media_state) {
        state.gif_picker.media_cache_recency.touch(&url);
        return Vec::new();
    }
    state.gif_picker.media_cache_recency.touch(&url);
    state.gif_picker.media_cache.insert(url, media_state);
    enforce_media_cache_bound(state);
    vec![AppEffect::EmitUiEvent(UiEvent::GifPickerChanged)]
}

fn enforce_media_cache_bound(state: &mut AppState) {
    // Bound idle (`Ready` / `Failed`) metadata and live `Pending` requests
    // separately, each to the GIF cache's entry cap, evicting the least
    // recently used entry of that class first (#2605): idle pressure never
    // evicts in-flight work, and a just-`Ready` GIF is the most recent entry.
    let picker = &mut state.gif_picker;
    crate::state::bound_metadata(
        &mut picker.media_cache,
        &mut picker.media_cache_recency,
        MAX_GIF_PICKER_MEDIA_CACHE_ENTRIES,
        |entry| matches!(entry, GifRemoteMediaState::Pending),
    );
}
