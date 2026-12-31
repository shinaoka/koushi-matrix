use crate::{
    effect::{AppEffect, UiEvent},
    state::{
        AppError, AppState, NativeAttentionObservationKind, RoomNotificationMode,
        RoomNotificationModeOperation, RoomNotificationSettings, RoomPreference,
        RoomPreferencesState, RoomUrlPreviews, SettingsPersistenceState, sort_threads_list_items,
    },
};

use super::{is_session_ready, recompute_room_list_projection};

const SETTINGS_LOAD_FAILED_MESSAGE: &str = "Settings could not be loaded";
const SETTINGS_PERSIST_FAILED_MESSAGE: &str = "Settings could not be saved";

/// Close the search view when the account's content policy changes.
///
/// The results it shows were verified under the old policy, and an in-flight
/// query may still be verifying under it. Closing the view means a later result
/// for that request cannot match the state, and the user's next search runs
/// under the new policy.
fn close_search_for_content_policy_change(state: &mut AppState, effects: &mut Vec<AppEffect>) {
    state.search_request_connection_id = None;
    if state.search != crate::state::SearchState::Closed {
        state.search = crate::state::SearchState::Closed;
        effects.push(AppEffect::EmitUiEvent(UiEvent::SearchChanged));
    }
    // The Files view lists attachment filenames, so it is a policy surface too.
    effects.extend(super::search::close_files_view_for_content_policy_change(
        state,
    ));
}

pub(crate) fn handle_settings_loaded(
    state: &mut AppState,
    values: crate::state::SettingsValues,
) -> Vec<AppEffect> {
    state.settings.values = values;
    state.settings.persistence = SettingsPersistenceState::Idle;
    recompute_room_list_projection(state);
    let mut effects = vec![
        AppEffect::EmitUiEvent(UiEvent::SettingsChanged),
        AppEffect::EmitUiEvent(UiEvent::RoomListChanged),
    ];
    if super::native_attention::apply_badge_setting(state) {
        effects.push(AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged));
    }
    if super::gif_picker::reset_picker_runtime_when_disabled(state) {
        effects.push(AppEffect::EmitUiEvent(UiEvent::GifPickerChanged));
    }
    if let crate::state::ThreadsListState::Open { items, .. } = &mut state.threads_list {
        sort_threads_list_items(items, state.settings.values.thread_list_order);
        effects.push(AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged));
    }
    effects
}

pub(crate) fn handle_account_settings_loaded(
    state: &mut AppState,
    values: crate::state::AccountSettingsValues,
) -> Vec<AppEffect> {
    let previous = state.settings.values.clone();
    let previous_crawler = previous.search_crawler.clone();
    state.settings.values.apply_account_settings(&values);
    if state.settings.values == previous {
        return Vec::new();
    }

    recompute_room_list_projection(state);
    let mut effects = vec![
        AppEffect::EmitUiEvent(UiEvent::SettingsChanged),
        AppEffect::EmitUiEvent(UiEvent::RoomListChanged),
    ];
    if super::native_attention::apply_badge_setting(state) {
        effects.push(AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged));
    }
    if super::gif_picker::reset_picker_runtime_when_disabled(state) {
        effects.push(AppEffect::EmitUiEvent(UiEvent::GifPickerChanged));
    }
    let crawler = state.settings.values.search_crawler.clone();
    let content_changed = previous_crawler.include_media_captions != crawler.include_media_captions
        || previous_crawler.include_filenames != crawler.include_filenames;
    if content_changed {
        for (_, room_state) in state.search_crawler.rooms.iter_mut() {
            if matches!(
                room_state,
                crate::state::SearchCrawlerRoomState::Completed { .. }
                    | crate::state::SearchCrawlerRoomState::WaitingForLiveSearch { .. }
            ) {
                *room_state = crate::state::SearchCrawlerRoomState::Idle;
            }
        }
        close_search_for_content_policy_change(state, &mut effects);
        effects.push(AppEffect::InvalidateSearchCrawlerCache);
        let (room_ids, latest_event_ids) = super::search::search_crawler_rooms(state);
        if !room_ids.is_empty() {
            effects.push(AppEffect::NotifySearchCrawlerRoomsAvailable {
                room_ids,
                latest_event_ids,
                disabled_room_ids: crate::state::disabled_indexing_rooms(state),
                settings: crawler.clone(),
            });
        }
        effects.push(AppEffect::EmitUiEvent(UiEvent::SearchCrawlerChanged));
    }
    effects
}

pub(crate) fn handle_app_settings_synchronized(
    state: &mut AppState,
    values: crate::state::AppSettingsValues,
) -> Vec<AppEffect> {
    let previous_crawler = state.settings.values.search_crawler.clone();
    let previous_thread_order = state.settings.values.thread_list_order;
    let previous = state.settings.values.clone();
    state.settings.values.apply_app_settings(&values);
    if state.settings.values == previous {
        return Vec::new();
    }

    let new_crawler = state.settings.values.search_crawler.clone();
    let mut effects = vec![
        AppEffect::EmitUiEvent(UiEvent::SettingsChanged),
        AppEffect::EmitUiEvent(UiEvent::RoomListChanged),
    ];
    if super::native_attention::apply_badge_setting(state) {
        effects.push(AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged));
    }
    if super::gif_picker::reset_picker_runtime_when_disabled(state) {
        effects.push(AppEffect::EmitUiEvent(UiEvent::GifPickerChanged));
    }
    if state.settings.values.thread_list_order != previous_thread_order
        && let crate::state::ThreadsListState::Open { items, .. } = &mut state.threads_list
    {
        sort_threads_list_items(items, state.settings.values.thread_list_order);
        effects.push(AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged));
    }
    if previous_crawler.speed != new_crawler.speed {
        let (room_ids, latest_event_ids) = super::search::search_crawler_rooms(state);
        if !room_ids.is_empty() || new_crawler.speed == crate::state::SearchCrawlerSpeed::Paused {
            effects.push(AppEffect::NotifySearchCrawlerRoomsAvailable {
                room_ids,
                latest_event_ids,
                disabled_room_ids: crate::state::disabled_indexing_rooms(state),
                settings: new_crawler,
            });
        }
    }
    effects
}

pub(crate) fn handle_settings_load_failed(
    state: &mut AppState,
    _message: String,
) -> Vec<AppEffect> {
    state.settings.persistence = SettingsPersistenceState::Idle;
    state.errors.push(AppError {
        code: "settings_load_failed".to_owned(),
        message: SETTINGS_LOAD_FAILED_MESSAGE.to_owned(),
        recoverable: true,
        reason: None,
    });
    vec![
        AppEffect::EmitUiEvent(UiEvent::SettingsChanged),
        AppEffect::EmitUiEvent(UiEvent::ErrorChanged),
    ]
}

pub(crate) fn handle_settings_update_requested(
    state: &mut AppState,
    request_id: u64,
    patch: crate::state::SettingsPatch,
) -> Vec<AppEffect> {
    // Capture the previous search-crawler settings so we can compute
    // invalidation/enqueue transitions after apply_patch.
    let prev_crawler = state.settings.values.search_crawler.clone();
    let prev_room_list_sort = state.settings.values.room_list_sort;
    let prev_thread_list_order = state.settings.values.thread_list_order;
    let prev_sidebar = state.settings.values.sidebar.clone();
    let prev_reveal = state.navigation.revealed_sidebar_section.clone();
    let previous_room_history = state.settings.values.room_history;

    // #2615: the room-history limit is committed-only. Persist the patched
    // value, but keep the previous effective limit in the snapshot until the
    // write succeeds.
    let mut persisted_values = state.settings.values.clone();
    persisted_values.apply_patch(patch.clone());
    state.settings.values.apply_patch(patch.clone());
    if patch.scope != Some(crate::state::SettingsPatchScope::Account)
        && patch.room_history.is_some()
    {
        state.settings.values.room_history = previous_room_history;
    }
    state.settings.persistence = SettingsPersistenceState::Saving { request_id };

    // #1366: the user's own collapse choice for a revealed section ends the
    // session reveal, so the persisted preference decides again. Only the
    // collapse choice: the bound toggle is a different dimension and must not
    // re-collapse a section the user has open (a revealed section whose stored
    // preference is collapsed would otherwise vanish on "Show more"). The
    // reveal is navigation state and is never persisted with the patch.
    if let Some(section) = patch.sidebar_section.as_ref()
        && section.collapsed.is_some()
        && state
            .navigation
            .revealed_sidebar_section
            .as_ref()
            .is_some_and(|reveal| {
                reveal.scope == section.scope && reveal.section == section.section
            })
    {
        super::navigation::clear_revealed_sidebar_section(state);
    }

    let new_crawler = state.settings.values.search_crawler.clone();
    let mut effects = vec![
        AppEffect::PersistSettings {
            request_id,
            values: persisted_values,
            patch: Box::new(patch),
        },
        AppEffect::EmitUiEvent(UiEvent::SettingsChanged),
    ];
    if super::native_attention::apply_badge_setting(state) {
        effects.push(AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged));
    }
    if super::gif_picker::reset_picker_runtime_when_disabled(state) {
        effects.push(AppEffect::EmitUiEvent(UiEvent::GifPickerChanged));
    }

    if state.settings.values.room_list_sort != prev_room_list_sort
        || state.settings.values.sidebar != prev_sidebar
        || state.navigation.revealed_sidebar_section != prev_reveal
    {
        recompute_room_list_projection(state);
        effects.push(AppEffect::EmitUiEvent(UiEvent::RoomListChanged));
    }
    if state.settings.values.thread_list_order != prev_thread_list_order
        && let crate::state::ThreadsListState::Open { items, .. } = &mut state.threads_list
    {
        sort_threads_list_items(items, state.settings.values.thread_list_order);
        effects.push(AppEffect::EmitUiEvent(UiEvent::ThreadsListChanged));
    }

    let mut emit_search_crawler_changed = false;

    // Guard: if content-indexing settings changed, invalidate the
    // reducer state AND the actor's completed-room cache so rooms are
    // re-crawled with the new settings.  Stale captions/filenames must
    // not stay searchable after the user opts out (privacy rule).
    let content_changed = prev_crawler.include_media_captions != new_crawler.include_media_captions
        || prev_crawler.include_filenames != new_crawler.include_filenames;
    if content_changed {
        for (_, room_state) in state.search_crawler.rooms.iter_mut() {
            if matches!(
                room_state,
                crate::state::SearchCrawlerRoomState::Completed { .. }
                    | crate::state::SearchCrawlerRoomState::WaitingForLiveSearch { .. }
            ) {
                *room_state = crate::state::SearchCrawlerRoomState::Idle;
            }
        }
        emit_search_crawler_changed = true;
        close_search_for_content_policy_change(state, &mut effects);
        // Tell the actor to drop its completed-room cache so the
        // following re-enqueue actually starts new crawls.
        effects.push(AppEffect::InvalidateSearchCrawlerCache);
        // Re-enqueue all currently-known joined rooms so the actor
        // starts fresh crawls with the new content settings.
        let (room_ids, latest_event_ids) = super::search::search_crawler_rooms(state);
        if !room_ids.is_empty() {
            effects.push(AppEffect::NotifySearchCrawlerRoomsAvailable {
                room_ids,
                latest_event_ids,
                disabled_room_ids: crate::state::disabled_indexing_rooms(state),
                settings: new_crawler.clone(),
            });
        }
    }

    // Guard: if speed changed from Paused to active, enqueue all
    // known joined rooms via the SearchActor.
    use crate::state::SearchCrawlerSpeed;
    if prev_crawler.speed == SearchCrawlerSpeed::Paused
        && new_crawler.speed != SearchCrawlerSpeed::Paused
    {
        let (room_ids, latest_event_ids) = super::search::search_crawler_rooms(state);
        if !room_ids.is_empty() {
            effects.push(AppEffect::NotifySearchCrawlerRoomsAvailable {
                room_ids,
                latest_event_ids,
                disabled_room_ids: crate::state::disabled_indexing_rooms(state),
                settings: new_crawler.clone(),
            });
        }
    }
    if prev_crawler.speed != SearchCrawlerSpeed::Paused
        && new_crawler.speed == SearchCrawlerSpeed::Paused
    {
        let (room_ids, latest_event_ids) = super::search::search_crawler_rooms(state);
        effects.push(AppEffect::NotifySearchCrawlerRoomsAvailable {
            room_ids,
            latest_event_ids,
            disabled_room_ids: crate::state::disabled_indexing_rooms(state),
            settings: new_crawler.clone(),
        });
    }

    if emit_search_crawler_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::SearchCrawlerChanged));
    }

    effects
}

pub(crate) fn handle_room_history_committed(
    state: &mut AppState,
    room_history: crate::state::RoomHistorySettings,
) -> Vec<AppEffect> {
    let canonical = room_history.canonicalized();
    if state.settings.values.room_history == canonical {
        return Vec::new();
    }
    state.settings.values.room_history = canonical;
    vec![AppEffect::EmitUiEvent(UiEvent::SettingsChanged)]
}

pub(crate) fn handle_settings_persisted(state: &mut AppState, request_id: u64) -> Vec<AppEffect> {
    if state.settings.persistence != (SettingsPersistenceState::Saving { request_id }) {
        return Vec::new();
    }

    state.settings.persistence = SettingsPersistenceState::Idle;
    vec![AppEffect::EmitUiEvent(UiEvent::SettingsChanged)]
}

pub(crate) fn handle_settings_persist_failed(
    state: &mut AppState,
    request_id: u64,
    _message: String,
) -> Vec<AppEffect> {
    if state.settings.persistence != (SettingsPersistenceState::Saving { request_id }) {
        return Vec::new();
    }

    state.settings.persistence = SettingsPersistenceState::Idle;
    state.errors.push(AppError {
        code: "settings_persist_failed".to_owned(),
        message: SETTINGS_PERSIST_FAILED_MESSAGE.to_owned(),
        recoverable: true,
        reason: None,
    });
    vec![
        AppEffect::EmitUiEvent(UiEvent::SettingsChanged),
        AppEffect::EmitUiEvent(UiEvent::ErrorChanged),
    ]
}

pub(crate) fn handle_room_url_preview_override_set(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    enabled: bool,
) -> Vec<AppEffect> {
    let Some(room) = state.rooms.iter().find(|room| room.room_id == room_id) else {
        return Vec::new();
    };
    let default_enabled = if room.is_encrypted {
        state.settings.values.display.encrypted_url_previews_enabled
    } else {
        state.settings.values.display.url_previews_enabled
    };
    if enabled == default_enabled {
        state.link_preview_settings.room_overrides.remove(&room_id);
        clear_room_preference_field(state, &room_id, |preference| {
            preference.url_previews_enabled_override = None;
        });
    } else {
        state
            .link_preview_settings
            .room_overrides
            .insert(room_id.clone(), enabled);
        let preference = state.room_preferences.rooms.entry(room_id).or_default();
        preference.url_previews_enabled_override = Some(enabled);
    }
    vec![
        AppEffect::PersistRoomPreferences {
            request_id,
            preferences: state.room_preferences.clone(),
        },
        AppEffect::EmitUiEvent(UiEvent::LinkPreviewSettingsChanged),
    ]
}

/// #2780: store or clear a room/DM/Space local indexing override.
pub(crate) fn handle_room_indexing_override_set(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    preference: Option<crate::state::LocalIndexingOverride>,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    let is_space = state.spaces.iter().any(|space| space.space_id == room_id);
    let known_room = state.rooms.iter().any(|room| room.room_id == room_id);
    if !is_space && !known_room {
        return Vec::new();
    }
    // A Space only has a disable override or no override. Reject an explicit
    // "allow" for a Space rather than storing a meaningless choice.
    if is_space && preference == Some(crate::state::LocalIndexingOverride::Allow) {
        return Vec::new();
    }
    let previous = state.room_preferences.clone();
    match preference {
        Some(choice) => {
            let entry = state.room_preferences.rooms.entry(room_id).or_default();
            entry.local_indexing = Some(choice);
        }
        None => clear_room_preference_field(state, &room_id, |preference| {
            preference.local_indexing = None;
        }),
    }
    if state.room_preferences == previous {
        return Vec::new();
    }
    let mut effects = vec![
        AppEffect::PersistRoomPreferences {
            request_id,
            preferences: state.room_preferences.clone(),
        },
        AppEffect::EmitUiEvent(UiEvent::RoomManagementChanged),
    ];
    // Policy changes must reach the ordered crawler/SDK lane even when the
    // current room list is empty, so a later sync cannot index under the old
    // policy. The actor/SDK fence is applied synchronously by the runtime
    // command path before this state is published.
    let (room_ids, latest_event_ids) = super::search::search_crawler_rooms(state);
    effects.push(AppEffect::NotifySearchCrawlerRoomsAvailable {
        room_ids,
        latest_event_ids,
        disabled_room_ids: crate::state::disabled_indexing_rooms(state),
        settings: state.settings.values.search_crawler.clone(),
    });
    effects
}

pub(crate) fn handle_room_preferences_loaded(
    state: &mut AppState,
    preferences: RoomPreferencesState,
) -> Vec<AppEffect> {
    let previous_link_preview_settings = state.link_preview_settings.room_overrides.clone();
    let previous_room_notification_settings = state.room_notification_settings.clone();
    let previous_indexing = state
        .room_preferences
        .rooms
        .iter()
        .filter_map(|(id, preference)| preference.local_indexing.map(|choice| (id.clone(), choice)))
        .collect::<std::collections::BTreeMap<_, _>>();

    state.room_preferences = preferences;
    let indexing = state
        .room_preferences
        .rooms
        .iter()
        .filter_map(|(id, preference)| preference.local_indexing.map(|choice| (id.clone(), choice)))
        .collect::<std::collections::BTreeMap<_, _>>();
    state.link_preview_settings.room_overrides =
        room_url_preview_overrides_from_preferences(&state.room_preferences);
    state.room_notification_settings =
        room_notification_settings_from_preferences(&state.room_preferences).into();

    let mut effects = Vec::new();
    if state.link_preview_settings.room_overrides != previous_link_preview_settings {
        effects.push(AppEffect::EmitUiEvent(UiEvent::LinkPreviewSettingsChanged));
    }
    if state.room_notification_settings != previous_room_notification_settings {
        recompute_room_list_projection(state);
        effects.push(AppEffect::EmitUiEvent(
            UiEvent::RoomNotificationSettingsChanged,
        ));
        effects.push(AppEffect::EmitUiEvent(UiEvent::RoomListChanged));
    }
    if indexing != previous_indexing {
        let (room_ids, latest_event_ids) = super::search::search_crawler_rooms(state);
        effects.push(AppEffect::NotifySearchCrawlerRoomsAvailable {
            room_ids,
            latest_event_ids,
            disabled_room_ids: crate::state::disabled_indexing_rooms(state),
            settings: state.settings.values.search_crawler.clone(),
        });
        effects.push(AppEffect::EmitUiEvent(UiEvent::RoomManagementChanged));
    }
    let (changed, diagnostic) = super::native_attention::recompute_native_attention_from_rooms(
        state,
        NativeAttentionObservationKind::InitialSync,
    );
    effects.push(diagnostic);
    if changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged));
    }
    effects
}

pub(crate) fn handle_room_notification_mode_set(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    mode: RoomNotificationMode,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    let known = state.rooms.iter().any(|r| r.room_id == room_id)
        || state.invites.iter().any(|i| i.room_id == room_id);
    if !known {
        return Vec::new();
    }
    state
        .room_notification_awaiting_echo
        .insert(room_id.clone(), (request_id, mode));
    {
        let entry = state.room_notification_settings.entry(room_id).or_default();
        entry.mode = mode;
        entry.operation = RoomNotificationModeOperation::Pending { request_id };
    }
    recompute_room_list_projection(state);
    let (changed, diagnostic) = super::native_attention::recompute_native_attention_from_rooms(
        state,
        NativeAttentionObservationKind::InitialSync,
    );
    let mut effects = vec![
        AppEffect::EmitUiEvent(UiEvent::RoomNotificationSettingsChanged),
        AppEffect::EmitUiEvent(UiEvent::RoomListChanged),
        diagnostic,
    ];
    if changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged));
    }
    effects
}

fn update_room_notification_preference(
    state: &mut AppState,
    room_id: String,
    mode: RoomNotificationMode,
) {
    if mode == RoomNotificationMode::All {
        clear_room_preference_field(state, &room_id, |preference| {
            preference.notification_mode = None;
        });
    } else {
        let preference = state.room_preferences.rooms.entry(room_id).or_default();
        preference.notification_mode = Some(mode);
    }
}

pub(crate) fn handle_room_notification_mode_completed(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    let mut completed_mode = None;
    if let Some(entry) = state.room_notification_settings.get_mut(&room_id)
        && matches!(
            entry.operation,
            RoomNotificationModeOperation::Pending {
                request_id: pending_id,
            } if pending_id == request_id
        )
    {
        entry.operation = RoomNotificationModeOperation::Idle;
        completed_mode = Some(entry.mode);
    }
    let mut effects = Vec::new();
    if let Some(mode) = completed_mode {
        update_room_notification_preference(state, room_id, mode);
        effects.push(AppEffect::PersistRoomPreferences {
            request_id,
            preferences: state.room_preferences.clone(),
        });
    }
    effects.push(AppEffect::EmitUiEvent(
        UiEvent::RoomNotificationSettingsChanged,
    ));
    effects
}

fn clear_room_preference_field(
    state: &mut AppState,
    room_id: &str,
    clear: impl FnOnce(&mut RoomPreference),
) {
    let Some(preference) = state.room_preferences.rooms.get_mut(room_id) else {
        return;
    };
    clear(preference);
    if preference.is_empty() {
        state.room_preferences.rooms.remove(room_id);
    }
}

fn room_url_preview_overrides_from_preferences(
    preferences: &RoomPreferencesState,
) -> RoomUrlPreviews {
    preferences
        .rooms
        .iter()
        .filter_map(|(room_id, preference)| {
            preference
                .url_previews_enabled_override
                .map(|enabled| (room_id.clone(), enabled))
        })
        .collect()
}

fn room_notification_settings_from_preferences(
    preferences: &RoomPreferencesState,
) -> std::collections::HashMap<String, RoomNotificationSettings> {
    preferences
        .rooms
        .iter()
        .filter_map(|(room_id, preference)| {
            preference.notification_mode.map(|mode| {
                (
                    room_id.clone(),
                    RoomNotificationSettings {
                        mode,
                        operation: RoomNotificationModeOperation::Idle,
                    },
                )
            })
        })
        .collect()
}

pub(crate) fn handle_room_notification_mode_failed(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    kind: crate::state::OperationFailureKind,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    if let Some(entry) = state.room_notification_settings.get_mut(&room_id)
        && matches!(
            entry.operation,
            crate::state::RoomNotificationModeOperation::Pending {
                request_id: pending_id,
            } if pending_id == request_id
        )
    {
        state.room_notification_awaiting_echo.remove(&room_id);
        entry.operation = crate::state::RoomNotificationModeOperation::Failed {
            request_id,
            failure_kind: kind,
        };
    }
    vec![AppEffect::EmitUiEvent(
        UiEvent::RoomNotificationSettingsChanged,
    )]
}

/// Reconcile server policy without replaying historical notification candidates.
pub(crate) fn handle_room_notification_modes_observed(
    state: &mut AppState,
    generation: u64,
    source: crate::RoomListSource,
    modes: std::collections::BTreeMap<String, RoomNotificationMode>,
) -> Vec<AppEffect> {
    if !is_session_ready(state)
        || !super::room::room_list_provisional_matches_current(
            &state.room_list.readiness,
            generation,
            source,
        )
    {
        return Vec::new();
    }
    let mut changed = false;
    for (room_id, mode) in modes {
        if let Some(expected) = state.room_notification_awaiting_echo.get(&room_id) {
            if expected.1 != mode {
                continue;
            }
            state.room_notification_awaiting_echo.remove(&room_id);
        }
        let entry = state.room_notification_settings.entry(room_id).or_default();
        if matches!(
            entry.operation,
            RoomNotificationModeOperation::Pending { .. }
        ) {
            continue;
        }
        if entry.mode != mode {
            entry.mode = mode;
            changed = true;
        }
    }
    if !changed {
        return Vec::new();
    }
    recompute_room_list_projection(state);
    let (attention_changed, diagnostic) =
        super::native_attention::recompute_native_attention_from_rooms(
            state,
            NativeAttentionObservationKind::InitialSync,
        );
    let mut effects = vec![
        AppEffect::EmitUiEvent(UiEvent::RoomNotificationSettingsChanged),
        AppEffect::EmitUiEvent(UiEvent::RoomListChanged),
        diagnostic,
    ];
    if attention_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::NativeAttentionChanged));
    }
    effects
}

pub(crate) fn handle_room_notification_policy_synced(
    state: &mut AppState,
    generation: u64,
) -> Vec<AppEffect> {
    if !is_session_ready(state)
        || !super::room::room_list_provisional_matches_current(
            &state.room_list.readiness,
            generation,
            crate::RoomListSource::Live,
        )
    {
        return Vec::new();
    }
    state.room_notification_awaiting_echo.retain(|room_id, _| {
        state
            .room_notification_settings
            .get(room_id)
            .is_some_and(|entry| {
                matches!(
                    entry.operation,
                    RoomNotificationModeOperation::Pending { .. }
                )
            })
    });
    Vec::new()
}

pub(crate) fn handle_room_notification_mode_confirmed(
    state: &mut AppState,
    request_id: u64,
    room_id: String,
    mode: RoomNotificationMode,
) -> Vec<AppEffect> {
    if !is_session_ready(state)
        || state
            .room_notification_awaiting_echo
            .get(&room_id)
            .is_none_or(|(id, _)| *id != request_id)
    {
        return Vec::new();
    }
    state
        .room_notification_awaiting_echo
        .insert(room_id.clone(), (request_id, mode));
    let (generation, source) = match state.room_list.readiness {
        crate::RoomListReadiness::Ready { generation, source }
        | crate::RoomListReadiness::Loading { generation, source } => (generation, source),
        _ => (0, crate::RoomListSource::Cache),
    };
    let effects = handle_room_notification_modes_observed(
        state,
        generation,
        source,
        [(room_id.clone(), mode)].into(),
    );
    // Keep stale cached snapshots fenced until SDK account data catches up or a fresh sync arrives.
    state
        .room_notification_awaiting_echo
        .insert(room_id, (request_id, mode));
    effects
}
