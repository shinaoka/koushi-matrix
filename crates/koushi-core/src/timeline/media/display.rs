//! Display workers return a lease to the account service. They never publish
//! into the explicit download map or retain a pin in the resident timeline.
use super::*;
use crate::display_demand::{
    INLINE_THUMBNAIL_SIZE, Rendition, TaskOutcome, WorkKey, display_source_revision,
};
use crate::display_demand_service::{DisplayJobTicket, DisplayPublication};
use koushi_state::AvatarThumbnailState;

impl TimelineActor {
    pub(super) fn start_display_job(&mut self, work: WorkKey, ticket: DisplayJobTicket) {
        let job = ticket.job();
        let session = self.session.clone();
        let room_id = self.key.room_id().to_owned();
        let data_dir = self.data_dir.clone();
        let source = self.media_sources.get(&work.source.event_id).cloned();
        let task = executor::spawn(async move {
            let result = if work.rendition == Rendition::Thumbnail {
                display_thumbnail(&session, &work.source.event_id).await
            } else {
                display_file(session, data_dir, room_id, source, work).await
            };
            if let Some((publication, bytes, digest)) = result {
                ticket.publish(publication, bytes, digest);
            } else {
                ticket.complete(TaskOutcome::Failed);
            }
        });
        self.display_jobs.insert(job, task);
    }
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
    let selection = match work.rendition {
        Rendition::InlineThumbnail => MediaDownloadSelection::Thumbnail {
            width: INLINE_THUMBNAIL_SIZE.0.into(),
            height: INLINE_THUMBNAIL_SIZE.1.into(),
        },
        Rendition::BoundedPreview | Rendition::InlineOriginal => MediaDownloadSelection::File,
        _ => return None,
    };
    let request = media_request_for_download(&entry, &selection)?;
    // Deliberately not the explicit file cache key. A late writer of a
    // previous revision must never overwrite a replacement or a saved file.
    let identity = format!("display:{}:{}", work.source.event_id, work.source.revision);
    let MediaDownloadOutcome::Ready(ready) = TimelineActor::download_media_for(
        session, data_dir, room, identity, entry, &selection, request,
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
