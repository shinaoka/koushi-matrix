//! Reducer for custom emoji and sticker image packs (#52).
//!
//! State-machine contract: docs/architecture/state-machine.md,
//! "Image Packs And Stickers (#52)".

use std::collections::BTreeMap;

use crate::{
    effect::{AppEffect, UiEvent},
    state::{
        AppState, AvatarThumbnailState, ImagePack, ImagePackScope, ImagePacksFailureKind,
        ImagePacksLoadState, ImagePacksOperation, ImagePacksOperationState,
        ImagePacksPendingMutation, normalize_image_pack,
    },
};

use super::is_session_ready;

fn changed() -> Vec<AppEffect> {
    vec![AppEffect::EmitUiEvent(UiEvent::ImagePacksChanged)]
}

fn normalize_room_packs(packs: Vec<ImagePack>) -> Vec<ImagePack> {
    let mut normalized: Vec<ImagePack> = packs.into_iter().map(normalize_image_pack).collect();
    normalized.sort_by(|a, b| match (&a.scope, &b.scope) {
        (
            ImagePackScope::Room { state_key: ka, .. },
            ImagePackScope::Room { state_key: kb, .. },
        ) => ka.cmp(kb),
        _ => a.scope.cmp(&b.scope),
    });
    normalized
}

fn normalize_room_packs_map(
    room_packs: BTreeMap<String, Vec<ImagePack>>,
) -> BTreeMap<String, Vec<ImagePack>> {
    room_packs
        .into_iter()
        .filter_map(|(room_id, packs)| {
            let normalized = normalize_room_packs(packs);
            (!normalized.is_empty()).then_some((room_id, normalized))
        })
        .collect()
}

fn apply_scope_reconciliation(
    state: &mut AppState,
    scope: &ImagePackScope,
    pack: Option<ImagePack>,
) {
    match scope {
        ImagePackScope::Account => {
            state.image_packs.account_pack = pack.map(normalize_image_pack);
        }
        ImagePackScope::Room { room_id, state_key } => {
            let entry = state
                .image_packs
                .room_packs
                .entry(room_id.clone())
                .or_default();
            entry.retain(|existing| {
                !matches!(
                    &existing.scope,
                    ImagePackScope::Room { state_key: k, .. } if k == state_key
                )
            });
            if let Some(updated) = pack {
                entry.push(normalize_image_pack(updated));
                entry.sort_by(|a, b| a.scope.cmp(&b.scope));
            }
            if entry.is_empty() {
                state.image_packs.room_packs.remove(room_id);
            }
        }
    }
    if !matches!(state.image_packs.load, ImagePacksLoadState::Loading { .. }) {
        state.image_packs.load = ImagePacksLoadState::Loaded;
    }
}

pub(crate) fn handle_hydrated(
    state: &mut AppState,
    account_pack: Option<ImagePack>,
    room_packs: BTreeMap<String, Vec<ImagePack>>,
) -> Vec<AppEffect> {
    if !is_session_ready(state)
        || matches!(state.image_packs.load, ImagePacksLoadState::Loading { .. })
    {
        return Vec::new();
    }
    state.image_packs.account_pack = account_pack.map(normalize_image_pack);
    for (room_id, packs) in normalize_room_packs_map(room_packs) {
        state.image_packs.room_packs.insert(room_id, packs);
    }
    state.image_packs.load = ImagePacksLoadState::Loaded;
    changed()
}

pub(crate) fn handle_load_requested(state: &mut AppState, request_id: u64) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    state.image_packs.load = ImagePacksLoadState::Loading { request_id };
    changed()
}

pub(crate) fn handle_loaded(
    state: &mut AppState,
    request_id: u64,
    account_pack: Option<ImagePack>,
    room_packs: BTreeMap<String, Vec<ImagePack>>,
) -> Vec<AppEffect> {
    if !is_session_ready(state)
        || state.image_packs.load != (ImagePacksLoadState::Loading { request_id })
    {
        return Vec::new();
    }
    state.image_packs.account_pack = account_pack.map(normalize_image_pack);
    for (room_id, packs) in room_packs {
        let normalized = normalize_room_packs(packs);
        if normalized.is_empty() {
            state.image_packs.room_packs.remove(&room_id);
        } else {
            state.image_packs.room_packs.insert(room_id, normalized);
        }
    }
    state.image_packs.load = ImagePacksLoadState::Loaded;
    changed()
}

pub(crate) fn handle_load_failed(
    state: &mut AppState,
    request_id: u64,
    failure_kind: ImagePacksFailureKind,
) -> Vec<AppEffect> {
    if state.image_packs.load != (ImagePacksLoadState::Loading { request_id }) {
        return Vec::new();
    }
    state.image_packs.load = ImagePacksLoadState::Failed {
        request_id,
        failure_kind,
    };
    changed()
}

pub(crate) fn handle_room_updated(
    state: &mut AppState,
    room_id: String,
    packs: Vec<ImagePack>,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    let normalized = normalize_room_packs(packs);
    if normalized.is_empty() {
        state.image_packs.room_packs.remove(&room_id);
    } else {
        state.image_packs.room_packs.insert(room_id, normalized);
    }
    changed()
}

pub(crate) fn handle_mutation_requested(
    state: &mut AppState,
    request_id: u64,
    operation: ImagePacksOperation,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    let pending = ImagePacksPendingMutation {
        request_id,
        operation,
    };
    if !state.image_packs.pending_mutations.contains(&pending) {
        state.image_packs.pending_mutations.push(pending);
    }
    state.image_packs.operation = ImagePacksOperationState::Working {
        request_id,
        operation,
    };
    changed()
}

fn settle_pending_mutation(
    state: &mut AppState,
    request_id: u64,
    operation: ImagePacksOperation,
    reconciles: bool,
) -> bool {
    let pending = &mut state.image_packs.pending_mutations;
    let Some(index) = pending
        .iter()
        .position(|entry| entry.request_id == request_id && entry.operation == operation)
    else {
        return false;
    };
    if reconciles {
        pending.drain(..=index);
    } else {
        pending.remove(index);
    }
    true
}

fn is_active_mutation(state: &AppState, request_id: u64, operation: ImagePacksOperation) -> bool {
    state.image_packs.operation
        == (ImagePacksOperationState::Working {
            request_id,
            operation,
        })
}

pub(crate) fn handle_mutation_succeeded(
    state: &mut AppState,
    request_id: u64,
    operation: ImagePacksOperation,
    scope: ImagePackScope,
    pack: Option<ImagePack>,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    let active = is_active_mutation(state, request_id, operation);
    let pending = settle_pending_mutation(state, request_id, operation, true);
    if !active && !pending {
        return Vec::new();
    }
    if operation != ImagePacksOperation::ExportPack {
        apply_scope_reconciliation(state, &scope, pack);
    }
    if active {
        state.image_packs.operation = ImagePacksOperationState::Succeeded {
            request_id,
            operation,
        };
    }
    changed()
}

pub(crate) fn handle_mutation_failed(
    state: &mut AppState,
    request_id: u64,
    operation: ImagePacksOperation,
    failure_kind: ImagePacksFailureKind,
    reconciled: Option<(ImagePackScope, Option<ImagePack>)>,
) -> Vec<AppEffect> {
    let active = is_active_mutation(state, request_id, operation);
    let pending = settle_pending_mutation(state, request_id, operation, reconciled.is_some());
    if !active && !pending {
        return Vec::new();
    }
    if let Some((scope, pack)) = reconciled {
        apply_scope_reconciliation(state, &scope, pack);
    }
    if active {
        state.image_packs.operation = ImagePacksOperationState::Failed {
            request_id,
            operation,
            failure_kind,
        };
    }
    changed()
}

/// Maximum idle (`Ready` / `Failed` / `NotRequested`) image-pack thumbnail
/// metadata records retained in `AppState`, matching the 256-entry byte cache
/// cap (#2605). Active `Loading` requests are bounded separately by the same
/// cap, so in-flight work is never evicted by idle metadata pressure.
pub const MAX_IMAGE_PACK_THUMBNAIL_METADATA_ENTRIES: usize = 256;

fn is_live_thumbnail_request(state: &AvatarThumbnailState) -> bool {
    matches!(state, AvatarThumbnailState::Loading { .. })
}

fn enforce_thumbnail_metadata_bound(state: &mut AppState) {
    // Each class (idle, live) evicts its least recently used entry first: a
    // just-`Ready` visible thumbnail is the most recent, never the victim.
    let packs = &mut state.image_packs;
    crate::state::bound_metadata(
        &mut packs.thumbnails,
        &mut packs.thumbnail_recency,
        MAX_IMAGE_PACK_THUMBNAIL_METADATA_ENTRIES,
        is_live_thumbnail_request,
    );
}

pub(crate) fn handle_thumbnail_requested(
    state: &mut AppState,
    request_id: u64,
    mxc_uri: String,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    if matches!(
        state.image_packs.thumbnails.get(&mxc_uri),
        Some(AvatarThumbnailState::Loading { .. })
    ) {
        state.image_packs.thumbnail_recency.touch(&mxc_uri);
        return Vec::new();
    }
    state.image_packs.thumbnail_recency.touch(&mxc_uri);
    state
        .image_packs
        .thumbnails
        .insert(mxc_uri, AvatarThumbnailState::Loading { request_id });
    enforce_thumbnail_metadata_bound(state);
    changed()
}

pub(crate) fn handle_thumbnail_updated(
    state: &mut AppState,
    mxc_uri: String,
    thumbnail: AvatarThumbnailState,
) -> Vec<AppEffect> {
    if !is_session_ready(state) {
        return Vec::new();
    }
    if state.image_packs.thumbnails.get(&mxc_uri) == Some(&thumbnail) {
        state.image_packs.thumbnail_recency.touch(&mxc_uri);
        return Vec::new();
    }
    state.image_packs.thumbnail_recency.touch(&mxc_uri);
    state.image_packs.thumbnails.insert(mxc_uri, thumbnail);
    enforce_thumbnail_metadata_bound(state);
    changed()
}
