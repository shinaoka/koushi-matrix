//! Custom emoji and sticker image packs (`im.ponies.user_emotes` + `m.image_pack`)
//! ownership for `AccountActor` (#52).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use koushi_protocol::command::{ImagePackImageSource, ImagePacksRequest};
use koushi_protocol::event::{AccountEvent, CoreEvent};
use koushi_protocol::failure::CoreFailure;
use koushi_protocol::ids::{AccountKey, RequestId};
use koushi_sdk::MatrixClientSession;
use koushi_state::{
    AppAction, AvatarThumbnailFailureKind, AvatarThumbnailState, ImagePack, ImagePackImage,
    ImagePackImageInfo, ImagePackScope, ImagePackUsage, ImagePacksFailureKind, ImagePacksOperation,
    normalize_usage,
};
use matrix_sdk::media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings};
use matrix_sdk::ruma::{
    MxcUri, OwnedMxcUri, UInt,
    api::{Metadata, client::authenticated_media},
    events::room::MediaSource as SdkMediaSource,
};

use crate::renderable_thumbnail::{
    MAX_IMAGE_PACK_THUMBNAIL_ENTRY_BYTES, RenderableThumbnailContent, RenderableThumbnailKind,
    store_renderable_thumbnail_variant_for_account,
};

use super::actor::{AccountActor, AccountMessage};

const IMAGE_PACK_THUMBNAIL_IDENTITY: &str = "pack-image";
const IMAGE_PACK_THUMBNAIL_LONG_EDGE: u32 = 256;
pub(super) const IMAGE_PACK_THUMBNAIL_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const IMAGE_PACK_THUMBNAIL_CONCURRENCY: usize = 6;
pub(super) const IMAGE_PACK_THUMBNAIL_QUEUE_CAPACITY: usize = 256;
const IMAGE_PACKS_LIST_TIMEOUT: Duration = Duration::from_secs(15);
const IMAGE_PACKS_LIST_MAX_ROOMS: usize = 256;
pub(super) const IMAGE_PACKS_LIST_CONCURRENCY: usize = 2;
pub(super) const IMAGE_PACKS_LIST_QUEUE_CAPACITY: usize = 16;
const IMAGE_PACKS_ROOM_LOAD_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const IMAGE_PACKS_ROOM_LOAD_CONCURRENCY: usize = 4;
pub(super) const IMAGE_PACKS_ROOM_LOAD_QUEUE_CAPACITY: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ImagePackThumbnailAdmission {
    SpawnNow,
    Queue,
    RejectCapacity,
}

pub(super) fn image_pack_thumbnail_admission(
    active_fetches: usize,
    pending_len: usize,
) -> ImagePackThumbnailAdmission {
    if active_fetches < IMAGE_PACK_THUMBNAIL_CONCURRENCY {
        ImagePackThumbnailAdmission::SpawnNow
    } else if pending_len < IMAGE_PACK_THUMBNAIL_QUEUE_CAPACITY {
        ImagePackThumbnailAdmission::Queue
    } else {
        ImagePackThumbnailAdmission::RejectCapacity
    }
}

pub(super) fn image_packs_list_admission(
    active_fetches: usize,
    pending_len: usize,
) -> ImagePackThumbnailAdmission {
    if active_fetches < IMAGE_PACKS_LIST_CONCURRENCY {
        ImagePackThumbnailAdmission::SpawnNow
    } else if pending_len < IMAGE_PACKS_LIST_QUEUE_CAPACITY {
        ImagePackThumbnailAdmission::Queue
    } else {
        ImagePackThumbnailAdmission::RejectCapacity
    }
}

/// Result payload returned by background `ImagePacksRequest::List` tasks (#52).
pub(super) type ImagePacksListResult =
    Result<(Option<ImagePack>, BTreeMap<String, Vec<ImagePack>>), ImagePacksFailureKind>;

/// Result payload returned by background `ImagePacksRequest::LoadRoomPacks` tasks (#52).
pub(super) type ImagePacksRoomPacksResult = Result<Vec<ImagePack>, ImagePacksFailureKind>;

/// Bounded off-actor pool for image-pack / custom-emoji thumbnail downloads and
/// background pack fetches (#52).
#[derive(Default)]
pub(super) struct ImagePackThumbnailPool {
    inflight: HashSet<String>,
    pending: VecDeque<(String, u64)>,
    active_fetches: usize,
    list_pending: VecDeque<(RequestId, Option<String>)>,
    active_list_fetches: usize,
    room_packs_inflight: HashMap<String, Vec<RequestId>>,
    room_packs_pending: VecDeque<(RequestId, String)>,
    active_room_pack_loads: usize,
    tasks: tokio::task::JoinSet<()>,
    generation: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ImagePackFetchError {
    TooLarge,
    UnsupportedContentType,
    Timeout,
    HttpStatus,
    Network,
}

/// Reject non-image bytes before caching so corrupt or non-image remote
/// responses fail instead of being stored as `Ready` with
/// `application/octet-stream` (#52).
pub(super) fn validate_image_pack_thumbnail_bytes(
    bytes: &[u8],
) -> Result<&'static str, AvatarThumbnailFailureKind> {
    koushi_media::image_kind(bytes)
        .map(|kind| kind.mime_type)
        .ok_or(AvatarThumbnailFailureKind::Unsupported)
}

fn response_content_type_is_rejected(content_type: Option<&str>) -> bool {
    let Some(raw) = content_type else {
        return false;
    };
    let essence = raw.split(';').next().unwrap_or("").trim();
    if essence.is_empty() {
        return false;
    }
    !essence.eq_ignore_ascii_case("application/octet-stream")
        && !essence
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("image/"))
}

fn build_media_url(
    homeserver: &url::Url,
    use_auth: bool,
    server_name: &str,
    media_id: &str,
    thumbnail_long_edge: Option<u32>,
) -> Option<url::Url> {
    let mut url = homeserver.clone();
    url.set_query(None);
    url.set_fragment(None);
    {
        let mut segments = url.path_segments_mut().ok()?;
        segments.clear();
        if use_auth {
            segments.extend(["_matrix", "client", "v1", "media"]);
        } else {
            segments.extend(["_matrix", "media", "v3"]);
        }
        segments.push(if thumbnail_long_edge.is_some() {
            "thumbnail"
        } else {
            "download"
        });
        segments.push(server_name);
        segments.push(media_id);
    }
    if let Some(edge) = thumbnail_long_edge {
        let edge_str = edge.to_string();
        url.query_pairs_mut()
            .append_pair("width", &edge_str)
            .append_pair("height", &edge_str)
            .append_pair("method", "scale");
    }
    Some(url)
}

/// Stream media bytes over HTTP while enforcing both `timeout` and `max_bytes`
/// before buffering the full response in memory (#52).
pub(super) async fn fetch_bounded_media_url(
    client: &matrix_sdk::Client,
    url: url::Url,
    max_bytes: usize,
    timeout: Duration,
) -> Result<Vec<u8>, ImagePackFetchError> {
    let mut request = client.http_client().raw().get(url);
    if let Some(token) = client.access_token() {
        request = request.header("Authorization", format!("Bearer {token}"));
    }

    let fut = async move {
        let mut response = request
            .send()
            .await
            .map_err(|_| ImagePackFetchError::Network)?;
        if !response.status().is_success() {
            return Err(ImagePackFetchError::HttpStatus);
        }
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok());
        if response_content_type_is_rejected(content_type) {
            return Err(ImagePackFetchError::UnsupportedContentType);
        }
        if let Some(content_length) = response.content_length()
            && content_length > max_bytes as u64
        {
            return Err(ImagePackFetchError::TooLarge);
        }

        let initial_cap = response
            .content_length()
            .and_then(|len| usize::try_from(len).ok())
            .map_or(0, |len| len.min(max_bytes));
        let mut bytes = Vec::with_capacity(initial_cap);
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| ImagePackFetchError::Network)?
        {
            let Some(next_len) = bytes.len().checked_add(chunk.len()) else {
                return Err(ImagePackFetchError::TooLarge);
            };
            if next_len > max_bytes {
                return Err(ImagePackFetchError::TooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    };

    match crate::executor::timeout(timeout, fut).await {
        Ok(result) => result,
        Err(_) => Err(ImagePackFetchError::Timeout),
    }
}

/// Reusable producer for image-pack emoji/sticker thumbnails shared between
/// explicit picker/composer consumers and display-demand slots (#2605).
pub(crate) async fn download_image_pack_thumbnail(
    session: &MatrixClientSession,
    mxc_uri: &str,
) -> Result<AvatarThumbnailState, AvatarThumbnailFailureKind> {
    let cache_key = crate::renderable_thumbnail::renderable_thumbnail_cache_key(
        RenderableThumbnailKind::ImagePack,
        session.info.user_id.as_str(),
        mxc_uri,
    );
    if let Some(existing) = crate::renderable_thumbnail::lookup_renderable_thumbnail(&cache_key) {
        return Ok(AvatarThumbnailState::Ready {
            source_ref: cache_key,
            width: existing.width,
            height: existing.height,
            mime_type: existing.mime_type,
        });
    }
    let bytes = download_image_pack_thumbnail_bytes(
        session,
        mxc_uri,
        MAX_IMAGE_PACK_THUMBNAIL_ENTRY_BYTES,
        IMAGE_PACK_THUMBNAIL_TIMEOUT,
    )
    .await?;
    let detected_mime = validate_image_pack_thumbnail_bytes(&bytes)?;
    store_renderable_thumbnail_variant_for_account(
        RenderableThumbnailKind::ImagePack,
        session.info.user_id.as_str(),
        mxc_uri,
        IMAGE_PACK_THUMBNAIL_IDENTITY,
        RenderableThumbnailContent {
            bytes,
            mime_type: Some(detected_mime.to_owned()),
            width: None,
            height: None,
        },
    )
    .map_err(|_| AvatarThumbnailFailureKind::Unsupported)
}

/// Download an image-pack thumbnail with thumbnail-first fallback, bounded
/// streaming byte cap, and per-request timeout (#52).
pub(super) async fn download_image_pack_thumbnail_bytes(
    session: &MatrixClientSession,
    mxc_uri: &str,
    max_bytes: usize,
    timeout: Duration,
) -> Result<Vec<u8>, AvatarThumbnailFailureKind> {
    let mxc = <&MxcUri>::from(mxc_uri);
    if !mxc.is_valid() {
        return Err(AvatarThumbnailFailureKind::Unsupported);
    }
    let (server_name, media_id) = mxc
        .parts()
        .map_err(|_| AvatarThumbnailFailureKind::Unsupported)?;
    let uri: OwnedMxcUri = mxc.to_owned();
    let client = session.client();

    let edge = UInt::try_from(u64::from(IMAGE_PACK_THUMBNAIL_LONG_EDGE))
        .expect("image pack thumbnail long edge fits UInt");
    let thumb_request = MediaRequestParameters {
        source: SdkMediaSource::Plain(uri.clone()),
        format: MediaFormat::Thumbnail(MediaThumbnailSettings::new(edge, edge)),
    };
    if let Ok(Some(cached)) = client
        .media()
        .get_cached_media_content(&thumb_request)
        .await
        && cached.len() <= max_bytes
    {
        return Ok(cached);
    }
    let file_request = MediaRequestParameters {
        source: SdkMediaSource::Plain(uri),
        format: MediaFormat::File,
    };
    if let Ok(Some(cached)) = client.media().get_cached_media_content(&file_request).await
        && cached.len() <= max_bytes
    {
        return Ok(cached);
    }

    let deadline = crate::executor::Instant::now() + timeout;
    let remaining_budget = || -> Result<Duration, AvatarThumbnailFailureKind> {
        let remaining = deadline.saturating_duration_since(crate::executor::Instant::now());
        if remaining.is_zero() {
            Err(AvatarThumbnailFailureKind::Network)
        } else {
            Ok(remaining)
        }
    };

    let versions_budget = remaining_budget()?;
    let use_auth =
        match crate::executor::timeout(versions_budget, client.supported_versions()).await {
            Ok(Ok(versions)) => {
                authenticated_media::get_content::v1::Request::PATH_BUILDER.is_supported(&versions)
            }
            Ok(Err(_)) => false,
            Err(_) => return Err(AvatarThumbnailFailureKind::Network),
        };
    let homeserver = client.homeserver();

    let thumb_url = build_media_url(
        &homeserver,
        use_auth,
        server_name.as_str(),
        media_id,
        Some(IMAGE_PACK_THUMBNAIL_LONG_EDGE),
    )
    .ok_or(AvatarThumbnailFailureKind::Unsupported)?;

    let thumb_budget = remaining_budget()?;
    match fetch_bounded_media_url(&client, thumb_url, max_bytes, thumb_budget).await {
        Ok(bytes) => return Ok(bytes),
        Err(ImagePackFetchError::TooLarge | ImagePackFetchError::UnsupportedContentType) => {
            return Err(AvatarThumbnailFailureKind::Unsupported);
        }
        Err(ImagePackFetchError::Timeout) => {
            return Err(AvatarThumbnailFailureKind::Network);
        }
        Err(ImagePackFetchError::HttpStatus | ImagePackFetchError::Network) => {}
    }

    let file_url = build_media_url(&homeserver, use_auth, server_name.as_str(), media_id, None)
        .ok_or(AvatarThumbnailFailureKind::Unsupported)?;
    let file_budget = remaining_budget()?;
    match fetch_bounded_media_url(&client, file_url, max_bytes, file_budget).await {
        Ok(bytes) => Ok(bytes),
        Err(ImagePackFetchError::TooLarge | ImagePackFetchError::UnsupportedContentType) => {
            Err(AvatarThumbnailFailureKind::Unsupported)
        }
        Err(
            ImagePackFetchError::HttpStatus
            | ImagePackFetchError::Network
            | ImagePackFetchError::Timeout,
        ) => Err(AvatarThumbnailFailureKind::Network),
    }
}

/// Read synced local room image packs first and only fall back to the remote
/// `/rooms/{roomId}/state` endpoint when the cached set is empty, bounded by a
/// single timeout (#52).
pub(super) async fn load_room_image_packs_with_timeout(
    session: &MatrixClientSession,
    room_id: &str,
    timeout: Duration,
) -> ImagePacksRoomPacksResult {
    match crate::executor::timeout(timeout, async {
        let cached = koushi_sdk::get_cached_room_image_packs(session, room_id).await?;
        if !cached.is_empty() {
            return Ok(cached);
        }
        koushi_sdk::get_room_image_packs(session, room_id).await
    })
    .await
    {
        Ok(inner) => inner,
        Err(_) => Err(ImagePacksFailureKind::Network),
    }
}

impl AccountActor {
    pub(super) async fn handle_image_packs(
        &mut self,
        request_id: RequestId,
        request: ImagePacksRequest,
    ) {
        match request {
            ImagePacksRequest::List { room_id } => {
                self.handle_image_packs_list(request_id, room_id).await;
            }
            ImagePacksRequest::LoadRoomPacks { room_id } => {
                self.handle_load_room_packs(request_id, room_id);
            }
            ImagePacksRequest::CreatePack {
                scope,
                display_name,
                attribution,
                usage,
            } => {
                self.handle_create_image_pack(request_id, scope, display_name, attribution, usage)
                    .await;
            }
            ImagePacksRequest::DeletePack { scope } => {
                self.handle_delete_image_pack(request_id, scope).await;
            }
            ImagePacksRequest::AddImage {
                scope,
                shortcode,
                body,
                usage,
                source,
            } => {
                self.handle_add_image_to_pack(request_id, scope, shortcode, body, usage, source)
                    .await;
            }
            ImagePacksRequest::RemoveImage { scope, shortcode } => {
                self.handle_remove_image_from_pack(request_id, scope, shortcode)
                    .await;
            }
            ImagePacksRequest::SetShortcode {
                scope,
                old_shortcode,
                new_shortcode,
            } => {
                self.handle_set_shortcode(request_id, scope, old_shortcode, new_shortcode)
                    .await;
            }
            ImagePacksRequest::ImportPack {
                scope,
                json,
                replace,
            } => {
                self.handle_import_image_pack(request_id, scope, json, replace)
                    .await;
            }
            ImagePacksRequest::ExportPack { scope } => {
                self.handle_export_image_pack(request_id, scope).await;
            }
            ImagePacksRequest::DownloadThumbnail { mxc_uri } => {
                self.handle_download_image_pack_thumbnail(request_id, mxc_uri)
                    .await;
            }
        }
    }

    async fn handle_image_packs_list(&mut self, request_id: RequestId, room_id: Option<String>) {
        self.reap_image_pack_thumbnail_tasks();
        if self.session.is_none() {
            self.send_actions(vec![AppAction::ImagePacksLoadFailed {
                request_id: request_id.sequence,
                failure_kind: ImagePacksFailureKind::SessionRequired,
            }])
            .await;
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        }

        match image_packs_list_admission(
            self.image_pack_thumbnails.active_list_fetches,
            self.image_pack_thumbnails.list_pending.len(),
        ) {
            ImagePackThumbnailAdmission::SpawnNow => {
                self.spawn_image_packs_list(request_id, room_id).await;
            }
            ImagePackThumbnailAdmission::Queue => {
                self.image_pack_thumbnails
                    .list_pending
                    .push_back((request_id, room_id));
            }
            ImagePackThumbnailAdmission::RejectCapacity => {
                self.send_actions(vec![AppAction::ImagePacksLoadFailed {
                    request_id: request_id.sequence,
                    failure_kind: ImagePacksFailureKind::Network,
                }])
                .await;
                self.emit_failure(
                    request_id,
                    CoreFailure::ImagePacksOperationFailed {
                        kind: ImagePacksFailureKind::Network,
                    },
                );
            }
        }
    }

    async fn spawn_image_packs_list(&mut self, request_id: RequestId, room_id: Option<String>) {
        let Some(session) = self.session.clone() else {
            self.send_actions(vec![AppAction::ImagePacksLoadFailed {
                request_id: request_id.sequence,
                failure_kind: ImagePacksFailureKind::SessionRequired,
            }])
            .await;
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        self.image_pack_thumbnails.active_list_fetches += 1;
        let generation = self.image_pack_thumbnails.generation;
        let user_id = session.info.user_id.clone();
        let tx = self.self_tx.clone();

        // Offload list refresh off AccountActor with bounded admission
        // (`IMAGE_PACKS_LIST_CONCURRENCY` / `IMAGE_PACKS_LIST_QUEUE_CAPACITY`)
        // and a single bounded timeout — do not gate on `MediaPrefetch`, which
        // pauses under `SearchCrawlerSpeed::Paused` and would stall Settings
        // refreshes. When `room_id` is None, read synced local room state
        // (capped at `IMAGE_PACKS_LIST_MAX_ROOMS`) instead of issuing N
        // sequential full `/rooms/{roomId}/state` HTTP requests.
        self.image_pack_thumbnails.tasks.spawn(async move {
            let result = match crate::executor::timeout(IMAGE_PACKS_LIST_TIMEOUT, async {
                let account_pack = koushi_sdk::get_user_emotes_pack(&session).await?;
                let mut room_packs: BTreeMap<String, Vec<ImagePack>> = BTreeMap::new();
                if let Some(target_room_id) = room_id {
                    let packs = koushi_sdk::get_room_image_packs(&session, &target_room_id).await?;
                    // Always record the explicitly refreshed room (even when
                    // empty) so the reducer clears stale packs for that room
                    // while preserving other rooms' loaded packs.
                    room_packs.insert(target_room_id, packs);
                } else {
                    for room in session
                        .client()
                        .joined_rooms()
                        .into_iter()
                        .take(IMAGE_PACKS_LIST_MAX_ROOMS)
                    {
                        let rid = room.room_id().to_string();
                        if let Ok(packs) =
                            koushi_sdk::get_cached_room_image_packs(&session, &rid).await
                            && !packs.is_empty()
                        {
                            room_packs.insert(rid, packs);
                        }
                    }
                }
                Ok((account_pack, room_packs))
            })
            .await
            {
                Ok(inner) => inner,
                Err(_) => Err(ImagePacksFailureKind::Network),
            };
            let _ = tx
                .send(AccountMessage::ImagePacksListCompleted {
                    request_id,
                    generation,
                    user_id,
                    result,
                })
                .await;
        });
    }

    pub(super) fn handle_sync_image_packs(
        &self,
        packs: Arc<koushi_state::ImagePacksState>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            let _ = self
                .timeline_manager
                .send(crate::timeline::TimelineMessage::SyncImagePacks(packs))
                .await;
        })
    }

    pub(super) fn handle_image_packs_list_completed(
        &mut self,
        request_id: RequestId,
        generation: u64,
        user_id: String,
        result: ImagePacksListResult,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            self.reap_image_pack_thumbnail_tasks();
            // Stale-generation completions must not decrement the current
            // generation's `active_list_fetches` (reset on generation bump in
            // `abort_image_pack_thumbnail_tasks`).
            if generation != self.image_pack_thumbnails.generation {
                return;
            }
            self.image_pack_thumbnails.active_list_fetches = self
                .image_pack_thumbnails
                .active_list_fetches
                .saturating_sub(1);

            let session_matches = self
                .session
                .as_ref()
                .is_some_and(|session| session.info.user_id == user_id);
            if session_matches {
                match result {
                    Ok((account_pack, mut room_packs)) => {
                        self.send_actions(vec![AppAction::ImagePacksLoaded {
                            request_id: request_id.sequence,
                            account_pack: account_pack.clone(),
                            room_packs: room_packs.clone(),
                        }])
                        .await;
                        room_packs.retain(|_, packs| !packs.is_empty());
                        self.emit(CoreEvent::Account(AccountEvent::ImagePacksUpdated {
                            request_id,
                            account_key: AccountKey(user_id),
                            account_pack,
                            room_packs,
                        }));
                    }
                    Err(failure_kind) => {
                        self.send_actions(vec![AppAction::ImagePacksLoadFailed {
                            request_id: request_id.sequence,
                            failure_kind,
                        }])
                        .await;
                        self.emit_failure(
                            request_id,
                            CoreFailure::ImagePacksOperationFailed { kind: failure_kind },
                        );
                    }
                }
            }
            self.start_pending_image_packs_list_fetches().await;
        })
    }

    async fn start_pending_image_packs_list_fetches(&mut self) {
        while self.image_pack_thumbnails.active_list_fetches < IMAGE_PACKS_LIST_CONCURRENCY {
            let Some((request_id, room_id)) = self.image_pack_thumbnails.list_pending.pop_front()
            else {
                return;
            };
            self.spawn_image_packs_list(request_id, room_id).await;
        }
    }

    fn handle_load_room_packs(&mut self, request_id: RequestId, room_id: String) {
        self.reap_image_pack_thumbnail_tasks();
        if self.session.is_none() {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        }

        // Single-flight dedup across active + queued room pack loads: coalesce
        // duplicate request ids so every caller receives a terminal event.
        if let Some(waiters) = self
            .image_pack_thumbnails
            .room_packs_inflight
            .get_mut(&room_id)
        {
            if waiters.len() < IMAGE_PACKS_ROOM_LOAD_QUEUE_CAPACITY {
                waiters.push(request_id);
            } else {
                self.emit_failure(
                    request_id,
                    CoreFailure::ImagePacksOperationFailed {
                        kind: ImagePacksFailureKind::Network,
                    },
                );
            }
            return;
        }

        if self.image_pack_thumbnails.active_room_pack_loads < IMAGE_PACKS_ROOM_LOAD_CONCURRENCY {
            self.image_pack_thumbnails
                .room_packs_inflight
                .insert(room_id.clone(), vec![request_id]);
            self.spawn_load_room_packs(request_id, room_id);
        } else if self.image_pack_thumbnails.room_packs_pending.len()
            < IMAGE_PACKS_ROOM_LOAD_QUEUE_CAPACITY
        {
            self.image_pack_thumbnails
                .room_packs_inflight
                .insert(room_id.clone(), vec![request_id]);
            self.image_pack_thumbnails
                .room_packs_pending
                .push_back((request_id, room_id));
        } else {
            self.emit_failure(
                request_id,
                CoreFailure::ImagePacksOperationFailed {
                    kind: ImagePacksFailureKind::Network,
                },
            );
        }
    }

    fn spawn_load_room_packs(&mut self, request_id: RequestId, room_id: String) {
        let Some(session) = self.session.clone() else {
            let waiters = self
                .image_pack_thumbnails
                .room_packs_inflight
                .remove(&room_id)
                .filter(|ids| !ids.is_empty())
                .unwrap_or_else(|| vec![request_id]);
            for waiter_id in waiters {
                self.emit_failure(waiter_id, CoreFailure::SessionRequired);
            }
            return;
        };
        self.image_pack_thumbnails.active_room_pack_loads += 1;
        let generation = self.image_pack_thumbnails.generation;
        let user_id = session.info.user_id.clone();
        let tx = self.self_tx.clone();
        self.image_pack_thumbnails.tasks.spawn(async move {
            let result = load_room_image_packs_with_timeout(
                &session,
                &room_id,
                IMAGE_PACKS_ROOM_LOAD_TIMEOUT,
            )
            .await;
            let _ = tx
                .send(AccountMessage::ImagePacksRoomPacksCompleted {
                    request_id,
                    generation,
                    user_id,
                    room_id,
                    result,
                })
                .await;
        });
    }

    pub(super) fn handle_image_packs_room_packs_completed(
        &mut self,
        request_id: RequestId,
        generation: u64,
        user_id: String,
        room_id: String,
        result: ImagePacksRoomPacksResult,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            self.reap_image_pack_thumbnail_tasks();
            // Stale-generation completions must not decrement the current
            // generation's `active_room_pack_loads` (reset on generation bump
            // in `abort_image_pack_thumbnail_tasks`), or a late message from an
            // older generation would under-count an active load in this one.
            if generation != self.image_pack_thumbnails.generation {
                return;
            }
            self.image_pack_thumbnails.active_room_pack_loads = self
                .image_pack_thumbnails
                .active_room_pack_loads
                .saturating_sub(1);
            let waiters = self
                .image_pack_thumbnails
                .room_packs_inflight
                .remove(&room_id)
                .filter(|ids| !ids.is_empty())
                .unwrap_or_else(|| vec![request_id]);

            let session_matches = self
                .session
                .as_ref()
                .is_some_and(|session| session.info.user_id == user_id);
            if session_matches {
                match result {
                    Ok(packs) => {
                        let mut room_packs = BTreeMap::new();
                        if !packs.is_empty() {
                            room_packs.insert(room_id.clone(), packs.clone());
                        }
                        self.send_actions(vec![AppAction::ImagePackRoomUpdated { room_id, packs }])
                            .await;
                        for waiter_id in waiters {
                            self.emit(CoreEvent::Account(AccountEvent::ImagePacksUpdated {
                                request_id: waiter_id,
                                account_key: AccountKey(user_id.clone()),
                                account_pack: None,
                                room_packs: room_packs.clone(),
                            }));
                        }
                    }
                    Err(failure_kind) => {
                        for waiter_id in waiters {
                            self.emit_failure(
                                waiter_id,
                                CoreFailure::ImagePacksOperationFailed { kind: failure_kind },
                            );
                        }
                    }
                }
            }
            self.start_pending_room_pack_loads();
        })
    }

    fn start_pending_room_pack_loads(&mut self) {
        while self.image_pack_thumbnails.active_room_pack_loads < IMAGE_PACKS_ROOM_LOAD_CONCURRENCY
        {
            let Some((request_id, room_id)) =
                self.image_pack_thumbnails.room_packs_pending.pop_front()
            else {
                return;
            };
            self.spawn_load_room_packs(request_id, room_id);
        }
    }

    async fn handle_create_image_pack(
        &self,
        request_id: RequestId,
        scope: ImagePackScope,
        display_name: String,
        attribution: Option<String>,
        usage: Vec<ImagePackUsage>,
    ) {
        let Some(session) = &self.session else {
            self.fail_mutation(
                request_id,
                ImagePacksOperation::CreatePack,
                ImagePacksFailureKind::SessionRequired,
                None,
            )
            .await;
            return;
        };

        match koushi_sdk::create_image_pack(session, &scope, display_name, attribution, usage).await
        {
            Ok(pack) => {
                self.succeed_mutation(
                    request_id,
                    &session.info.user_id,
                    ImagePacksOperation::CreatePack,
                    scope,
                    Some(pack),
                )
                .await;
            }
            Err((failure_kind, reconciled)) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::CreatePack,
                    failure_kind,
                    reconciled.map(|p| (scope, p.map(|boxed| *boxed))),
                )
                .await;
            }
        }
    }

    async fn handle_delete_image_pack(&self, request_id: RequestId, scope: ImagePackScope) {
        let Some(session) = &self.session else {
            self.fail_mutation(
                request_id,
                ImagePacksOperation::DeletePack,
                ImagePacksFailureKind::SessionRequired,
                None,
            )
            .await;
            return;
        };

        match koushi_sdk::delete_image_pack(session, &scope).await {
            Ok(()) => {
                self.succeed_mutation(
                    request_id,
                    &session.info.user_id,
                    ImagePacksOperation::DeletePack,
                    scope,
                    None,
                )
                .await;
            }
            Err((failure_kind, reconciled)) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::DeletePack,
                    failure_kind,
                    reconciled.map(|p| (scope, p.map(|boxed| *boxed))),
                )
                .await;
            }
        }
    }

    async fn handle_add_image_to_pack(
        &self,
        request_id: RequestId,
        scope: ImagePackScope,
        shortcode: String,
        body: Option<String>,
        usage: Vec<ImagePackUsage>,
        source: ImagePackImageSource,
    ) {
        let Some(session) = &self.session else {
            self.fail_mutation(
                request_id,
                ImagePacksOperation::AddImage,
                ImagePacksFailureKind::SessionRequired,
                None,
            )
            .await;
            return;
        };

        if let Err(failure_kind) = koushi_state::validate_image_pack_scope(&scope) {
            self.fail_mutation(
                request_id,
                ImagePacksOperation::AddImage,
                failure_kind,
                None,
            )
            .await;
            return;
        }
        if let Err(failure_kind) = koushi_state::normalize_shortcode(&shortcode) {
            self.fail_mutation(
                request_id,
                ImagePacksOperation::AddImage,
                failure_kind,
                None,
            )
            .await;
            return;
        }

        let (url, info, cached_thumb) = match source {
            ImagePackImageSource::Mxc { url, info } => (url, info, None),
            ImagePackImageSource::Upload {
                mime_type,
                bytes,
                width,
                height,
                ..
            } => {
                if bytes.is_empty() || bytes.len() > koushi_sdk::MAX_IMAGE_PACK_UPLOAD_BYTES {
                    self.fail_mutation(
                        request_id,
                        ImagePacksOperation::AddImage,
                        ImagePacksFailureKind::InvalidImage,
                        None,
                    )
                    .await;
                    return;
                }
                let mime_essence = mime_type.split(';').next().unwrap_or("").trim();
                let mime_is_image = mime_essence
                    .get(..6)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("image/"));
                let Ok(detected_mime) = validate_image_pack_thumbnail_bytes(&bytes) else {
                    self.fail_mutation(
                        request_id,
                        ImagePacksOperation::AddImage,
                        ImagePacksFailureKind::InvalidImage,
                        None,
                    )
                    .await;
                    return;
                };
                if !mime_is_image {
                    self.fail_mutation(
                        request_id,
                        ImagePacksOperation::AddImage,
                        ImagePacksFailureKind::InvalidImage,
                        None,
                    )
                    .await;
                    return;
                }
                // Verify the target pack exists BEFORE uploading media so a
                // missing pack never leaks an orphaned upload on the server.
                match koushi_sdk::get_image_pack(session, &scope).await {
                    Ok(Some(_)) => {}
                    Ok(None) => {
                        self.fail_mutation(
                            request_id,
                            ImagePacksOperation::AddImage,
                            ImagePacksFailureKind::PackNotFound,
                            Some((scope, None)),
                        )
                        .await;
                        return;
                    }
                    Err(failure_kind) => {
                        self.fail_mutation(
                            request_id,
                            ImagePacksOperation::AddImage,
                            failure_kind,
                            None,
                        )
                        .await;
                        return;
                    }
                }
                let byte_len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                let uploaded_mxc = match koushi_sdk::upload_image_pack_media(
                    session,
                    detected_mime,
                    bytes.clone(),
                )
                .await
                {
                    Ok(mxc) => mxc,
                    Err(failure_kind) => {
                        self.fail_mutation(
                            request_id,
                            ImagePacksOperation::AddImage,
                            failure_kind,
                            None,
                        )
                        .await;
                        return;
                    }
                };
                let thumb = store_renderable_thumbnail_variant_for_account(
                    RenderableThumbnailKind::ImagePack,
                    session.info.user_id.as_str(),
                    &uploaded_mxc,
                    IMAGE_PACK_THUMBNAIL_IDENTITY,
                    RenderableThumbnailContent {
                        bytes,
                        mime_type: Some(detected_mime.to_owned()),
                        width,
                        height,
                    },
                )
                .ok();
                let info = Some(ImagePackImageInfo {
                    mimetype: Some(detected_mime.to_owned()),
                    w: width,
                    h: height,
                    size: Some(byte_len),
                });
                (uploaded_mxc, info, thumb)
            }
        };

        let effective_usage = if usage.is_empty() {
            vec![ImagePackUsage::Emoticon, ImagePackUsage::Sticker]
        } else {
            normalize_usage(usage)
        };
        let image = ImagePackImage {
            url: url.clone(),
            body,
            info,
            usage: effective_usage,
        };

        match koushi_sdk::add_image_to_pack(session, &scope, &shortcode, image).await {
            Ok(pack) => {
                if let Some(thumbnail) = cached_thumb {
                    self.send_actions(vec![AppAction::ImagePackThumbnailUpdated {
                        mxc_uri: url,
                        thumbnail,
                    }])
                    .await;
                }
                self.succeed_mutation(
                    request_id,
                    &session.info.user_id,
                    ImagePacksOperation::AddImage,
                    scope,
                    Some(pack),
                )
                .await;
            }
            Err((failure_kind, reconciled)) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::AddImage,
                    failure_kind,
                    reconciled.map(|p| (scope, p.map(|boxed| *boxed))),
                )
                .await;
            }
        }
    }

    async fn handle_remove_image_from_pack(
        &self,
        request_id: RequestId,
        scope: ImagePackScope,
        shortcode: String,
    ) {
        let Some(session) = &self.session else {
            self.fail_mutation(
                request_id,
                ImagePacksOperation::RemoveImage,
                ImagePacksFailureKind::SessionRequired,
                None,
            )
            .await;
            return;
        };

        match koushi_sdk::remove_image_from_pack(session, &scope, &shortcode).await {
            Ok(pack) => {
                self.succeed_mutation(
                    request_id,
                    &session.info.user_id,
                    ImagePacksOperation::RemoveImage,
                    scope,
                    Some(pack),
                )
                .await;
            }
            Err((failure_kind, reconciled)) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::RemoveImage,
                    failure_kind,
                    reconciled.map(|p| (scope, p.map(|boxed| *boxed))),
                )
                .await;
            }
        }
    }

    async fn handle_set_shortcode(
        &self,
        request_id: RequestId,
        scope: ImagePackScope,
        old_shortcode: String,
        new_shortcode: String,
    ) {
        let Some(session) = &self.session else {
            self.fail_mutation(
                request_id,
                ImagePacksOperation::SetShortcode,
                ImagePacksFailureKind::SessionRequired,
                None,
            )
            .await;
            return;
        };

        match koushi_sdk::set_shortcode_in_pack(session, &scope, &old_shortcode, &new_shortcode)
            .await
        {
            Ok(pack) => {
                self.succeed_mutation(
                    request_id,
                    &session.info.user_id,
                    ImagePacksOperation::SetShortcode,
                    scope,
                    Some(pack),
                )
                .await;
            }
            Err((failure_kind, reconciled)) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::SetShortcode,
                    failure_kind,
                    reconciled.map(|p| (scope, p.map(|boxed| *boxed))),
                )
                .await;
            }
        }
    }

    async fn handle_import_image_pack(
        &self,
        request_id: RequestId,
        scope: ImagePackScope,
        json: String,
        replace: bool,
    ) {
        let Some(session) = &self.session else {
            self.fail_mutation(
                request_id,
                ImagePacksOperation::ImportPack,
                ImagePacksFailureKind::SessionRequired,
                None,
            )
            .await;
            return;
        };

        match koushi_sdk::import_image_pack(session, &scope, &json, replace).await {
            Ok(pack) => {
                self.succeed_mutation(
                    request_id,
                    &session.info.user_id,
                    ImagePacksOperation::ImportPack,
                    scope,
                    Some(pack),
                )
                .await;
            }
            Err((failure_kind, reconciled)) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::ImportPack,
                    failure_kind,
                    reconciled.map(|p| (scope, p.map(|boxed| *boxed))),
                )
                .await;
            }
        }
    }

    async fn handle_export_image_pack(&self, request_id: RequestId, scope: ImagePackScope) {
        let Some(session) = &self.session else {
            self.fail_mutation(
                request_id,
                ImagePacksOperation::ExportPack,
                ImagePacksFailureKind::SessionRequired,
                None,
            )
            .await;
            return;
        };

        let pack = match koushi_sdk::get_image_pack(session, &scope).await {
            Ok(Some(pack)) => pack,
            Ok(None) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::ExportPack,
                    ImagePacksFailureKind::PackNotFound,
                    None,
                )
                .await;
                return;
            }
            Err(failure_kind) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::ExportPack,
                    failure_kind,
                    None,
                )
                .await;
                return;
            }
        };

        let json = match koushi_sdk::serialize_image_pack_json(&pack) {
            Ok(json) => json,
            Err(failure_kind) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::ExportPack,
                    failure_kind,
                    None,
                )
                .await;
                return;
            }
        };

        self.send_actions(vec![AppAction::ImagePackMutationSucceeded {
            request_id: request_id.sequence,
            operation: ImagePacksOperation::ExportPack,
            scope: scope.clone(),
            pack: Some(pack),
        }])
        .await;
        self.emit(CoreEvent::Account(AccountEvent::ImagePackExported {
            request_id,
            account_key: AccountKey(session.info.user_id.clone()),
            scope,
            json,
        }));
    }

    async fn handle_download_image_pack_thumbnail(
        &mut self,
        request_id: RequestId,
        mxc_uri: String,
    ) {
        self.reap_image_pack_thumbnail_tasks();
        if self.session.is_none() {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        }

        let mxc = <&MxcUri>::from(mxc_uri.as_str());
        if !mxc.is_valid() {
            self.send_actions(vec![AppAction::ImagePackThumbnailUpdated {
                mxc_uri,
                thumbnail: AvatarThumbnailState::Failed {
                    request_id: request_id.sequence,
                    kind: AvatarThumbnailFailureKind::Unsupported,
                },
            }])
            .await;
            return;
        }

        // Single-flight dedup across active + queued URIs.
        if self.image_pack_thumbnails.inflight.contains(&mxc_uri) {
            return;
        }

        match image_pack_thumbnail_admission(
            self.image_pack_thumbnails.active_fetches,
            self.image_pack_thumbnails.pending.len(),
        ) {
            ImagePackThumbnailAdmission::SpawnNow => {
                self.image_pack_thumbnails.inflight.insert(mxc_uri.clone());
                self.spawn_image_pack_thumbnail_fetch(mxc_uri, request_id.sequence);
            }
            ImagePackThumbnailAdmission::Queue => {
                self.image_pack_thumbnails.inflight.insert(mxc_uri.clone());
                self.image_pack_thumbnails
                    .pending
                    .push_back((mxc_uri, request_id.sequence));
            }
            ImagePackThumbnailAdmission::RejectCapacity => {
                self.send_actions(vec![AppAction::ImagePackThumbnailUpdated {
                    mxc_uri,
                    thumbnail: AvatarThumbnailState::Failed {
                        request_id: request_id.sequence,
                        kind: AvatarThumbnailFailureKind::Capacity,
                    },
                }])
                .await;
            }
        }
    }

    fn spawn_image_pack_thumbnail_fetch(&mut self, mxc_uri: String, request_sequence: u64) {
        let Some(session) = self.session.clone() else {
            self.image_pack_thumbnails.inflight.remove(&mxc_uri);
            return;
        };
        self.image_pack_thumbnails.active_fetches += 1;
        let generation = self.image_pack_thumbnails.generation;
        let account_work = self.account_work.clone();
        let tx = self.self_tx.clone();
        self.image_pack_thumbnails.tasks.spawn(async move {
            let _work_permit = account_work
                .acquire(crate::account_work::AccountWorkKind::MediaPrefetch)
                .await;
            let thumbnail = match download_image_pack_thumbnail_bytes(
                &session,
                &mxc_uri,
                MAX_IMAGE_PACK_THUMBNAIL_ENTRY_BYTES,
                IMAGE_PACK_THUMBNAIL_TIMEOUT,
            )
            .await
            .and_then(|bytes| {
                let detected_mime = validate_image_pack_thumbnail_bytes(&bytes)?;
                Ok((bytes, detected_mime))
            }) {
                Ok((bytes, detected_mime)) => match store_renderable_thumbnail_variant_for_account(
                    RenderableThumbnailKind::ImagePack,
                    session.info.user_id.as_str(),
                    &mxc_uri,
                    IMAGE_PACK_THUMBNAIL_IDENTITY,
                    RenderableThumbnailContent {
                        bytes,
                        mime_type: Some(detected_mime.to_owned()),
                        width: None,
                        height: None,
                    },
                ) {
                    Ok(stored) => stored,
                    Err(_) => AvatarThumbnailState::Failed {
                        request_id: request_sequence,
                        kind: AvatarThumbnailFailureKind::Unsupported,
                    },
                },
                Err(kind) => AvatarThumbnailState::Failed {
                    request_id: request_sequence,
                    kind,
                },
            };
            let _ = tx
                .send(AccountMessage::ImagePackThumbnailFetched {
                    mxc_uri,
                    generation,
                    thumbnail,
                })
                .await;
        });
    }

    pub(super) fn handle_image_pack_thumbnail_fetched(
        &mut self,
        mxc_uri: String,
        generation: u64,
        thumbnail: AvatarThumbnailState,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            self.reap_image_pack_thumbnail_tasks();
            if generation != self.image_pack_thumbnails.generation {
                return;
            }
            self.image_pack_thumbnails.active_fetches =
                self.image_pack_thumbnails.active_fetches.saturating_sub(1);
            self.image_pack_thumbnails.inflight.remove(&mxc_uri);
            self.send_actions(vec![AppAction::ImagePackThumbnailUpdated {
                mxc_uri,
                thumbnail,
            }])
            .await;
            self.start_pending_image_pack_thumbnail_fetches();
        })
    }

    fn start_pending_image_pack_thumbnail_fetches(&mut self) {
        while self.image_pack_thumbnails.active_fetches < IMAGE_PACK_THUMBNAIL_CONCURRENCY {
            let Some((mxc_uri, request_sequence)) = self.image_pack_thumbnails.pending.pop_front()
            else {
                return;
            };
            self.spawn_image_pack_thumbnail_fetch(mxc_uri, request_sequence);
        }
    }

    fn reap_image_pack_thumbnail_tasks(&mut self) {
        while self.image_pack_thumbnails.tasks.try_join_next().is_some() {}
    }

    pub(super) fn abort_image_pack_thumbnail_tasks(&mut self) {
        self.image_pack_thumbnails.tasks = tokio::task::JoinSet::new();
        self.image_pack_thumbnails.inflight.clear();
        self.image_pack_thumbnails.pending.clear();
        self.image_pack_thumbnails.active_fetches = 0;
        self.image_pack_thumbnails.list_pending.clear();
        self.image_pack_thumbnails.active_list_fetches = 0;
        self.image_pack_thumbnails.room_packs_inflight.clear();
        self.image_pack_thumbnails.room_packs_pending.clear();
        self.image_pack_thumbnails.active_room_pack_loads = 0;
        self.image_pack_thumbnails.generation =
            self.image_pack_thumbnails.generation.wrapping_add(1);
    }

    async fn succeed_mutation(
        &self,
        request_id: RequestId,
        user_id: &str,
        operation: ImagePacksOperation,
        scope: ImagePackScope,
        pack: Option<ImagePack>,
    ) {
        let (account_pack, room_packs) = match (&scope, &pack) {
            (ImagePackScope::Account, pack) => (pack.clone(), BTreeMap::new()),
            (ImagePackScope::Room { room_id, .. }, Some(pack)) => {
                let mut map = BTreeMap::new();
                map.insert(room_id.clone(), vec![pack.clone()]);
                (None, map)
            }
            (ImagePackScope::Room { .. }, None) => (None, BTreeMap::new()),
        };
        self.send_actions(vec![AppAction::ImagePackMutationSucceeded {
            request_id: request_id.sequence,
            operation,
            scope,
            pack,
        }])
        .await;
        self.emit(CoreEvent::Account(AccountEvent::ImagePacksUpdated {
            request_id,
            account_key: AccountKey(user_id.to_owned()),
            account_pack,
            room_packs,
        }));
    }

    async fn fail_mutation(
        &self,
        request_id: RequestId,
        operation: ImagePacksOperation,
        failure_kind: ImagePacksFailureKind,
        reconciled: Option<(ImagePackScope, Option<ImagePack>)>,
    ) {
        self.send_actions(vec![AppAction::ImagePackMutationFailed {
            request_id: request_id.sequence,
            operation,
            failure_kind,
            reconciled,
        }])
        .await;
        self.emit_failure(
            request_id,
            CoreFailure::ImagePacksOperationFailed { kind: failure_kind },
        );
    }
}
