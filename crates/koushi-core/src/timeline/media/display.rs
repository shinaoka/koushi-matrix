//! Display workers return a lease to the account service. They never publish
//! into the explicit download map or retain a pin in the resident timeline.
use super::*;
use crate::display_demand::{
    INLINE_THUMBNAIL_SIZE, Rendition, TaskOutcome, WorkKey, display_source_revision,
};
use crate::display_demand_service::{DisplayJobTicket, DisplayPublication};
use crate::media_download::{
    MEDIA_DOWNLOAD_BOUNDED_PREVIEW_MAX_BYTES, MEDIA_DOWNLOAD_INLINE_ORIGINAL_MAX_BYTES,
    MEDIA_DOWNLOAD_THUMBNAIL_MAX_BYTES,
};
use koushi_state::AvatarThumbnailState;

impl TimelineActor {
    pub(super) fn start_display_job(&mut self, work: WorkKey, ticket: DisplayJobTicket) {
        let job = ticket.job();
        let session = self.session.clone();
        let room_id = self.key.room_id().to_owned();
        let data_dir = self.data_dir.clone();
        let source = self.display_job_source(&work);
        let task = executor::spawn(async move {
            let result = match work.rendition {
                Rendition::GifRemote => display_provider_gif(&work.source.event_id).await,
                Rendition::Thumbnail if work.source.revision == 0 => {
                    display_thumbnail(&session, &work.source.event_id).await
                }
                Rendition::Thumbnail => {
                    // Gallery preview tile: resolve a bounded thumbnail rendition
                    // under its own gallery cache identity so it never overwrites
                    // or collides with an explicit original download (#2605).
                    display_gallery_preview(session, data_dir, room_id, source, work).await
                }
                _ => display_file(session, data_dir, room_id, source, work).await,
            };
            if let Some((publication, bytes, digest)) = result {
                ticket.publish(publication, bytes, digest);
            } else {
                ticket.complete(TaskOutcome::Failed);
            }
        });
        self.display_jobs.insert(job, task);
    }

    pub(in super::super) fn display_job_source(&self, work: &WorkKey) -> Option<PrivateMediaEntry> {
        match work.rendition {
            Rendition::GifRemote => None,
            Rendition::Thumbnail if work.source.revision == 0 => None,
            Rendition::Thumbnail => {
                // Gallery projections merge window items with media-browser rows
                // (browser rows win, `merge_media_gallery_items`), so off-window
                // gallery previews resolve their private source from the media
                // browser when absent from resident `media_sources` (#2616).
                self.media_browser_source(&work.source.event_id)
                    .or_else(|| self.media_sources.get(&work.source.event_id).cloned())
            }
            _ => self.media_sources.get(&work.source.event_id).cloned(),
        }
    }
}

async fn display_gallery_preview(
    session: Arc<MatrixClientSession>,
    data_dir: Option<PathBuf>,
    room: String,
    entry: Option<PrivateMediaEntry>,
    work: WorkKey,
) -> Option<(DisplayPublication, u64, u64)> {
    let entry = entry?;
    let actual = super::super::item_projection::timeline_media_source_from_sdk(&entry.source);
    if display_source_revision(&actual.mxc_uri) != work.source.revision {
        return None;
    }
    let selection = MediaDownloadSelection::Thumbnail {
        width: INLINE_THUMBNAIL_SIZE.0.into(),
        height: INLINE_THUMBNAIL_SIZE.1.into(),
    };
    let request = media_request_for_download(&entry, &selection)?;
    let identity = format!("gallery:{}:{}", work.source.event_id, work.source.revision);
    let MediaDownloadOutcome::Ready(ready) = TimelineActor::download_media_for_with_limits(
        session,
        data_dir,
        room,
        identity,
        entry,
        &selection,
        request,
        MEDIA_DOWNLOAD_THUMBNAIL_MAX_BYTES,
        MEDIA_DOWNLOAD_TIMEOUT,
    )
    .await
    else {
        return None;
    };
    Some((
        DisplayPublication {
            state: ready.download_state,
            _hold: Box::new(ready.pin),
        },
        ready.byte_count,
        display_source_revision(&ready.source_ref),
    ))
}

async fn display_provider_gif(id: &str) -> Option<(DisplayPublication, u64, u64)> {
    let url = id.strip_prefix("gif:")?;
    // The provider whose allowlist admits the URL; admission already matched
    // it against the row's provider and the enabled setting.
    let provider = crate::gif_provider::gif_provider_for_media_url(url)?;
    let cache_key = crate::renderable_thumbnail::renderable_thumbnail_cache_key(
        crate::renderable_thumbnail::RenderableThumbnailKind::GifRemote,
        crate::gif_provider::GIF_REMOTE_CACHE_SCOPE,
        url,
    );
    let (source_ref, width, height) = if let Some(existing) =
        crate::renderable_thumbnail::lookup_renderable_thumbnail(&cache_key)
    {
        (cache_key, existing.width, existing.height)
    } else {
        let fetched = provider.fetch_media(url).await.ok()?;
        let width = Some(u64::from(fetched.width));
        let height = Some(u64::from(fetched.height));
        let content = crate::renderable_thumbnail::RenderableThumbnailContent {
            bytes: fetched.bytes,
            mime_type: Some("image/gif".to_owned()),
            width,
            height,
        };
        let AvatarThumbnailState::Ready { source_ref, .. } =
            crate::renderable_thumbnail::store_renderable_thumbnail_variant_for_account(
                crate::renderable_thumbnail::RenderableThumbnailKind::GifRemote,
                crate::gif_provider::GIF_REMOTE_CACHE_SCOPE,
                url,
                "gif-remote",
                content,
            )
            .ok()?
        else {
            return None;
        };
        (source_ref, width, height)
    };
    let lease = crate::renderable_thumbnail::pin_display_thumbnail(&source_ref).ok()?;
    let bytes = lease.byte_len() as u64;
    let digest = display_source_revision(&source_ref);
    Some((
        DisplayPublication {
            state: TimelineMediaDownloadState::Ready {
                source_ref,
                width,
                height,
                mime_type: Some("image/gif".to_owned()),
            },
            _hold: Box::new(lease),
        },
        bytes,
        digest,
    ))
}

async fn display_file(
    session: Arc<MatrixClientSession>,
    data_dir: Option<PathBuf>,
    room: String,
    entry: Option<PrivateMediaEntry>,
    work: WorkKey,
) -> Option<(DisplayPublication, u64, u64)> {
    let entry = entry?;
    let actual = super::super::item_projection::timeline_media_source_from_sdk(&entry.source);
    if display_source_revision(&actual.mxc_uri) != work.source.revision {
        return None;
    }
    let (selection, max_bytes) = match work.rendition {
        Rendition::InlineThumbnail => (
            MediaDownloadSelection::Thumbnail {
                width: INLINE_THUMBNAIL_SIZE.0.into(),
                height: INLINE_THUMBNAIL_SIZE.1.into(),
            },
            MEDIA_DOWNLOAD_THUMBNAIL_MAX_BYTES,
        ),
        Rendition::BoundedPreview => (
            MediaDownloadSelection::File,
            MEDIA_DOWNLOAD_BOUNDED_PREVIEW_MAX_BYTES,
        ),
        Rendition::InlineOriginal => (
            MediaDownloadSelection::File,
            MEDIA_DOWNLOAD_INLINE_ORIGINAL_MAX_BYTES,
        ),
        _ => return None,
    };
    let request = media_request_for_download(&entry, &selection)?;
    // Deliberately not the explicit file cache key. A late writer of a
    // previous revision must never overwrite a replacement or a saved file.
    let identity = format!("display:{}:{}", work.source.event_id, work.source.revision);
    let MediaDownloadOutcome::Ready(ready) = TimelineActor::download_media_for_with_limits(
        session,
        data_dir,
        room,
        identity,
        entry,
        &selection,
        request,
        max_bytes,
        MEDIA_DOWNLOAD_TIMEOUT,
    )
    .await
    else {
        return None;
    };
    Some((
        DisplayPublication {
            state: ready.download_state,
            _hold: Box::new(ready.pin),
        },
        ready.byte_count,
        display_source_revision(&ready.source_ref),
    ))
}

async fn display_thumbnail(
    session: &MatrixClientSession,
    id: &str,
) -> Option<(DisplayPublication, u64, u64)> {
    let thumbnail = if let Some(uri) = id.strip_prefix("avatar:") {
        crate::account::download_avatar_thumbnail(session, uri)
            .await
            .ok()?
    } else if let Some(uri) = id.strip_prefix("emoji:") {
        crate::account::download_image_pack_thumbnail(session, uri)
            .await
            .ok()?
    } else {
        let uri = id.strip_prefix("link:")?;
        let mxc = <&matrix_sdk::ruma::MxcUri>::from(uri);
        if !mxc.is_valid() {
            return None;
        }
        crate::link_preview::download_preview_image(session, &mxc.to_owned(), uri)
            .await
            .ok()?
    };
    let AvatarThumbnailState::Ready {
        source_ref,
        width,
        height,
        mime_type,
    } = thumbnail
    else {
        return None;
    };
    let lease = crate::renderable_thumbnail::pin_display_thumbnail(&source_ref).ok()?;
    let bytes = lease.byte_len() as u64;
    let digest = display_source_revision(&source_ref);
    Some((
        DisplayPublication {
            state: TimelineMediaDownloadState::Ready {
                source_ref,
                width,
                height,
                mime_type,
            },
            _hold: Box::new(lease),
        },
        bytes,
        digest,
    ))
}
