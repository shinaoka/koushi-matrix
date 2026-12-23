//! `profile` ownership for AccountActor.

use std::{collections::BTreeSet, future::Future, sync::Arc, time::Duration};

use koushi_sdk::MatrixClientSession;
use koushi_state::{
    AppAction, AvatarImage, AvatarThumbnailFailureKind, AvatarThumbnailState, OwnProfile,
    PresenceKind,
};
use matrix_sdk::media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings};
use matrix_sdk::ruma::events::room::MediaSource as SdkMediaSource;
use matrix_sdk::ruma::{MxcUri, OwnedMxcUri};
use matrix_sdk_base::media::store::IgnoreMediaRetentionPolicy;
use tokio::sync::Semaphore;

use crate::media_download::{
    MEDIA_DOWNLOAD_AVATAR_MAX_BYTES, MEDIA_DOWNLOAD_PREVIEW_TIMEOUT, MediaDownloadError,
    fetch_bounded_media_bytes,
};
use crate::renderable_thumbnail::{
    AVATAR_THUMBNAIL_IDENTITY, AVATAR_THUMBNAIL_LONG_EDGE, RenderableThumbnailContent,
    RenderableThumbnailKind, clear_renderable_thumbnail_cache_for_account,
    retire_renderable_thumbnail_source_for_account, store_renderable_thumbnail_variant_for_account,
};
use crate::room::RoomMessage;
use crate::timeline::TimelineMessage;
use koushi_protocol::event::{AccountEvent, CoreEvent, LiveSignalsEvent};
use koushi_protocol::failure::{CoreFailure, ProfileFailureKind};
use koushi_protocol::ids::{AccountKey, RequestId};

use super::actor::{AccountActor, AccountMessage};

/// Maximum number of concurrent avatar thumbnail downloads. Bounded to avoid
/// flooding the SDK media layer with parallel requests during large room joins.
pub(super) const AVATAR_DOWNLOAD_CONCURRENCY: usize = 6;
pub(super) const AVATAR_DOWNLOAD_QUEUE_CAPACITY: usize = 256;
const AVATAR_DOWNLOAD_MAX_ATTEMPTS: usize = 2;

/// Largest fetched avatar source that may stay in the keyed SDK media store
/// (#2509).
///
/// The store is what makes an avatar render offline and after a restart, and it
/// retains the bytes the homeserver served — not the `120 px` WebP this module
/// keeps in the byte-budgeted [`RenderableThumbnailCache`]. A server that
/// serves an unfitted original on the `File` fallback (or a thumbnail far larger
/// than an avatar slot) would otherwise pin that original in encrypted SQLite
/// for the lifetime of the account. Oversized sources are still decoded and
/// retained as a bounded thumbnail; the store copy is then replaced by it.
pub(super) const AVATAR_MEDIA_STORE_PERSIST_MAX_BYTES: usize = 1024 * 1024;

/// Whether a fetched avatar source is too large to keep in the SDK media store.
pub(super) fn avatar_source_exceeds_store_persist_cap(byte_count: usize) -> bool {
    byte_count > AVATAR_MEDIA_STORE_PERSIST_MAX_BYTES
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AvatarAdmission {
    Active,
    Pending,
    Capacity,
}

fn avatar_admission(active_fetches: usize, pending_fetches: usize) -> AvatarAdmission {
    if active_fetches < AVATAR_DOWNLOAD_CONCURRENCY {
        AvatarAdmission::Active
    } else if pending_fetches < AVATAR_DOWNLOAD_QUEUE_CAPACITY {
        AvatarAdmission::Pending
    } else {
        AvatarAdmission::Capacity
    }
}

const ACCOUNT_HYDRATION_TIMEOUT: Duration = Duration::from_secs(10);

async fn account_hydration_actions_from_session(
    session: &MatrixClientSession,
) -> (Vec<AppAction>, Option<BTreeSet<String>>) {
    let mut actions = Vec::new();
    let mut ignored_user_ids = None;

    if let Some(action) = own_profile_action_from_session(session).await {
        actions.push(action);
    }
    if let Some(action) = local_user_aliases_action_from_session(session).await {
        actions.push(action);
    }
    if let Some(action) = saved_messages_action_from_session(session).await {
        actions.push(action);
    }
    if let Some(action) = image_packs_action_from_session(session).await {
        actions.push(action);
    }
    if let Some(action) = ignored_user_ids_action_from_session(session).await {
        if let AppAction::IgnoredUsersLoaded { ref user_ids } = action {
            ignored_user_ids = Some(user_ids.clone());
        }
        actions.push(action);
    }

    (actions, ignored_user_ids)
}

async fn own_profile_action_from_session(session: &MatrixClientSession) -> Option<AppAction> {
    crate::executor::timeout(
        ACCOUNT_HYDRATION_TIMEOUT,
        koushi_sdk::get_own_profile(session),
    )
    .await
    .ok()?
    .ok()
    .map(map_matrix_own_profile)
    .map(|profile| AppAction::OwnProfileUpdated { profile })
}

async fn local_user_aliases_action_from_session(
    session: &MatrixClientSession,
) -> Option<AppAction> {
    crate::executor::timeout(
        ACCOUNT_HYDRATION_TIMEOUT,
        koushi_sdk::get_local_user_aliases(session),
    )
    .await
    .ok()?
    .ok()
    .map(|aliases| AppAction::LocalUserAliasesLoaded {
        aliases: aliases.aliases,
    })
}

async fn saved_messages_action_from_session(session: &MatrixClientSession) -> Option<AppAction> {
    crate::executor::timeout(
        ACCOUNT_HYDRATION_TIMEOUT,
        koushi_sdk::get_saved_messages(session),
    )
    .await
    .ok()?
    .ok()
    .map(|saved| AppAction::SavedMessagesHydrated { items: saved.items })
}

async fn image_packs_action_from_session(session: &MatrixClientSession) -> Option<AppAction> {
    crate::executor::timeout(
        ACCOUNT_HYDRATION_TIMEOUT,
        koushi_sdk::get_user_emotes_pack(session),
    )
    .await
    .ok()?
    .ok()
    .map(|account_pack| AppAction::ImagePacksHydrated {
        account_pack,
        room_packs: std::collections::BTreeMap::new(),
    })
}

async fn ignored_user_ids_action_from_session(session: &MatrixClientSession) -> Option<AppAction> {
    crate::executor::timeout(
        ACCOUNT_HYDRATION_TIMEOUT,
        koushi_sdk::get_ignored_user_list(session),
    )
    .await
    .ok()?
    .ok()
    .map(|user_ids| AppAction::IgnoredUsersLoaded { user_ids })
}

fn map_matrix_own_profile(profile: koushi_sdk::MatrixOwnProfile) -> OwnProfile {
    OwnProfile {
        display_name: profile.display_name,
        avatar: profile.avatar_mxc_uri.map(|mxc_uri| AvatarImage {
            mxc_uri,
            thumbnail: AvatarThumbnailState::NotRequested,
        }),
    }
}

async fn retry_avatar_thumbnail_fetch<F, Fut>(
    mut fetch: F,
) -> Result<AvatarThumbnailState, AvatarThumbnailFailureKind>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<AvatarThumbnailState, AvatarThumbnailFailureKind>>,
{
    for attempt in 1..=AVATAR_DOWNLOAD_MAX_ATTEMPTS {
        match fetch().await {
            Err(AvatarThumbnailFailureKind::Network) if attempt < AVATAR_DOWNLOAD_MAX_ATTEMPTS => {}
            result => return result,
        }
    }
    unreachable!("avatar retry loop always returns on its final attempt")
}

fn avatar_thumbnail_for_request(
    thumbnail: &AvatarThumbnailState,
    request_id: RequestId,
) -> AvatarThumbnailState {
    match thumbnail {
        AvatarThumbnailState::Failed { kind, .. } => AvatarThumbnailState::Failed {
            request_id: request_id.sequence,
            kind: *kind,
        },
        other => other.clone(),
    }
}

/// Replace the SDK media store copy of an oversized avatar source with the
/// bounded thumbnail (#2509).
///
/// The store is the only persistent copy an avatar has, so dropping it would
/// regress offline rendering after a restart or after the in-memory thumbnail
/// cache is evicted. Instead the stored bytes are overwritten with the `120 px`
/// WebP this module already retains: the avatar still renders offline, and what
/// stays in encrypted SQLite is bounded by [`AVATAR_MEDIA_STORE_PERSIST_MAX_BYTES`]
/// rather than by whatever original the homeserver served.
///
/// A store failure is not a download failure: the avatar is already in hand and
/// retained as a bounded thumbnail, so the replacement is best-effort.
async fn persist_bounded_oversized_avatar_source(
    session: &MatrixClientSession,
    request: &MediaRequestParameters,
    byte_count: usize,
    bounded: Vec<u8>,
) {
    let bounded_len = bounded.len();
    // A bounded copy that itself exceeds the cap (it cannot: the avatar entry
    // cap is far below it) is removed rather than written.
    if avatar_source_exceeds_store_persist_cap(bounded_len) {
        remove_rejected_avatar_source(session, request, byte_count).await;
        return;
    }
    // `Yes` because the retention policy would otherwise make the store skip a
    // write it considers already cached, leaving the oversized row in place.
    let client = session.client();
    let replaced = async {
        let store = client.media_store().lock().await.ok()?;
        store
            .add_media_content(request, bounded, IgnoreMediaRetentionPolicy::Yes)
            .await
            .ok()
    }
    .await
    .is_some();
    koushi_diagnostics::record(
        koushi_diagnostics::DiagnosticEvent::new(
            koushi_diagnostics::DiagnosticLevel::Info,
            "core.avatar_media_store",
            if replaced {
                "oversize_replaced_with_bounded_copy"
            } else {
                "oversize_replace_failed"
            },
        )
        .field(koushi_diagnostics::DiagnosticField::count(
            "byte_count",
            byte_count as u64,
        ))
        .field(koushi_diagnostics::DiagnosticField::count(
            "bounded_bytes",
            bounded_len as u64,
        ))
        .field(koushi_diagnostics::DiagnosticField::count(
            "max_bytes",
            AVATAR_MEDIA_STORE_PERSIST_MAX_BYTES as u64,
        )),
    );
}

/// Persist an accepted avatar source within the cap, as `get_media_content`'s
/// own cache write would have (best-effort: the avatar is already in hand).
async fn write_avatar_store_copy(
    session: &MatrixClientSession,
    request: &MediaRequestParameters,
    bytes: Vec<u8>,
) {
    let client = session.client();
    if let Ok(store) = client.media_store().lock().await {
        let _ = store
            .add_media_content(request, bytes, IgnoreMediaRetentionPolicy::No)
            .await;
    }
}

/// Delete the keyed SDK store row of an avatar source this module rejected
/// (#2509 review round 2).
///
/// Fetches no longer write the store before preparation, so this only removes
/// a row a store hit came from (written before that ordering, by an older
/// build): without it an undecodable or over-cap row would be served from the
/// store on every retry. Best-effort: a store failure is reported, not
/// propagated, because the avatar fetch has already failed.
async fn remove_rejected_avatar_source(
    session: &MatrixClientSession,
    request: &MediaRequestParameters,
    byte_count: usize,
) {
    let removed = session
        .client()
        .media()
        .remove_media_content(request)
        .await
        .is_ok();
    koushi_diagnostics::record(
        koushi_diagnostics::DiagnosticEvent::new(
            koushi_diagnostics::DiagnosticLevel::Info,
            "core.avatar_media_store",
            if removed {
                "rejected_source_removed"
            } else {
                "rejected_source_remove_failed"
            },
        )
        .field(koushi_diagnostics::DiagnosticField::count(
            "byte_count",
            byte_count as u64,
        )),
    );
}

pub(crate) async fn download_avatar_thumbnail(
    session: &MatrixClientSession,
    mxc_uri: &str,
) -> Result<AvatarThumbnailState, AvatarThumbnailFailureKind> {
    let mxc = <&MxcUri>::from(mxc_uri);
    if !mxc.is_valid() {
        return Err(AvatarThumbnailFailureKind::Unsupported);
    }
    let uri: OwnedMxcUri = mxc.to_owned();
    // #2509 review round 2: the keyed store is read first (offline/restart), but
    // a network fetch does *not* write it (`use_cache = false`). The store is
    // written only after this module accepted the source, with bytes it chose,
    // so a source that fails preparation — or a fetch cancelled before the
    // write — never leaves an unbounded or rejected row behind.
    let fetch = |format: MediaFormat| {
        let uri = uri.clone();
        async move {
            let request = MediaRequestParameters {
                source: SdkMediaSource::Plain(uri),
                format,
            };
            let client = session.client();
            let media = client.media();
            if let Ok(Some(bytes)) = media.get_cached_media_content(&request).await {
                if bytes.len() as u64 > MEDIA_DOWNLOAD_AVATAR_MAX_BYTES {
                    remove_rejected_avatar_source(session, &request, bytes.len()).await;
                    return Err(AvatarThumbnailFailureKind::TooLarge);
                }
                return Ok((bytes, true));
            }
            fetch_bounded_media_bytes(
                &client,
                &request,
                MEDIA_DOWNLOAD_AVATAR_MAX_BYTES,
                MEDIA_DOWNLOAD_PREVIEW_TIMEOUT,
            )
            .await
            .map(|bytes| (bytes, false))
            .map_err(|error| match error {
                MediaDownloadError::TooLarge => AvatarThumbnailFailureKind::TooLarge,
                MediaDownloadError::Forbidden => AvatarThumbnailFailureKind::Forbidden,
                _ => AvatarThumbnailFailureKind::Network,
            })
        }
    };

    // #1396: ask for a homeserver thumbnail sized from the display slot, exactly
    // as timeline media does. Only a failed thumbnail request downloads the
    // original, and that original is resized before it is retained.
    let avatar_long_edge = matrix_sdk::ruma::UInt::try_from(u64::from(AVATAR_THUMBNAIL_LONG_EDGE))
        .expect("the avatar long edge fits a UInt");
    let thumbnail_format = MediaFormat::Thumbnail(MediaThumbnailSettings::new(
        avatar_long_edge,
        avatar_long_edge,
    ));
    let ((source_bytes, from_store), resolution, source_format) =
        match fetch(thumbnail_format.clone()).await {
            Ok(fetched) => (fetched, AvatarResolution::ServerThumbnail, thumbnail_format),
            Err(AvatarThumbnailFailureKind::TooLarge) => {
                return Err(AvatarThumbnailFailureKind::TooLarge);
            }
            Err(_) => {
                let fetched = fetch(MediaFormat::File).await?;
                (fetched, AvatarResolution::LocalResize, MediaFormat::File)
            }
        };
    let source_byte_count = source_bytes.len();
    let oversized = avatar_source_exceeds_store_persist_cap(source_byte_count);
    let policy = koushi_media::ImagePreparationPolicy {
        target_long_edge: AVATAR_THUMBNAIL_LONG_EDGE,
        quality_percent: 82,
    };
    let source_request = MediaRequestParameters {
        source: SdkMediaSource::Plain(uri.clone()),
        format: source_format,
    };
    // A fetched source within the cap is what the store keeps (it is at most
    // 1 MiB, so the copy is bounded); an oversized one is replaced by the
    // bounded thumbnail below. A store hit is already persisted.
    let original_copy = (!from_store && !oversized).then(|| source_bytes.clone());
    let (content, resolution) = match prepare_avatar_content(source_bytes, resolution, &policy) {
        Ok(prepared) => prepared,
        Err(failure) => {
            // Only a row written before this ordering existed can be here.
            if from_store {
                remove_rejected_avatar_source(session, &source_request, source_byte_count).await;
            }
            return Err(failure);
        }
    };
    let bounded_copy = oversized.then(|| content.bytes.clone());
    let stored = match store_renderable_thumbnail_variant_for_account(
        RenderableThumbnailKind::Avatar,
        session.info.user_id.as_str(),
        mxc_uri,
        AVATAR_THUMBNAIL_IDENTITY,
        content,
    ) {
        Ok(stored) => stored,
        Err(_) => {
            if from_store {
                remove_rejected_avatar_source(session, &source_request, source_byte_count).await;
            }
            return Err(AvatarThumbnailFailureKind::Unsupported);
        }
    };
    // Accepted: persist what the never-evicted encrypted store may keep — the
    // source itself when it fits the cap, else the bounded thumbnail (also
    // replacing an oversized row a store hit came from).
    if let Some(original) = original_copy {
        write_avatar_store_copy(session, &source_request, original).await;
    } else if let Some(bounded) = bounded_copy {
        persist_bounded_oversized_avatar_source(
            session,
            &source_request,
            source_byte_count,
            bounded,
        )
        .await;
    }
    // Only a stored avatar counts as a resolution; a rejected store is a
    // failure and is counted by the caller.
    koushi_diagnostics::increment_counter(resolution.counter());
    Ok(stored)
}

/// Size fetched avatar bytes for the display slot (#1396).
///
/// Everything decodable is re-encoded to WebP inside
/// [`AVATAR_THUMBNAIL_LONG_EDGE`], so what lands in the cache is never the
/// original upload. Content that cannot be decoded (GIF, animated WebP/PNG) is
/// passed through with its own bytes and dimensions, bounded by the avatar
/// per-entry cap at store time.
pub(super) fn prepare_avatar_content(
    source_bytes: Vec<u8>,
    fetch_resolution: AvatarResolution,
    policy: &koushi_media::ImagePreparationPolicy,
) -> Result<(RenderableThumbnailContent, AvatarResolution), AvatarThumbnailFailureKind> {
    match koushi_media::prepare_image_output_fitted(
        &source_bytes,
        "avatar",
        AVATAR_THUMBNAIL_LONG_EDGE,
        koushi_media::ImageOutputFormat::WebP,
        policy,
    ) {
        Ok(variant) => Ok((
            RenderableThumbnailContent {
                bytes: variant.bytes,
                mime_type: Some(variant.mime_type),
                width: Some(u64::from(variant.dimensions.0)),
                height: Some(u64::from(variant.dimensions.1)),
            },
            fetch_resolution,
        )),
        Err(koushi_media::ImagePreparationError::UnsupportedFormat) => {
            let dimensions = koushi_media::probe_image_dimensions(&source_bytes);
            Ok((
                RenderableThumbnailContent {
                    bytes: source_bytes,
                    mime_type: None,
                    width: dimensions.map(|(width, _)| u64::from(width)),
                    height: dimensions.map(|(_, height)| u64::from(height)),
                },
                AvatarResolution::OriginalPassthrough,
            ))
        }
        Err(_) => Err(AvatarThumbnailFailureKind::Unsupported),
    }
}

/// How a retained avatar thumbnail was produced (#1396).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AvatarResolution {
    ServerThumbnail,
    LocalResize,
    OriginalPassthrough,
    Failure,
}

impl AvatarResolution {
    fn counter(self) -> &'static str {
        match self {
            Self::ServerThumbnail => "avatar_resolution_server_thumbnail",
            Self::LocalResize => "avatar_resolution_local_resize",
            Self::OriginalPassthrough => "avatar_resolution_original_passthrough",
            Self::Failure => "avatar_resolution_failure",
        }
    }
}

fn classify_profile_error(error: &koushi_sdk::MatrixProfileError) -> ProfileFailureKind {
    match error.failure_kind() {
        koushi_sdk::MatrixProfileFailureKind::Forbidden => ProfileFailureKind::Forbidden,
        koushi_sdk::MatrixProfileFailureKind::Network => ProfileFailureKind::Network,
        koushi_sdk::MatrixProfileFailureKind::InvalidMimeType => {
            ProfileFailureKind::InvalidMimeType
        }
        koushi_sdk::MatrixProfileFailureKind::Sdk => ProfileFailureKind::Sdk,
    }
}

fn classify_ignored_user_list_error(
    error: &koushi_sdk::MatrixIgnoredUserListError,
) -> koushi_protocol::failure::ReportFailureKind {
    use koushi_protocol::failure::ReportFailureKind;
    use koushi_sdk::MatrixIgnoredUserListFailureKind;
    match error.failure_kind() {
        MatrixIgnoredUserListFailureKind::Forbidden => ReportFailureKind::Forbidden,
        MatrixIgnoredUserListFailureKind::Network => ReportFailureKind::Network,
        MatrixIgnoredUserListFailureKind::InvalidUserId => ReportFailureKind::InvalidUserId,
        MatrixIgnoredUserListFailureKind::Sdk => ReportFailureKind::Sdk,
    }
}

impl AccountActor {
    pub(super) async fn handle_set_presence(&self, request_id: RequestId, presence: PresenceKind) {
        let Some(session) = &self.session else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        let user_id = session.info.user_id.clone();
        let _ = self
            .action_tx
            .send(vec![AppAction::PresenceUpdated {
                user_id: user_id.clone(),
                presence,
            }])
            .await;
        self.emit(CoreEvent::LiveSignals(LiveSignalsEvent::PresenceSet {
            request_id,
            presence,
        }));
        self.emit(CoreEvent::LiveSignals(LiveSignalsEvent::PresenceUpdated {
            user_id,
            presence,
        }));
    }

    pub(super) async fn handle_set_display_name(
        &mut self,
        request_id: RequestId,
        display_name: Option<String>,
    ) {
        let Some(session) = self.session.clone() else {
            self.send_actions(vec![AppAction::ProfileUpdateFailed {
                request_id: request_id.sequence,
                message: "profile update failed".to_owned(),
            }])
            .await;
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        match koushi_sdk::set_display_name(&session, display_name.as_deref()).await {
            Ok(profile) => {
                let profile = map_matrix_own_profile(profile);
                self.note_own_avatar_source(
                    profile.avatar.as_ref().map(|avatar| avatar.mxc_uri.clone()),
                );
                self.push_own_avatar_to_timelines(profile.avatar.as_ref())
                    .await;
                self.send_actions(vec![AppAction::ProfileUpdateSucceeded {
                    request_id: request_id.sequence,
                    profile,
                }])
                .await;
                self.emit(CoreEvent::Account(AccountEvent::ProfileUpdated {
                    request_id,
                    account_key: AccountKey(session.info.user_id.clone()),
                }));
            }
            Err(error) => {
                self.send_actions(vec![AppAction::ProfileUpdateFailed {
                    request_id: request_id.sequence,
                    message: "profile update failed".to_owned(),
                }])
                .await;
                self.emit_failure(
                    request_id,
                    CoreFailure::ProfileOperationFailed {
                        kind: classify_profile_error(&error),
                    },
                );
            }
        }
    }

    pub(super) async fn handle_set_local_user_alias(
        &self,
        request_id: RequestId,
        user_id: String,
        alias: Option<String>,
    ) {
        let Some(session) = &self.session else {
            self.send_actions(vec![AppAction::LocalUserAliasUpdateFailed {
                request_id: request_id.sequence,
                message: "local alias update failed".to_owned(),
            }])
            .await;
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        match koushi_sdk::update_local_user_alias(session, &user_id, alias.as_deref()).await {
            Ok(aliases) => {
                let aliases = aliases.aliases;
                let _ = self
                    .room_actor
                    .send(RoomMessage::LocalUserAliasesUpdated {
                        aliases: aliases.clone(),
                    })
                    .await;
                self.send_actions(vec![
                    AppAction::LocalUserAliasUpdateSucceeded {
                        request_id: request_id.sequence,
                    },
                    AppAction::LocalUserAliasesLoaded { aliases },
                ])
                .await;
            }
            Err(error) => {
                if let Some(action) = local_user_aliases_action_from_session(session).await {
                    if let AppAction::LocalUserAliasesLoaded { aliases } = &action {
                        let _ = self
                            .room_actor
                            .send(RoomMessage::LocalUserAliasesUpdated {
                                aliases: aliases.clone(),
                            })
                            .await;
                    }
                    self.send_actions(vec![
                        AppAction::LocalUserAliasUpdateFailed {
                            request_id: request_id.sequence,
                            message: "local alias update failed".to_owned(),
                        },
                        action,
                    ])
                    .await;
                } else {
                    self.send_actions(vec![AppAction::LocalUserAliasUpdateFailed {
                        request_id: request_id.sequence,
                        message: "local alias update failed".to_owned(),
                    }])
                    .await;
                }
                self.emit_failure(
                    request_id,
                    CoreFailure::ProfileOperationFailed {
                        kind: classify_profile_error(&error),
                    },
                );
            }
        }
    }

    /// `None` removes the avatar.
    pub(super) async fn handle_set_avatar(
        &mut self,
        request_id: RequestId,
        request: Option<koushi_protocol::command::SetAvatarRequest>,
    ) {
        let Some(session) = self.session.clone() else {
            self.send_actions(vec![AppAction::ProfileUpdateFailed {
                request_id: request_id.sequence,
                message: "profile update failed".to_owned(),
            }])
            .await;
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        let result = match request {
            Some(request) => {
                koushi_sdk::set_avatar(&session, &request.mime_type, request.bytes).await
            }
            None => koushi_sdk::remove_avatar(&session).await,
        };
        match result {
            Ok(profile) => {
                let profile = map_matrix_own_profile(profile);
                self.note_own_avatar_source(
                    profile.avatar.as_ref().map(|avatar| avatar.mxc_uri.clone()),
                );
                self.push_own_avatar_to_timelines(profile.avatar.as_ref())
                    .await;
                self.send_actions(vec![AppAction::ProfileUpdateSucceeded {
                    request_id: request_id.sequence,
                    profile,
                }])
                .await;
                self.emit(CoreEvent::Account(AccountEvent::ProfileUpdated {
                    request_id,
                    account_key: AccountKey(session.info.user_id.clone()),
                }));
            }
            Err(error) => {
                self.send_actions(vec![AppAction::ProfileUpdateFailed {
                    request_id: request_id.sequence,
                    message: "profile update failed".to_owned(),
                }])
                .await;
                self.emit_failure(
                    request_id,
                    CoreFailure::ProfileOperationFailed {
                        kind: classify_profile_error(&error),
                    },
                );
            }
        }
    }

    pub(super) fn spawn_avatar_fetch(&mut self, mxc_uri: String, request_sequence: u64) {
        let Some(session) = self.session.clone() else {
            return;
        };
        self.avatar_active_fetches += 1;
        let generation = self
            .avatar_session_generation
            .load(std::sync::atomic::Ordering::Acquire);
        let semaphore = self.avatar_download_semaphore.clone();
        let account_work = self.account_work.clone();
        let places = crate::display_task_places::DisplayTaskPlaces::for_account(
            session.info.user_id.as_str(),
        );
        let tx = self.self_tx.clone();
        let mxc_uri_clone = mxc_uri;
        let abort_key = mxc_uri_clone.clone();

        let abort_handle = self.avatar_fetch_tasks.spawn(async move {
            // The shared scheduler limits expensive media work across account
            // runtimes; this semaphore remains a per-account defensive bound.
            let _work_permit = account_work
                .acquire(crate::account_work::AccountWorkKind::MediaPrefetch)
                .await;
            let _permit = semaphore.acquire().await;
            // #2545 stage 4 (owner decision 4): the avatar bridge, which also
            // carries the row receipt-avatar stack, counts in the account's
            // shared display task counter. It holds no grant or pinned bytes;
            // the place is held only while the fetch runs and is released
            // when the task ends or is aborted.
            let _display_place = places.acquire().await;
            let thumbnail = retry_avatar_thumbnail_fetch(|| {
                download_avatar_thumbnail(&session, &mxc_uri_clone)
            })
            .await
            .unwrap_or_else(|kind| {
                koushi_diagnostics::increment_counter(AvatarResolution::Failure.counter());
                AvatarThumbnailState::Failed {
                    request_id: request_sequence,
                    kind,
                }
            });
            // Best-effort: if the actor is already shut down, the send fails
            // silently — that is correct because the session is gone anyway.
            let _ = tx
                .send(AccountMessage::AvatarFetched {
                    mxc_uri: mxc_uri_clone,
                    generation,
                    fetch_id: tokio::task::id(),
                    thumbnail,
                })
                .await;
        });
        self.avatar_fetch_abort_handles
            .insert(abort_key, abort_handle);
    }

    pub(super) fn start_pending_avatar_fetches(&mut self) {
        while self.avatar_active_fetches < AVATAR_DOWNLOAD_CONCURRENCY {
            let Some(mxc_uri) = self.avatar_pending.pop_front() else {
                return;
            };
            if let Some(request_sequence) = self
                .avatar_inflight
                .get(&mxc_uri)
                .map(|waiters| waiters.first().map_or(0, |request_id| request_id.sequence))
            {
                self.spawn_avatar_fetch(mxc_uri, request_sequence);
            }
        }
    }

    /// Cache-first avatar lookup. A `Ready` entry whose retained bytes are gone
    /// (LRU eviction, a superseded own avatar, another account's pressure) is
    /// dropped and downgraded to `NotRequested`, so a stale reference is never
    /// served and no live `Ready` keeps pointing at missing bytes. The caller
    /// refetches when it needs bytes.
    pub(super) async fn cached_avatar_thumbnail(
        &mut self,
        mxc_uri: &str,
    ) -> Option<AvatarThumbnailState> {
        if self.avatar_cache.get(mxc_uri).is_some_and(|thumbnail| {
            matches!(thumbnail, AvatarThumbnailState::Ready { source_ref, .. }
                if !crate::renderable_thumbnail::is_renderable_thumbnail_cached(source_ref))
        }) {
            self.avatar_cache.remove(mxc_uri);
            self.send_actions(vec![AppAction::AvatarThumbnailUpdated {
                mxc_uri: mxc_uri.to_owned(),
                thumbnail: AvatarThumbnailState::NotRequested,
            }])
            .await;
        }
        self.avatar_cache.get(mxc_uri).cloned()
    }

    /// Non-blocking, cache-first avatar thumbnail handler (Stage R1).
    ///
    /// 1. Cache hit (`Ready` or terminal `Failed`): emit immediately; no SDK call.
    /// 2. Already in-flight: return; the completing task will emit.
    /// 3. Otherwise: admit one distinct URI into the six-task active queue or
    ///    the bounded 256-entry pending queue; no waiting task is spawned.
    pub(super) async fn handle_download_avatar_thumbnail(
        &mut self,
        request_id: RequestId,
        mxc_uri: String,
    ) {
        // 1. Cache hit — Ready and terminal Failed states both settle without I/O.
        if let Some(cached) = self.cached_avatar_thumbnail(&mxc_uri).await {
            let thumbnail = avatar_thumbnail_for_request(&cached, request_id);
            self.send_actions(vec![AppAction::AvatarThumbnailUpdated {
                mxc_uri: mxc_uri.clone(),
                thumbnail: thumbnail.clone(),
            }])
            .await;
            self.emit(CoreEvent::Account(
                AccountEvent::AvatarThumbnailDownloaded {
                    request_id,
                    mxc_uri,
                    thumbnail,
                },
            ));
            return;
        }

        // #1433: a source whose bytes another source's store already evicted
        // while it was demanded is terminal for this demand. Answer the
        // renderer's re-request with the capacity failure instead of starting
        // the eviction/refill loop it would otherwise drive; a changed demand
        // set clears both this cache entry and its block.
        if self.avatar_capacity_evicted.contains(&mxc_uri) {
            let thumbnail = AvatarThumbnailState::Failed {
                request_id: request_id.sequence,
                kind: AvatarThumbnailFailureKind::Capacity,
            };
            self.avatar_cache.insert(mxc_uri.clone(), thumbnail.clone());
            self.send_actions(vec![AppAction::AvatarThumbnailUpdated {
                mxc_uri: mxc_uri.clone(),
                thumbnail: thumbnail.clone(),
            }])
            .await;
            self.emit(CoreEvent::Account(
                AccountEvent::AvatarThumbnailDownloaded {
                    request_id,
                    mxc_uri,
                    thumbnail,
                },
            ));
            return;
        }

        // 2. Single-flight dedup — a fetch is already running; record this
        //    request_id so the completing task will emit a terminal event for
        //    every waiter, then return without spawning a second task.
        if let Some(waiters) = self.avatar_inflight.get_mut(&mxc_uri) {
            if waiters.len() < AVATAR_DOWNLOAD_QUEUE_CAPACITY {
                waiters.push(request_id);
                return;
            }
            let thumbnail = AvatarThumbnailState::Failed {
                request_id: request_id.sequence,
                kind: AvatarThumbnailFailureKind::Capacity,
            };
            self.emit(CoreEvent::Account(
                AccountEvent::AvatarThumbnailDownloaded {
                    request_id,
                    mxc_uri,
                    thumbnail,
                },
            ));
            return;
        }

        // 3. No session — emit failure synchronously rather than spawning.
        if self.session.is_none() {
            let thumbnail = AvatarThumbnailState::Failed {
                request_id: request_id.sequence,
                kind: AvatarThumbnailFailureKind::Sdk,
            };
            self.send_actions(vec![AppAction::AvatarThumbnailUpdated {
                mxc_uri: mxc_uri.clone(),
                thumbnail: thumbnail.clone(),
            }])
            .await;
            self.emit(CoreEvent::Account(
                AccountEvent::AvatarThumbnailDownloaded {
                    request_id,
                    mxc_uri,
                    thumbnail,
                },
            ));
            return;
        }

        // 4. Admit the first waiter. Active work starts immediately; excess
        // distinct resources wait in the bounded queue without a task/permit.
        self.avatar_inflight
            .insert(mxc_uri.clone(), vec![request_id]);
        match avatar_admission(self.avatar_active_fetches, self.avatar_pending.len()) {
            AvatarAdmission::Active => {
                self.spawn_avatar_fetch(mxc_uri, request_id.sequence);
            }
            AvatarAdmission::Pending => {
                self.avatar_pending.push_back(mxc_uri);
            }
            AvatarAdmission::Capacity => {
                self.avatar_inflight.remove(&mxc_uri);
                let thumbnail = AvatarThumbnailState::Failed {
                    request_id: request_id.sequence,
                    kind: AvatarThumbnailFailureKind::Capacity,
                };
                self.send_actions(vec![AppAction::AvatarThumbnailUpdated {
                    mxc_uri: mxc_uri.clone(),
                    thumbnail: thumbnail.clone(),
                }])
                .await;
                self.emit(CoreEvent::Account(
                    AccountEvent::AvatarThumbnailDownloaded {
                        request_id,
                        mxc_uri,
                        thumbnail,
                    },
                ));
            }
        }
    }

    /// Called when a spawned avatar-fetch task completes.  Updates the cache,
    /// removes the in-flight entry, and emits the same outputs as the old
    /// inline path (only the timing changed).
    ///
    /// Fix 1: stale-generation check — if `generation` does not match the
    /// current `avatar_session_generation` the completion belongs to a previous
    /// session; it is silently dropped.
    ///
    /// Fix 2: every waiter in the `avatar_inflight` Vec receives a terminal
    /// `AvatarThumbnailDownloaded` event; only one `AvatarThumbnailUpdated`
    /// action is reduced (one cache write).
    ///
    /// Fix 3: completed/aborted JoinSet entries are reaped non-blockingly at
    /// the start of each call so the JoinSet does not accumulate finished tasks.
    pub(super) async fn handle_avatar_fetched(
        &mut self,
        mxc_uri: String,
        generation: u64,
        fetch_id: tokio::task::Id,
        thumbnail: AvatarThumbnailState,
    ) {
        // Fix 3: drain completed tasks non-blockingly so the JoinSet stays
        // bounded.  Only finished entries are removed; no async wait.
        self.reap_avatar_fetch_tasks();

        // Fix 1: drop stale completions from a prior session.
        if generation
            != self
                .avatar_session_generation
                .load(std::sync::atomic::Ordering::Acquire)
            || self
                .avatar_fetch_abort_handles
                .get(&mxc_uri)
                .is_none_or(|handle| handle.id() != fetch_id)
        {
            return;
        }
        // A canceled task can still have a completion message queued before
        // the actor processes the cancellation. Do not resurrect that demand.
        let Some(waiters) = self.avatar_inflight.remove(&mxc_uri) else {
            return;
        };
        self.avatar_active_fetches = self.avatar_active_fetches.saturating_sub(1);
        self.avatar_fetch_abort_handles.remove(&mxc_uri);

        // Cache the result so subsequent requests for the same URI are served
        // from memory. Ready and terminal Failed entries both settle duplicate
        // renderer demand without another SDK attempt; session clear resets them.
        self.avatar_cache.insert(mxc_uri.clone(), thumbnail.clone());

        // Emit one state-delta for the reducer (one cache write, regardless of
        // how many callers were waiting).
        self.send_actions(vec![AppAction::AvatarThumbnailUpdated {
            mxc_uri: mxc_uri.clone(),
            thumbnail: thumbnail.clone(),
        }])
        .await;

        // #1433: storing this source may have evicted another demanded source's
        // bytes. Downgrade that victim now and remember it, so a working set
        // larger than the cache settles instead of refill-evicting.
        if matches!(thumbnail, AvatarThumbnailState::Ready { .. }) {
            self.downgrade_capacity_evicted_avatars().await;
        }

        // Fix 2: deliver a terminal event to every waiter. For a Failed
        // thumbnail, rebuild the payload with each waiter's own request_id so
        // the inner AvatarThumbnailState::Failed.request_id matches the outer
        // event request_id (the old inline path produced a per-request payload).
        for request_id in waiters {
            let per_waiter = avatar_thumbnail_for_request(&thumbnail, request_id);
            self.emit(CoreEvent::Account(
                AccountEvent::AvatarThumbnailDownloaded {
                    request_id,
                    mxc_uri: mxc_uri.clone(),
                    thumbnail: per_waiter,
                },
            ));
        }
        self.reconcile_avatar_demand(false, false).await;
    }

    /// Cancel one renderer waiter. The fetch remains alive while another
    /// renderer still depends on the same MXC; otherwise remove the demand
    /// from the pending queue or abort its active task.
    pub(super) fn cancel_avatar_thumbnail(&mut self, target_request_id: RequestId, mxc_uri: &str) {
        if let Some(waiters) = self.avatar_inflight.get_mut(mxc_uri) {
            waiters.retain(|request_id| *request_id != target_request_id);
        }
        self.cancel_unwanted_avatar(mxc_uri);
        self.start_pending_avatar_fetches();
    }

    /// #1396: retire a superseded source's retained bytes. Called only when the
    /// own profile moves to a new avatar, which is the one signal that the source
    /// is superseded. Never from a renderer cancel or a scoped demand leaving
    /// the window (#1432): the renderer cancels its request as soon as the
    /// avatar becomes `Ready`, and a DM row, header, timeline copy, or own
    /// profile can demand the same MXC outside the reader scope, so neither
    /// proves the source is unused.
    ///
    /// A terminal failure owns no bytes and stays cached so a returning renderer
    /// does not retry it.
    ///
    /// The avatar-cache entry is left in place: `cached_avatar_thumbnail`
    /// revalidates a dead `source_ref` and `reconcile_avatar_demand` downgrades
    /// the projection, so the removal is never silent.
    pub(super) fn retire_avatar_source(&mut self, mxc_uri: &str) {
        if let Some(session) = &self.session {
            retire_renderable_thumbnail_source_for_account(session.info.user_id.as_str(), mxc_uri);
        }
    }

    /// Track the own profile's avatar source so a change retires the previous
    /// entry (#1396).
    pub(super) fn note_own_avatar_source(&mut self, mxc_uri: Option<String>) {
        if self.own_avatar_mxc_uri == mxc_uri {
            return;
        }
        let previous = std::mem::replace(&mut self.own_avatar_mxc_uri, mxc_uri);
        if let Some(previous) = previous {
            self.retire_avatar_source(&previous);
        }
    }

    /// #1433: a just-stored source may have pushed another demanded source out
    /// of the renderable cache. Every `Ready` entry whose bytes are gone is
    /// downgraded immediately; one the scoped demand still references is also
    /// marked capacity-terminal, so it is retried only when the demanded
    /// resource set changes.
    pub(super) async fn downgrade_capacity_evicted_avatars(&mut self) {
        let victims: Vec<String> = self
            .avatar_cache
            .iter()
            .filter(|(_, thumbnail)| {
                matches!(thumbnail, AvatarThumbnailState::Ready { source_ref, .. }
                    if !crate::renderable_thumbnail::contains_renderable_thumbnail(source_ref))
            })
            .map(|(mxc_uri, _)| mxc_uri.clone())
            .collect();
        if victims.is_empty() {
            return;
        }
        let mut actions = Vec::with_capacity(victims.len());
        for mxc_uri in victims {
            self.avatar_cache.remove(&mxc_uri);
            if self
                .avatar_demand
                .as_ref()
                .is_some_and(|demand| demand.contains_resource(&mxc_uri))
            {
                self.avatar_capacity_evicted.insert(mxc_uri.clone());
            }
            actions.push(AppAction::AvatarThumbnailUpdated {
                mxc_uri,
                thumbnail: AvatarThumbnailState::NotRequested,
            });
        }
        self.send_actions(actions).await;
    }

    pub(super) fn cancel_unwanted_avatar(&mut self, mxc_uri: &str) {
        if !self.avatar_inflight.get(mxc_uri).is_some_and(Vec::is_empty)
            || self
                .avatar_demand
                .as_ref()
                .is_some_and(|demand| demand.contains_resource(mxc_uri))
        {
            return;
        }
        let was_pending = self.avatar_pending.iter().any(|uri| uri == mxc_uri);
        self.avatar_inflight.remove(mxc_uri);
        if was_pending {
            self.avatar_pending.retain(|uri| uri != mxc_uri);
        } else {
            self.avatar_active_fetches = self.avatar_active_fetches.saturating_sub(1);
            if let Some(abort_handle) = self.avatar_fetch_abort_handles.remove(mxc_uri) {
                abort_handle.abort();
            }
        }
    }

    /// Non-blocking reap of completed/aborted avatar-fetch JoinSet entries.
    /// Must not `.await`; called synchronously inside the actor message loop.
    fn reap_avatar_fetch_tasks(&mut self) {
        while self.avatar_fetch_tasks.try_join_next().is_some() {}
    }

    /// Abort all in-flight avatar fetch tasks and clear the per-session cache.
    /// Called on session clear (logout / account switch) and on shutdown.
    ///
    /// Fix 1: increment `avatar_session_generation` so that any `AvatarFetched`
    /// messages that were already queued before the abort are recognised as
    /// stale by `handle_avatar_fetched` and silently dropped.
    pub(super) fn abort_avatar_fetch_tasks(&mut self) {
        // Replace (drop) the JoinSet rather than only abort_all(): dropping a
        // JoinSet aborts all its tasks AND discards their entries, so cancelled
        // tasks do not linger across repeated request -> session-clear cycles.
        self.avatar_fetch_tasks = tokio::task::JoinSet::new();
        self.avatar_fetch_abort_handles.clear();
        self.avatar_inflight.clear();
        self.avatar_pending.clear();
        self.avatar_active_fetches = 0;
        self.avatar_cache.clear();
        self.own_avatar_mxc_uri = None;
        if let Some(session) = &self.session {
            clear_renderable_thumbnail_cache_for_account(session.info.user_id.as_str());
        }
        // Replace the semaphore so any task that manages to run after abort
        // cannot accidentally re-use a poisoned permit count.
        self.avatar_download_semaphore = Arc::new(Semaphore::new(AVATAR_DOWNLOAD_CONCURRENCY));
        // Advance the generation counter so stale completions from tasks that
        // were spawned before this abort are silently rejected.
        self.avatar_demand = None;
        self.avatar_session_generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    pub(super) fn spawn_account_hydration(&mut self, session: Arc<MatrixClientSession>) {
        self.invalidate_account_hydration();
        let generation = self.account_hydration_generation;
        let self_tx = self.self_tx.clone();
        self.account_hydration_task = Some(crate::executor::spawn(async move {
            let (actions, ignored_user_ids) =
                account_hydration_actions_from_session(&session).await;
            if actions.is_empty() {
                return;
            }
            let _ = self_tx
                .send(AccountMessage::AccountHydrationLoaded {
                    generation,
                    actions,
                    ignored_user_ids,
                })
                .await;
        }));
    }

    pub(super) fn invalidate_account_hydration(&mut self) {
        self.account_hydration_generation = self.account_hydration_generation.wrapping_add(1);
        if let Some(task) = self.account_hydration_task.take() {
            task.abort();
        }
    }

    pub(super) async fn handle_account_hydration_loaded(
        &mut self,
        generation: u64,
        actions: Vec<AppAction>,
        ignored_user_ids: Option<BTreeSet<String>>,
    ) {
        if generation != self.account_hydration_generation || self.session.is_none() {
            return;
        }
        self.account_hydration_task = None;
        if let Some(user_ids) = ignored_user_ids {
            let _ = self
                .timeline_manager
                .send(TimelineMessage::IgnoredUsersUpdated { user_ids })
                .await;
        }
        if let Some(profile) = actions.iter().find_map(|action| match action {
            AppAction::OwnProfileUpdated { profile } => Some(profile.clone()),
            _ => None,
        }) {
            self.push_own_avatar_to_timelines(profile.avatar.as_ref())
                .await;
        }
        if let Some(aliases) = actions.iter().find_map(|action| match action {
            AppAction::LocalUserAliasesLoaded { aliases } => Some(aliases.clone()),
            _ => None,
        }) {
            let _ = self
                .room_actor
                .send(RoomMessage::LocalUserAliasesUpdated { aliases })
                .await;
        }
        self.send_actions(actions).await;
    }

    /// #2059: hand the session user's account avatar to the timelines.
    ///
    /// The SDK's sender profile for the session user can be unavailable while the
    /// account avatar is known; only Core's projection can fill that gap, so the
    /// account-side owner of the profile pushes every change here.
    async fn push_own_avatar_to_timelines(&mut self, avatar: Option<&AvatarImage>) {
        let mxc_uri = avatar.map(|avatar| avatar.mxc_uri.clone());
        let _ = self
            .timeline_manager
            .send(TimelineMessage::OwnAvatarUpdated { mxc_uri })
            .await;
    }

    pub(super) async fn handle_ignore_user(
        &mut self,
        request_id: RequestId,
        user_id: String,
        ignored: bool,
    ) {
        let Some(session) = &self.session else {
            self.send_actions(vec![AppAction::IgnoredUserUpdateFailed {
                request_id: request_id.sequence,
                user_id: user_id.clone(),
                ignored,
                message: "ignored user update failed".to_owned(),
            }])
            .await;
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        self.send_actions(vec![AppAction::IgnoredUserUpdateRequested {
            request_id: request_id.sequence,
            user_id: user_id.clone(),
            ignored,
        }])
        .await;

        let result = if ignored {
            koushi_sdk::ignore_user(session, &user_id).await
        } else {
            koushi_sdk::unignore_user(session, &user_id).await
        };

        match result {
            Ok(user_ids) => {
                self.send_actions(vec![
                    AppAction::IgnoredUserUpdateSucceeded {
                        request_id: request_id.sequence,
                    },
                    AppAction::IgnoredUsersLoaded {
                        user_ids: user_ids.clone(),
                    },
                ])
                .await;
                let _ = self
                    .timeline_manager
                    .send(TimelineMessage::IgnoredUsersUpdated { user_ids })
                    .await;
            }
            Err(error) => {
                // Reconcile with server state so the optimistic reducer update
                // does not drift after a failure.
                if let Some(action) = ignored_user_ids_action_from_session(session).await {
                    if let AppAction::IgnoredUsersLoaded { ref user_ids } = action {
                        let _ = self
                            .timeline_manager
                            .send(TimelineMessage::IgnoredUsersUpdated {
                                user_ids: user_ids.clone(),
                            })
                            .await;
                    }
                    self.send_actions(vec![
                        AppAction::IgnoredUserUpdateFailed {
                            request_id: request_id.sequence,
                            user_id: user_id.clone(),
                            ignored,
                            message: "ignored user update failed".to_owned(),
                        },
                        action,
                    ])
                    .await;
                } else {
                    self.send_actions(vec![AppAction::IgnoredUserUpdateFailed {
                        request_id: request_id.sequence,
                        user_id: user_id.clone(),
                        ignored,
                        message: "ignored user update failed".to_owned(),
                    }])
                    .await;
                }
                self.emit_failure(
                    request_id,
                    CoreFailure::ReportOperationFailed {
                        kind: classify_ignored_user_list_error(&error),
                    },
                );
            }
        }
    }

    pub(super) async fn handle_report_user(
        &mut self,
        request_id: RequestId,
        user_id: String,
        reason: String,
    ) {
        let Some(session) = &self.session else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        match koushi_sdk::report_user(session, &user_id, reason).await {
            Ok(()) => {
                self.emit(CoreEvent::Account(AccountEvent::ReportCompleted {
                    request_id,
                    kind: koushi_protocol::event::ReportKind::User,
                }));
            }
            Err(error) => {
                self.emit_failure(
                    request_id,
                    CoreFailure::ReportOperationFailed {
                        kind: crate::report::classify_report_error(&error),
                    },
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AvatarAdmission, avatar_admission, avatar_thumbnail_for_request, download_avatar_thumbnail,
        retry_avatar_thumbnail_fetch,
    };
    use crate::renderable_thumbnail::clear_renderable_thumbnail_cache;
    use koushi_protocol::ids::{RequestId, RuntimeConnectionId};
    use koushi_sdk::{MatrixClientSession, PersistableMatrixSession};
    use koushi_state::{AvatarThumbnailFailureKind, AvatarThumbnailState};

    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use std::{fs, path::Path};
    use tempfile::tempdir;

    #[test]
    fn avatar_admission_never_exceeds_active_or_pending_bounds() {
        assert_eq!(avatar_admission(0, 0), AvatarAdmission::Active);
        assert_eq!(
            avatar_admission(super::AVATAR_DOWNLOAD_CONCURRENCY, 0),
            AvatarAdmission::Pending
        );
        assert_eq!(
            avatar_admission(
                super::AVATAR_DOWNLOAD_CONCURRENCY,
                super::AVATAR_DOWNLOAD_QUEUE_CAPACITY - 1
            ),
            AvatarAdmission::Pending
        );
        assert_eq!(
            avatar_admission(
                super::AVATAR_DOWNLOAD_CONCURRENCY,
                super::AVATAR_DOWNLOAD_QUEUE_CAPACITY
            ),
            AvatarAdmission::Capacity
        );
    }

    fn ready_thumbnail() -> AvatarThumbnailState {
        AvatarThumbnailState::Ready {
            source_ref: "avatar/0123456789abcdef".to_owned(),
            width: None,
            height: None,
            mime_type: Some("image/png".to_owned()),
        }
    }

    #[tokio::test]
    async fn avatar_fetch_retries_one_network_failure_inside_core() {
        let mut calls = 0;
        let result = retry_avatar_thumbnail_fetch(|| {
            calls += 1;
            std::future::ready(if calls == 1 {
                Err(AvatarThumbnailFailureKind::Network)
            } else {
                Ok(ready_thumbnail())
            })
        })
        .await;

        assert!(matches!(result, Ok(AvatarThumbnailState::Ready { .. })));
        assert_eq!(calls, 2);
    }

    #[tokio::test]
    async fn avatar_fetch_exhaustion_is_terminal_after_two_attempts() {
        let mut calls = 0;
        let result = retry_avatar_thumbnail_fetch(|| {
            calls += 1;
            std::future::ready(Err(AvatarThumbnailFailureKind::Network))
        })
        .await;

        assert_eq!(result, Err(AvatarThumbnailFailureKind::Network));
        assert_eq!(calls, 2);
    }

    #[test]
    fn cached_avatar_failure_is_recorrelated_without_another_fetch() {
        let request_id = RequestId {
            connection_id: RuntimeConnectionId(7),
            sequence: 42,
        };
        let cached = AvatarThumbnailState::Failed {
            request_id: 3,
            kind: AvatarThumbnailFailureKind::Network,
        };
        assert_eq!(
            avatar_thumbnail_for_request(&cached, request_id),
            AvatarThumbnailState::Failed {
                request_id: 42,
                kind: AvatarThumbnailFailureKind::Network,
            }
        );
    }

    async fn restore_media_test_session(
        server: &MatrixMockServer,
        data_dir: &Path,
    ) -> MatrixClientSession {
        let persisted = PersistableMatrixSession::from_json(
            &serde_json::json!({
                "homeserver": server.uri(),
                "access_token": "1234",
                "device_id": "AVATARCACHEDEVICE",
                "user_id": "@avatar-cache:localhost"
            })
            .to_string(),
        )
        .expect("synthetic Matrix session");
        let store_config = koushi_sdk::MatrixClientStoreConfig::new(
            data_dir.join("matrix-store"),
            koushi_sdk::MatrixClientStoreKey::new([41; 32]),
        )
        .with_cache_path(data_dir.join("matrix-cache"));

        koushi_sdk::restore_session_with_store(&persisted, Some(&store_config))
            .await
            .expect("restore media test session")
    }

    fn assert_directory_does_not_contain_plaintext(root: &Path, plaintext: &[u8]) {
        let mut pending = vec![root.to_path_buf()];
        while let Some(path) = pending.pop() {
            for entry in fs::read_dir(path).expect("read test store directory") {
                let entry = entry.expect("read test store entry");
                let file_type = entry.file_type().expect("read test store entry type");
                if file_type.is_dir() {
                    pending.push(entry.path());
                } else if file_type.is_file() {
                    let bytes = fs::read(entry.path()).expect("read test store file");
                    assert!(
                        !bytes
                            .windows(plaintext.len())
                            .any(|window| window == plaintext),
                        "keyed SDK media store must not persist renderable avatar plaintext"
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn avatar_download_survives_restart_and_offline_via_keyed_sdk_media_store() {
        let _cache_guard = crate::renderable_thumbnail::test_cache_lock_async().await;
        let server = MatrixMockServer::new().await;
        server.mock_versions().ok().mount().await;
        server
            .mock_authed_media_download()
            .ok_image()
            .named("avatar fetched from network exactly once")
            .expect(1)
            .mount()
            .await;
        let data_dir = tempdir().expect("data tempdir");
        let mxc_uri = "mxc://localhost/persisted-avatar";

        let online_session = restore_media_test_session(&server, data_dir.path()).await;
        let online = download_avatar_thumbnail(&online_session, mxc_uri)
            .await
            .expect("online avatar fetch");
        let AvatarThumbnailState::Ready { source_ref, .. } = online else {
            panic!("online avatar should be ready");
        };
        assert!(source_ref.starts_with("avatar/"));
        assert!(!source_ref.contains("://"));
        drop(online_session);
        clear_renderable_thumbnail_cache();

        let offline_session = restore_media_test_session(&server, data_dir.path()).await;
        let offline = download_avatar_thumbnail(&offline_session, mxc_uri)
            .await
            .expect("cached avatar should load without a second network request");
        let AvatarThumbnailState::Ready { source_ref, .. } = offline else {
            panic!("offline cached avatar should be ready");
        };
        assert!(source_ref.starts_with("avatar/"));
        assert!(!source_ref.contains("://"));
        assert!(!data_dir.path().join("avatar_thumbnails").exists());
        assert_directory_does_not_contain_plaintext(data_dir.path(), b"binaryjpegfullimagedata");
    }

    #[tokio::test]
    async fn uncached_avatar_offline_preserves_network_failure() {
        let server = MatrixMockServer::new().await;
        server.mock_versions().ok().mount().await;
        let data_dir = tempdir().expect("data tempdir");
        let session = restore_media_test_session(&server, data_dir.path()).await;

        assert_eq!(
            download_avatar_thumbnail(&session, "mxc://localhost/uncached-avatar").await,
            Err(AvatarThumbnailFailureKind::Network)
        );
        assert!(!data_dir.path().join("avatar_thumbnails").exists());
    }
}
