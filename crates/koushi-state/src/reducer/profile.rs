use crate::{
    effect::{AppEffect, UiEvent},
    state::{AppError, AppState, AvatarImage, AvatarThumbnailState, RoomListFilter},
};

use super::{
    is_session_ready, profile_changed_effects, recompute_room_list_projection,
    refresh_native_attention_candidate_display_projection,
    refresh_open_room_settings_member_display_projection,
    refresh_open_room_summary_display_projection, session_user_id,
};

const LOCAL_USER_ALIAS_UPDATE_FAILED_MESSAGE: &str = "Local user alias could not be saved";
const IGNORED_USER_UPDATE_FAILED_MESSAGE: &str = "Ignored user list could not be updated";

pub(crate) fn handle_own_profile_updated(
    state: &mut AppState,
    mut profile: crate::state::OwnProfile,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    let own_user_id = session_user_id(state).map(str::to_owned);
    preserve_own_avatar_thumbnail(&state.profile.own, &mut profile);
    state.profile.own = profile;
    crate::state::refresh_profile_user_display_projection(
        &mut state.profile,
        own_user_id.as_deref(),
    );
    let room_members_changed =
        refresh_open_room_settings_member_display_projection(state, own_user_id.as_deref());
    let room_list_changed =
        refresh_open_room_summary_display_projection(state, own_user_id.as_deref());
    let native_attention_changed =
        room_list_changed && refresh_native_attention_candidate_display_projection(state);
    let live_signals_changed = crate::state::refresh_live_typing_user_display_projection(
        &mut state.live_signals,
        &state.profile,
        own_user_id.as_deref(),
    );
    let space_members_changed = super::space_members::refresh_member_display_projection(state);
    profile_changed_effects(
        own_user_id.into_iter().collect(),
        room_members_changed,
        room_list_changed,
        native_attention_changed,
        live_signals_changed,
        space_members_changed,
    )
}

pub(crate) fn handle_user_profiles_updated(
    state: &mut AppState,
    profiles: Vec<crate::state::UserProfile>,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    let own_user_id = session_user_id(state).map(str::to_owned);
    // Preserve avatar thumbnails that are already known (Ready/Loading/Failed) so that
    // partial profile updates from room-list sync do not reset counterpart-profile
    // avatars to NotRequested and cause DM room avatar flicker.
    let known =
        super::avatar::collect_known_avatar_thumbnails(state, /*include_invites*/ false);
    let mut profiles_map: std::collections::BTreeMap<String, crate::state::UserProfile> = profiles
        .into_iter()
        .map(|profile| (profile.user_id.clone(), profile))
        .collect();
    for profile in profiles_map.values_mut() {
        super::avatar::preserve_avatar_thumbnail(&known, &mut profile.avatar);
    }
    let display_user_ids = profiles_map.keys().cloned().collect();
    for (user_id, mut profile) in profiles_map {
        if let Some(existing) = state.profile.users.get_mut(&user_id) {
            if profile
                .display_name
                .as_deref()
                .is_none_or(|display_name| display_name.trim().is_empty())
            {
                profile.display_name = existing.display_name.clone();
            }
            if profile.avatar.is_none() {
                profile.avatar = existing.avatar.clone();
            }
            existing.display_name = profile.display_name;
            existing.avatar = profile.avatar;
        } else {
            state.profile.users.insert(user_id, profile);
        }
    }
    crate::state::refresh_profile_user_display_projection(
        &mut state.profile,
        own_user_id.as_deref(),
    );
    let room_members_changed =
        refresh_open_room_settings_member_display_projection(state, own_user_id.as_deref());
    let room_list_changed =
        refresh_open_room_summary_display_projection(state, own_user_id.as_deref());
    let native_attention_changed =
        room_list_changed && refresh_native_attention_candidate_display_projection(state);
    let live_signals_changed = crate::state::refresh_live_typing_user_display_projection(
        &mut state.live_signals,
        &state.profile,
        own_user_id.as_deref(),
    );
    let space_members_changed = super::space_members::refresh_member_display_projection(state);
    profile_changed_effects(
        display_user_ids,
        room_members_changed,
        room_list_changed,
        native_attention_changed,
        live_signals_changed,
        space_members_changed,
    )
}

pub(crate) fn handle_local_user_aliases_loaded(
    state: &mut AppState,
    aliases: std::collections::BTreeMap<String, String>,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    let own_user_id = session_user_id(state).map(str::to_owned);
    let mut display_user_ids: Vec<String> = state.profile.local_aliases.keys().cloned().collect();
    state.profile.local_aliases = aliases
        .into_iter()
        .filter_map(|(user_id, alias)| {
            crate::state::normalize_local_user_alias(Some(alias))
                .map(|normalized| (user_id, normalized))
        })
        .collect();
    display_user_ids.extend(state.profile.local_aliases.keys().cloned());
    state.profile.local_alias_update = crate::state::LocalUserAliasUpdateState::Idle;
    crate::state::refresh_profile_user_display_projection(
        &mut state.profile,
        own_user_id.as_deref(),
    );
    let room_members_changed =
        refresh_open_room_settings_member_display_projection(state, own_user_id.as_deref());
    let room_list_changed =
        refresh_open_room_summary_display_projection(state, own_user_id.as_deref());
    let native_attention_changed =
        room_list_changed && refresh_native_attention_candidate_display_projection(state);
    let live_signals_changed = crate::state::refresh_live_typing_user_display_projection(
        &mut state.live_signals,
        &state.profile,
        own_user_id.as_deref(),
    );
    let space_members_changed = super::space_members::refresh_member_display_projection(state);
    profile_changed_effects(
        display_user_ids,
        room_members_changed,
        room_list_changed,
        native_attention_changed,
        live_signals_changed,
        space_members_changed,
    )
}

pub(crate) fn handle_local_user_alias_update_requested(
    state: &mut AppState,
    request_id: u64,
    user_id: String,
    alias: Option<String>,
) -> Vec<AppEffect> {
    if !is_session_ready(state) || !state.profile.local_alias_update.is_idle() {
        return Vec::new();
    }

    let own_user_id = session_user_id(state).map(str::to_owned);
    let display_user_ids = vec![user_id.clone()];
    if let Some(alias) = crate::state::normalize_local_user_alias(alias) {
        state.profile.local_aliases.insert(user_id, alias);
    } else {
        state.profile.local_aliases.remove(&user_id);
    }
    state.profile.local_alias_update =
        crate::state::LocalUserAliasUpdateState::Saving { request_id };
    crate::state::refresh_profile_user_display_projection(
        &mut state.profile,
        own_user_id.as_deref(),
    );
    let room_members_changed =
        refresh_open_room_settings_member_display_projection(state, own_user_id.as_deref());
    let room_list_changed =
        refresh_open_room_summary_display_projection(state, own_user_id.as_deref());
    let native_attention_changed =
        room_list_changed && refresh_native_attention_candidate_display_projection(state);
    let live_signals_changed = crate::state::refresh_live_typing_user_display_projection(
        &mut state.live_signals,
        &state.profile,
        own_user_id.as_deref(),
    );
    let space_members_changed = super::space_members::refresh_member_display_projection(state);
    profile_changed_effects(
        display_user_ids,
        room_members_changed,
        room_list_changed,
        native_attention_changed,
        live_signals_changed,
        space_members_changed,
    )
}

pub(crate) fn handle_local_user_alias_update_succeeded(
    state: &mut AppState,
    request_id: u64,
) -> Vec<AppEffect> {
    if state.profile.local_alias_update.request_id() != Some(request_id) {
        return Vec::new();
    }

    state.profile.local_alias_update = crate::state::LocalUserAliasUpdateState::Idle;
    vec![AppEffect::EmitUiEvent(UiEvent::ProfileChanged(
        Default::default(),
    ))]
}

pub(crate) fn handle_local_user_alias_update_failed(
    state: &mut AppState,
    request_id: u64,
    _message: String,
) -> Vec<AppEffect> {
    if state.profile.local_alias_update.request_id() != Some(request_id) {
        return Vec::new();
    }

    state.profile.local_alias_update = crate::state::LocalUserAliasUpdateState::Idle;
    state.errors.push(AppError {
        code: "local_user_alias_update_failed".to_owned(),
        message: LOCAL_USER_ALIAS_UPDATE_FAILED_MESSAGE.to_owned(),
        recoverable: true,
        reason: None,
    });
    vec![
        AppEffect::EmitUiEvent(UiEvent::ProfileChanged(Default::default())),
        AppEffect::EmitUiEvent(UiEvent::ErrorChanged),
    ]
}

pub(crate) fn handle_ignored_users_loaded(
    state: &mut AppState,
    user_ids: std::collections::BTreeSet<String>,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    state.profile.ignored_user_ids = user_ids;
    state.profile.ignored_user_update = crate::state::IgnoredUserUpdateState::Idle;

    let own_user_id = session_user_id(state).map(str::to_owned);
    let ignored = &state.profile.ignored_user_ids;
    state
        .live_signals
        .presence
        .retain(|user_id, _| !ignored.contains(user_id));

    let mut effects = vec![AppEffect::EmitUiEvent(UiEvent::ProfileChanged(
        Default::default(),
    ))];

    if state.room_list.active_filter == RoomListFilter::Invites {
        recompute_room_list_projection(state);
        effects.push(AppEffect::EmitUiEvent(UiEvent::RoomListChanged));
    }

    if !state.live_signals.presence.is_empty() || own_user_id.is_some() {
        effects.push(AppEffect::EmitUiEvent(UiEvent::LiveSignalsChanged));
    }

    effects
}

pub(crate) fn handle_ignored_user_update_requested(
    state: &mut AppState,
    request_id: u64,
    user_id: String,
    ignored: bool,
) -> Vec<AppEffect> {
    if !is_session_ready(state) || !state.profile.ignored_user_update.is_idle() {
        return Vec::new();
    }

    if ignored {
        state.profile.ignored_user_ids.insert(user_id.clone());
    } else {
        state.profile.ignored_user_ids.remove(&user_id);
    }
    state.profile.ignored_user_update = crate::state::IgnoredUserUpdateState::Saving { request_id };
    state.live_signals.presence.remove(&user_id);

    let mut effects = vec![AppEffect::EmitUiEvent(UiEvent::ProfileChanged(
        Default::default(),
    ))];

    if state.room_list.active_filter == RoomListFilter::Invites {
        recompute_room_list_projection(state);
        effects.push(AppEffect::EmitUiEvent(UiEvent::RoomListChanged));
    }

    effects.push(AppEffect::EmitUiEvent(UiEvent::LiveSignalsChanged));
    effects
}

pub(crate) fn handle_ignored_user_update_succeeded(
    state: &mut AppState,
    request_id: u64,
) -> Vec<AppEffect> {
    if state.profile.ignored_user_update.request_id() != Some(request_id) {
        return Vec::new();
    }

    state.profile.ignored_user_update = crate::state::IgnoredUserUpdateState::Idle;
    vec![AppEffect::EmitUiEvent(UiEvent::ProfileChanged(
        Default::default(),
    ))]
}

pub(crate) fn handle_ignored_user_update_failed(
    state: &mut AppState,
    request_id: u64,
    user_id: String,
    ignored: bool,
    _message: String,
) -> Vec<AppEffect> {
    if state.profile.ignored_user_update.request_id() != Some(request_id) {
        return Vec::new();
    }

    // Revert the optimistic mutation so the UI does not keep filtering
    // as if the failed operation succeeded.
    if ignored {
        state.profile.ignored_user_ids.remove(&user_id);
    } else {
        state.profile.ignored_user_ids.insert(user_id);
    }
    state.profile.ignored_user_update = crate::state::IgnoredUserUpdateState::Idle;
    state.errors.push(AppError {
        code: "ignored_user_update_failed".to_owned(),
        message: IGNORED_USER_UPDATE_FAILED_MESSAGE.to_owned(),
        recoverable: true,
        reason: None,
    });
    vec![
        AppEffect::EmitUiEvent(UiEvent::ProfileChanged(Default::default())),
        AppEffect::EmitUiEvent(UiEvent::ErrorChanged),
    ]
}

pub(crate) fn handle_profile_update_requested(
    state: &mut AppState,
    request_id: u64,
    request: crate::state::ProfileUpdateRequest,
) -> Vec<AppEffect> {
    if !is_session_ready(state) || !state.profile.update.is_idle() {
        return Vec::new();
    }

    state.profile.update = match request {
        crate::state::ProfileUpdateRequest::SetDisplayName { display_name } => {
            crate::state::ProfileUpdateState::SettingDisplayName {
                request_id,
                display_name,
            }
        }
        crate::state::ProfileUpdateRequest::SetAvatar {
            mime_type,
            byte_count,
        } => crate::state::ProfileUpdateState::SettingAvatar {
            request_id,
            mime_type,
            byte_count,
        },
    };
    vec![AppEffect::EmitUiEvent(UiEvent::ProfileChanged(
        Default::default(),
    ))]
}

pub(crate) fn handle_profile_update_succeeded(
    state: &mut AppState,
    request_id: u64,
    mut profile: crate::state::OwnProfile,
) -> Vec<AppEffect> {
    if state.profile.update.request_id() != Some(request_id) {
        return Vec::new();
    }

    let own_user_id = session_user_id(state).map(str::to_owned);
    state.profile.update = crate::state::ProfileUpdateState::Idle;
    preserve_own_avatar_thumbnail(&state.profile.own, &mut profile);
    state.profile.own = profile;
    crate::state::refresh_profile_user_display_projection(
        &mut state.profile,
        own_user_id.as_deref(),
    );
    let room_members_changed =
        refresh_open_room_settings_member_display_projection(state, own_user_id.as_deref());
    let room_list_changed =
        refresh_open_room_summary_display_projection(state, own_user_id.as_deref());
    let native_attention_changed =
        room_list_changed && refresh_native_attention_candidate_display_projection(state);
    let live_signals_changed = crate::state::refresh_live_typing_user_display_projection(
        &mut state.live_signals,
        &state.profile,
        own_user_id.as_deref(),
    );
    let space_members_changed = super::space_members::refresh_member_display_projection(state);
    profile_changed_effects(
        own_user_id.into_iter().collect(),
        room_members_changed,
        room_list_changed,
        native_attention_changed,
        live_signals_changed,
        space_members_changed,
    )
}

pub(crate) fn handle_profile_update_failed(
    state: &mut AppState,
    request_id: u64,
    message: String,
) -> Vec<AppEffect> {
    if state.profile.update.request_id() != Some(request_id) {
        return Vec::new();
    }

    state.profile.update = crate::state::ProfileUpdateState::Idle;
    state.errors.push(AppError {
        code: "profile_update_failed".to_owned(),
        message,
        recoverable: true,
        reason: None,
    });
    vec![
        AppEffect::EmitUiEvent(UiEvent::ProfileChanged(Default::default())),
        AppEffect::EmitUiEvent(UiEvent::ErrorChanged),
    ]
}

/// Finding the entries first keeps the update from copying unaffected ones.
fn users_with_avatar(
    users: &crate::state::SharedMap<String, crate::state::UserProfile>,
    mxc_uri: &str,
) -> Vec<String> {
    users
        .iter()
        .filter(|(_, user)| {
            user.avatar
                .as_ref()
                .is_some_and(|avatar| avatar.mxc_uri == mxc_uri)
        })
        .map(|(key, _)| key.clone())
        .collect()
}

pub(crate) fn handle_avatar_thumbnail_updated(
    state: &mut AppState,
    mxc_uri: String,
    thumbnail: AvatarThumbnailState,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }

    let mut profile_changed = false;
    let mut room_list_changed = false;
    let mut live_signals_changed = false;
    let mut changed_user_ids = Vec::new();

    if update_avatar_thumbnail(&mut state.profile.own.avatar, &mxc_uri, thumbnail.clone()) {
        profile_changed = true;
        if let Some(user_id) = session_user_id(state) {
            changed_user_ids.push(user_id.to_owned());
        }
    }
    for key in users_with_avatar(&state.profile.users, &mxc_uri) {
        if let Some(user) = state.profile.users.get_mut(&key)
            && update_avatar_thumbnail(&mut user.avatar, &mxc_uri, thumbnail.clone())
        {
            profile_changed = true;
            changed_user_ids.push(user.user_id.clone());
        }
    }
    let affected_rooms: Vec<(String, Vec<String>)> = state
        .profile
        .room_users
        .iter()
        .map(|(room_id, users)| (room_id, users_with_avatar(users, &mxc_uri)))
        .filter(|(_, keys)| !keys.is_empty())
        .map(|(room_id, keys)| (room_id.clone(), keys))
        .collect();
    for (room_id, keys) in affected_rooms {
        let Some(room_users) = state.profile.room_users.get_mut(&room_id) else {
            continue;
        };
        for key in keys {
            if let Some(user) = room_users.get_mut(&key)
                && update_avatar_thumbnail(&mut user.avatar, &mxc_uri, thumbnail.clone())
            {
                profile_changed = true;
                changed_user_ids.push(user.user_id.clone());
            }
        }
    }

    for index in 0..state.rooms.len() {
        let matches_source = state
            .rooms
            .get(index)
            .and_then(|room| room.avatar.as_ref())
            .is_some_and(|avatar| avatar.mxc_uri == mxc_uri);
        if !matches_source {
            continue;
        }
        if let Some(room) = state.rooms.get_mut(index) {
            room_list_changed |=
                update_avatar_thumbnail(&mut room.avatar, &mxc_uri, thumbnail.clone());
        }
    }
    for space in &mut state.spaces {
        room_list_changed |=
            update_avatar_thumbnail(&mut space.avatar, &mxc_uri, thumbnail.clone());
    }
    for invite in &mut state.invites {
        room_list_changed |=
            update_avatar_thumbnail(&mut invite.avatar, &mxc_uri, thumbnail.clone());
    }
    let rooms_to_update: Vec<String> = state
        .live_signals
        .rooms
        .iter()
        .filter(|(_, room)| {
            room.receipt_summaries().any(|summary| {
                summary.readers.iter().any(|reader| {
                    reader.avatar.as_ref().is_some_and(|avatar| {
                        avatar.mxc_uri == mxc_uri && avatar.thumbnail != thumbnail
                    })
                })
            })
        })
        .map(|(room_id, _)| room_id.clone())
        .collect();
    for room_id in rooms_to_update {
        let Some(room) = state.live_signals.rooms.get_mut(&room_id) else {
            continue;
        };
        for summary in room.receipt_summaries_mut() {
            for reader in &mut summary.readers {
                if update_avatar_thumbnail(&mut reader.avatar, &mxc_uri, thumbnail.clone()) {
                    live_signals_changed = true;
                    changed_user_ids.push(reader.user_id.clone());
                }
            }
        }
    }

    changed_user_ids.sort_unstable();
    changed_user_ids.dedup();

    if room_list_changed {
        recompute_room_list_projection(state);
    }

    let mut effects = Vec::new();
    if profile_changed || !changed_user_ids.is_empty() {
        effects.push(AppEffect::EmitUiEvent(UiEvent::ProfileChanged(
            crate::ProfileDisplayChange {
                user_ids: changed_user_ids,
            },
        )));
    }
    if room_list_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::RoomListChanged));
    }
    if live_signals_changed {
        effects.push(AppEffect::EmitUiEvent(UiEvent::LiveSignalsChanged));
    }
    effects
}

pub(crate) fn update_avatar_thumbnail(
    avatar: &mut Option<AvatarImage>,
    mxc_uri: &str,
    thumbnail: AvatarThumbnailState,
) -> bool {
    let Some(current) = avatar.as_mut() else {
        return false;
    };
    if current.mxc_uri != mxc_uri || current.thumbnail == thumbnail {
        return false;
    }
    current.thumbnail = thumbnail;
    true
}

// Own metadata is authoritative about the source, not a reset of its download.
// Preserve from this owner only: another copy of the same source may be stale.
fn preserve_own_avatar_thumbnail(
    previous: &crate::state::OwnProfile,
    incoming: &mut crate::state::OwnProfile,
) {
    if let (Some(previous), Some(incoming)) = (&previous.avatar, &mut incoming.avatar)
        && previous.mxc_uri == incoming.mxc_uri
        && incoming.thumbnail == AvatarThumbnailState::NotRequested
    {
        incoming.thumbnail = previous.thumbnail.clone();
    }
}
