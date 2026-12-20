use koushi_state::{AppAction, TimelineMediaKind as GalleryTimelineMediaKind};

use matrix_sdk::attachment::AttachmentInfo;

use koushi_protocol::command::{UploadMediaKind, UploadMediaRequest};
use koushi_protocol::event::{TimelineDiff, TimelineItemId, TimelineMediaKind};

use matrix_sdk::ruma::uint;

use koushi_protocol::command::{
    ImageUploadCompressionPolicy, ImageUploadCompressionState, ImageUploadDimensions,
    ImageUploadVariantInfo, ImageUploadVariantKind,
};

use super::super::display_projection::apply_timeline_diffs_to_items;
use super::super::item_projection::attachment_info_for_upload;
use super::super::test_support::{room_key, timeline_item, timeline_media_item};
use super::{authoritative_media_gallery_replacement, media_gallery_items_from_timeline_items};

fn media_entry() -> super::PrivateMediaEntry {
    super::PrivateMediaEntry {
        source: matrix_sdk::ruma::events::room::MediaSource::Plain(
            matrix_sdk::ruma::OwnedMxcUri::from("mxc://test/media"),
        ),
        thumbnail_source: None,
        mimetype: None,
        size: 0,
        width: None,
        height: None,
        thumbnail_mimetype: None,
        thumbnail_width: None,
        thumbnail_height: None,
    }
}

#[test]
fn media_gallery_projection_keeps_event_media_newest_first() {
    let mut transaction_media = timeline_media_item(
        "$local:test",
        "@me:test",
        None,
        3,
        "local.png",
        TimelineMediaKind::Image,
    );
    transaction_media.id = TimelineItemId::Transaction {
        transaction_id: "txn-local".to_owned(),
    };
    let items = vec![
        timeline_media_item(
            "$old:test",
            "@alice:test",
            Some("Alice"),
            1,
            "old.png",
            TimelineMediaKind::Image,
        ),
        timeline_item("$text:test", Some("text"), "@bob:test", false),
        transaction_media,
        timeline_media_item(
            "$new:test",
            "@carol:test",
            Some("Carol"),
            2,
            "new.png",
            TimelineMediaKind::Image,
        ),
    ];

    let gallery = media_gallery_items_from_timeline_items(&room_key(), &items);

    assert_eq!(gallery.len(), 2);
    assert_eq!(gallery[0].event_id, "$new:test");
    assert_eq!(gallery[0].sender.as_deref(), Some("@carol:test"));
    assert_eq!(gallery[0].sender_label.as_deref(), Some("Carol"));
    assert_eq!(gallery[0].timestamp_ms, 2);
    assert_eq!(gallery[0].media.kind, GalleryTimelineMediaKind::Image);
    assert_eq!(gallery[0].media.filename, "new.png");
    assert!(gallery[0].media.source.encrypted);
    assert_eq!(
        gallery[0].media.thumbnail.as_ref().map(|thumb| thumb.width),
        Some(Some(160))
    );
    assert_eq!(gallery[1].event_id, "$old:test");
}

#[test]
fn media_gallery_projection_recomputes_after_timeline_diffs() {
    let mut items = vec![
        timeline_media_item(
            "$old:test",
            "@alice:test",
            None,
            1,
            "old.png",
            TimelineMediaKind::Image,
        ),
        timeline_media_item(
            "$new:test",
            "@bob:test",
            None,
            2,
            "new.png",
            TimelineMediaKind::Image,
        ),
    ];

    apply_timeline_diffs_to_items(&mut items, &[TimelineDiff::Remove { index: 1 }]);
    let gallery = media_gallery_items_from_timeline_items(&room_key(), &items);
    assert_eq!(gallery.len(), 1);
    assert_eq!(gallery[0].event_id, "$old:test");

    apply_timeline_diffs_to_items(&mut items, &[TimelineDiff::Reset { items: Vec::new() }]);
    assert!(media_gallery_items_from_timeline_items(&room_key(), &items).is_empty());
}

#[test]
fn relay_overflow_authoritative_snapshot_replaces_media_gallery_and_emits_action() {
    let key = room_key();
    let old_navigation = vec![timeline_media_item(
        "$old:test",
        "@alice:test",
        None,
        1,
        "old.png",
        TimelineMediaKind::Image,
    )];
    let new_navigation = vec![timeline_media_item(
        "$new:test",
        "@bob:test",
        None,
        2,
        "new.png",
        TimelineMediaKind::Image,
    )];
    let old_gallery = media_gallery_items_from_timeline_items(&key, &old_navigation);
    let replacement = authoritative_media_gallery_replacement(
        &key,
        &old_gallery,
        Vec::new(),
        koushi_state::MediaGalleryPagination::Idle,
        &new_navigation,
    )
    .expect("changed authoritative snapshot must emit gallery replacement");
    assert_eq!(replacement.items.len(), 1);
    assert_eq!(replacement.items[0].event_id, "$new:test");
    assert!(matches!(
        replacement.action,
        AppAction::MediaGalleryUpdated { items, .. }
            if items.len() == 1 && items[0].event_id == "$new:test"
    ));
}

#[test]
fn media_source_reconciliation_drops_removed_events_but_keeps_downloads() {
    let mut media_sources = std::collections::HashMap::new();
    for event_id in ["$resident:test", "$removed:test", "$downloading:test"] {
        media_sources.insert(event_id.to_owned(), media_entry());
    }
    let resident: std::collections::HashSet<String> =
        ["$resident:test".to_owned()].into_iter().collect();
    let downloads: std::collections::HashSet<String> =
        ["$downloading:test".to_owned()].into_iter().collect();

    super::retain_resident_media_sources(&mut media_sources, &resident, &downloads);

    assert!(media_sources.contains_key("$resident:test"));
    assert!(media_sources.contains_key("$downloading:test"));
    assert!(!media_sources.contains_key("$removed:test"));
}

#[test]
fn completed_download_releases_media_source_only_when_the_event_left_the_window() {
    let mut media_sources = std::collections::HashMap::new();
    media_sources.insert("$gone:test".to_owned(), media_entry());
    media_sources.insert("$resident:test".to_owned(), media_entry());
    let items = vec![timeline_item(
        "$resident:test",
        Some("text"),
        "@bob:test",
        false,
    )];

    super::release_removed_media_source(&mut media_sources, &items, "$gone:test");
    assert!(!media_sources.contains_key("$gone:test"));

    super::release_removed_media_source(&mut media_sources, &items, "$resident:test");
    assert!(media_sources.contains_key("$resident:test"));
}

#[test]
fn sdk_media_diffs_that_can_remove_entries_are_classified() {
    use std::sync::Arc;

    use eyeball_im::VectorDiff;
    use matrix_sdk_ui::timeline::TimelineItem as SdkTimelineItem;

    type Diff = VectorDiff<Arc<SdkTimelineItem>>;

    assert!(super::sdk_media_diff_removes_items(&Diff::PopFront));
    assert!(super::sdk_media_diff_removes_items(&Diff::PopBack));
    assert!(super::sdk_media_diff_removes_items(&Diff::Remove {
        index: 0
    }));
    assert!(super::sdk_media_diff_removes_items(&Diff::Truncate {
        length: 0
    }));
    assert!(!super::sdk_media_diff_removes_items(&Diff::Clear));
}

#[test]
fn attachment_info_for_image_upload_uses_selected_variant_metadata() {
    let request = UploadMediaRequest {
        filename: "private-screenshot.jpg".to_owned(),
        mime_type: "image/jpeg".to_owned(),
        bytes: vec![1, 2, 3, 4],
        kind: UploadMediaKind::Image {
            width: Some(1200),
            height: Some(900),
        },
        compression: Some(ImageUploadCompressionState {
            mode: koushi_state::ImageUploadCompressionMode::Always,
            policy: ImageUploadCompressionPolicy::default(),
            original: ImageUploadVariantInfo {
                mime_type: "image/jpeg".to_owned(),
                byte_count: 3_200_000,
                dimensions: Some(ImageUploadDimensions {
                    width: 4032,
                    height: 3024,
                }),
            },
            selected: ImageUploadVariantInfo {
                mime_type: "image/jpeg".to_owned(),
                byte_count: 4,
                dimensions: Some(ImageUploadDimensions {
                    width: 1200,
                    height: 900,
                }),
            },
            selected_variant: ImageUploadVariantKind::Compressed,
            skipped_small_image: false,
            metadata_stripped: true,
            thumbnail_refreshed: true,
        }),
        thumbnail: None,
        caption: None,
    };

    match attachment_info_for_upload(&request) {
        AttachmentInfo::Image(info) => {
            assert_eq!(info.width, Some(uint!(1200)));
            assert_eq!(info.height, Some(uint!(900)));
            assert_eq!(info.size, Some(uint!(4)));
        }
        other => panic!("expected image info, got {other:?}"),
    }
}

/// Download one event's media exactly as the actor does, for the cache-key test.
async fn download_cached(
    session: &std::sync::Arc<koushi_sdk::MatrixClientSession>,
    data_dir: &std::path::Path,
    selection: &koushi_protocol::command::MediaDownloadSelection,
) -> super::MediaDownloadReady {
    let entry = media_entry();
    let request = super::media_request_for_download(&entry, selection).expect("supported request");
    match super::TimelineActor::download_media_for(
        session.clone(),
        Some(data_dir.to_path_buf()),
        "!room:example.invalid".to_owned(),
        "$media:example.invalid".to_owned(),
        entry,
        selection,
        request,
    )
    .await
    {
        super::MediaDownloadOutcome::Ready(ready) => *ready,
        super::MediaDownloadOutcome::Failed(kind) => panic!("download failed: {kind:?}"),
    }
}

/// #1770: the managed entry must name what was downloaded, not only the event.
/// A thumbnail request and a `File` request for one event are different bytes,
/// so whichever ran first must never answer the other.
#[tokio::test]
async fn a_thumbnail_download_and_a_file_download_of_one_event_stay_separate() {
    use koushi_protocol::command::MediaDownloadSelection;
    use matrix_sdk::ruma::api::client::media::get_content_thumbnail::v3::Method;
    use matrix_sdk::test_utils::mocks::MatrixMockServer;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    server.mock_authed_media_download().ok_image().mount().await;
    server
        .mock_authed_media_thumbnail(Method::Scale, 800, 800, false)
        .ok()
        .mount()
        .await;
    let session = std::sync::Arc::new(koushi_sdk::MatrixClientSession::from_client_for_testing(
        client.clone(),
        koushi_state::SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().expect("user id").to_string(),
            device_id: client.device_id().expect("device id").to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let thumbnail = MediaDownloadSelection::Thumbnail {
        width: 800,
        height: 800,
    };
    let file = MediaDownloadSelection::File;

    // Either order: the second download must not be answered from the first.
    for thumbnail_first in [true, false] {
        let data_dir = tempfile::tempdir().expect("data dir");
        let (first, second) = if thumbnail_first {
            (&thumbnail, &file)
        } else {
            (&file, &thumbnail)
        };
        let first_ready = download_cached(&session, data_dir.path(), first).await;
        let second_ready = download_cached(&session, data_dir.path(), second).await;
        let (file_ready, thumbnail_ready) = if thumbnail_first {
            (second_ready, first_ready)
        } else {
            (first_ready, second_ready)
        };

        assert_ne!(
            file_ready.source_ref, thumbnail_ready.source_ref,
            "thumbnail_first={thumbnail_first}: both selections must name distinct cache entries"
        );
        assert_ne!(
            file_ready.path, thumbnail_ready.path,
            "thumbnail_first={thumbnail_first}: both selections must write distinct files"
        );
        assert_eq!(
            std::fs::read(&file_ready.path).expect("file bytes"),
            b"binaryjpegfullimagedata",
            "thumbnail_first={thumbnail_first}: the File entry must hold the original bytes"
        );
        assert_eq!(
            std::fs::read(&thumbnail_ready.path).expect("thumbnail bytes"),
            b"binaryjpegthumbnaildata",
            "thumbnail_first={thumbnail_first}: the thumbnail entry must hold the thumbnail"
        );
    }
}

fn quote_media_entry(mxc: &str) -> super::PrivateMediaEntry {
    super::PrivateMediaEntry {
        source: matrix_sdk::ruma::events::room::MediaSource::Plain(
            matrix_sdk::ruma::OwnedMxcUri::from(mxc),
        ),
        thumbnail_source: None,
        mimetype: Some("image/png".to_owned()),
        size: 42,
        width: Some(640),
        height: Some(480),
        thumbnail_mimetype: None,
        thumbnail_width: None,
        thumbnail_height: None,
    }
}

#[tokio::test]
async fn one_reply_quote_thumbnail_fetch_is_shared_by_every_reply_to_the_picture() {
    let mut tasks = std::collections::HashMap::new();
    let picture = "$picture:example.invalid";

    assert!(!super::reply_quote_thumbnail_fetch_is_pending(
        &tasks, picture
    ));
    // The first reply starts the fetch; the second reply to the same picture
    // sees the worker in the task map and coalesces into it.
    tasks.insert(picture.to_owned(), (0, super::executor::spawn(async {})));
    assert!(super::reply_quote_thumbnail_fetch_is_pending(
        &tasks, picture
    ));

    tasks.remove(picture);
    assert!(!super::reply_quote_thumbnail_fetch_is_pending(
        &tasks, picture
    ));
}

/// PR #2563 audit: a completion already queued when a `Cancel`, `Release` or
/// invalidation removed its worker (or a later worker replaced it) is stale,
/// so it publishes nothing and holds no pin.
#[tokio::test]
async fn a_reply_quote_completion_after_its_worker_was_removed_is_stale() {
    let mut tasks = std::collections::HashMap::new();
    let picture = "$picture:example.invalid";

    tasks.insert(picture.to_owned(), (0, super::executor::spawn(async {})));
    assert!(super::reply_quote_thumbnail_completion_is_current(
        &tasks, picture, 0
    ));

    // `Cancel` / `Release` removed and aborted worker 0 before its queued
    // completion ran.
    tasks.remove(picture);
    assert!(!super::reply_quote_thumbnail_completion_is_current(
        &tasks, picture, 0
    ));

    // A later demand started worker 1: worker 0's completion still never
    // answers for it, and worker 1's does.
    tasks.insert(picture.to_owned(), (1, super::executor::spawn(async {})));
    assert!(!super::reply_quote_thumbnail_completion_is_current(
        &tasks, picture, 0
    ));
    assert!(super::reply_quote_thumbnail_completion_is_current(
        &tasks, picture, 1
    ));
}

#[test]
fn a_resident_or_off_window_original_resolves_to_its_private_source() {
    use koushi_state::{ReplyQuote, ReplyQuoteState};

    let resident = "$resident:example.invalid";
    let off_window = "$off-window:example.invalid";
    let mut media_sources = std::collections::HashMap::new();
    media_sources.insert(
        resident.to_owned(),
        quote_media_entry("mxc://test/resident"),
    );

    let mut hydration = super::super::reply_quote_hydration::ReplyQuoteHydration::default();
    let quote = ReplyQuote {
        event_id: off_window.to_owned(),
        sender: Some("@alice:example.invalid".to_owned()),
        sender_label: None,
        body_preview: None,
        formatted: None,
        mentioned_user_ids: Vec::new(),
        media: Some(koushi_state::ReplyQuoteMedia {
            kind: koushi_state::ReplyQuoteMediaKind::Image,
            animated: false,
            width: Some(640),
            height: Some(480),
            has_thumbnail_source: false,
            source_revision: 0,
        }),
        permalink: None,
        can_open: false,
        state: ReplyQuoteState::Ready,
    };
    hydration.learn_with_media(quote, Some(quote_media_entry("mxc://test/off-window")));

    for (event_id, expected) in [
        (resident, "mxc://test/resident"),
        (off_window, "mxc://test/off-window"),
    ] {
        let entry = super::reply_quote_media_source(&media_sources, &hydration, event_id)
            .expect("private source");
        let matrix_sdk::ruma::events::room::MediaSource::Plain(uri) = entry.source else {
            panic!("expected a plain media source");
        };
        assert_eq!(uri.as_str(), expected);
    }
    assert!(
        super::reply_quote_media_source(&media_sources, &hydration, "$missing:example.invalid")
            .is_none()
    );
}

#[tokio::test]
async fn an_already_cached_full_file_answers_the_quote_thumbnail_without_a_fetch() {
    use koushi_protocol::command::MediaDownloadSelection;

    let data_dir = tempfile::tempdir().expect("data dir");
    let entry = quote_media_entry("mxc://test/cached");
    let room_id = "!room:example.invalid";
    let event_id = "$cached:example.invalid";
    let room_hash = super::sanitize_matrix_id_for_path(room_id);
    let event_hash = super::sanitize_matrix_id_for_path(event_id);
    let (source_ref, path) = super::managed_media_download_entry(
        data_dir.path(),
        &room_hash,
        &event_hash,
        &MediaDownloadSelection::File,
    )
    .expect("cache entry");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("cache dir");
    std::fs::write(&path, b"binaryjpegfullimagedata").expect("cache file");

    let ready =
        super::reply_quote_thumbnail_from_cached_file(&entry, data_dir.path(), room_id, event_id)
            .await
            .expect("cached full file");

    assert_eq!(ready.source_ref, source_ref);
    assert!(!ready.source_ref.contains("480x360"));
    assert_eq!(ready.byte_count, b"binaryjpegfullimagedata".len() as u64);
    assert_eq!(ready.width, Some(640));
    assert_eq!(ready.height, Some(480));
}

/// #1874: the quote renders a preview up to 240x160 CSS px, so the fetch is
/// 2x that box for HiDPI screens; a smaller fetch would be upscaled and blurry.
#[tokio::test]
async fn a_reply_quote_thumbnail_downloads_at_the_hidpi_preview_size() {
    use koushi_protocol::command::MediaDownloadSelection;
    use matrix_sdk::ruma::api::client::media::get_content_thumbnail::v3::Method;
    use matrix_sdk::test_utils::mocks::MatrixMockServer;

    assert_eq!(
        super::REPLY_QUOTE_PREVIEW_SELECTION,
        MediaDownloadSelection::Thumbnail {
            width: 480,
            height: 360,
        }
    );

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    server
        .mock_authed_media_thumbnail(Method::Scale, 480, 360, false)
        .ok()
        .mount()
        .await;
    let session = std::sync::Arc::new(koushi_sdk::MatrixClientSession::from_client_for_testing(
        client.clone(),
        koushi_state::SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().expect("user id").to_string(),
            device_id: client.device_id().expect("device id").to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let data_dir = tempfile::tempdir().expect("data dir");

    let ready = download_cached(
        &session,
        data_dir.path(),
        &super::REPLY_QUOTE_PREVIEW_SELECTION,
    )
    .await;

    assert_eq!(
        ready.source_ref,
        super::media_download_thumbnail_ref(
            &super::sanitize_matrix_id_for_path("!room:example.invalid"),
            &super::sanitize_matrix_id_for_path("$media:example.invalid"),
            480,
            360,
        )
        .expect("thumbnail ref")
    );
    assert_eq!(
        std::fs::read(&ready.path).expect("thumbnail bytes"),
        b"binaryjpegthumbnaildata"
    );
}

/// #1874: an edit that swaps the quoted image must clear the preview-size
/// cache entry, or the old picture would keep answering the new source.
#[tokio::test]
async fn an_edit_swapping_the_image_removes_the_cached_preview() {
    use koushi_protocol::command::MediaDownloadSelection;

    let data_dir = tempfile::tempdir().expect("data dir");
    let room_id = "!room:example.invalid";
    let event_id = "$edited:example.invalid";
    let room_hash = super::sanitize_matrix_id_for_path(room_id);
    let event_hash = super::sanitize_matrix_id_for_path(event_id);
    let mut cached = Vec::new();
    for selection in [
        MediaDownloadSelection::File,
        super::REPLY_QUOTE_PREVIEW_SELECTION,
    ] {
        let (_, path) = super::managed_media_download_entry(
            data_dir.path(),
            &room_hash,
            &event_hash,
            &selection,
        )
        .expect("cache entry");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("cache dir");
        std::fs::write(&path, b"old image").expect("cache file");
        cached.push(path);
    }

    super::remove_reply_quote_cached_media(data_dir.path(), room_id, event_id).await;

    for path in cached {
        assert!(!path.exists(), "{} must be removed", path.display());
    }
}

#[test]
fn an_encrypted_thumbnail_request_keeps_the_encrypted_source_for_the_decrypt_path() {
    use koushi_protocol::command::MediaDownloadSelection;
    use matrix_sdk::ruma::events::room::{EncryptedFile, MediaSource};

    let file: EncryptedFile = serde_json::from_value(serde_json::json!({
        "url": "mxc://test/encrypted",
        "key": {
            "kty": "oct",
            "key_ops": ["encrypt", "decrypt"],
            "alg": "A256CTR",
            "k": "b50ACIv6LMn9AfMCFD1POJI_UAFWIclxAN1kWrEO2X8",
            "ext": true
        },
        "iv": "AK1wyzigZtQAAAABAAAAKK",
        "hashes": { "sha256": "/NogKqW5bz/m8xHgFiH5haFGjCNVmUIPLzfvOhHdrxY" },
        "v": "v2"
    }))
    .expect("encrypted file");
    let entry = super::PrivateMediaEntry {
        source: MediaSource::Encrypted(Box::new(file)),
        thumbnail_source: None,
        mimetype: Some("image/png".to_owned()),
        size: 42,
        width: None,
        height: None,
        thumbnail_mimetype: None,
        thumbnail_width: None,
        thumbnail_height: None,
    };
    let request = super::media_request_for_download(
        &entry,
        &MediaDownloadSelection::Thumbnail {
            width: 96,
            height: 96,
        },
    )
    .expect("supported request");

    assert!(matches!(request.source, MediaSource::Encrypted(_)));
    assert!(matches!(
        request.format,
        matrix_sdk::media::MediaFormat::Thumbnail(_)
    ));
}

#[test]
fn a_thumbnail_selection_reports_the_thumbnail_metadata_not_the_video_file_metadata() {
    use koushi_protocol::command::MediaDownloadSelection;

    let mut entry = quote_media_entry("mxc://test/video");
    entry.mimetype = Some("video/mp4".to_owned());
    entry.width = Some(1280);
    entry.height = Some(720);
    entry.thumbnail_source = Some(matrix_sdk::ruma::events::room::MediaSource::Plain(
        matrix_sdk::ruma::OwnedMxcUri::from("mxc://test/thumb"),
    ));
    entry.thumbnail_mimetype = Some("image/jpeg".to_owned());
    entry.thumbnail_width = Some(320);
    entry.thumbnail_height = Some(180);

    assert_eq!(
        super::media_download_selection_metadata(
            &entry,
            &MediaDownloadSelection::Thumbnail {
                width: 96,
                height: 96,
            },
        ),
        (Some("image/jpeg".to_owned()), Some(320), Some(180))
    );
    assert_eq!(
        super::media_download_selection_metadata(&entry, &MediaDownloadSelection::File),
        (Some("video/mp4".to_owned()), Some(1280), Some(720))
    );
}

#[tokio::test]
async fn a_cached_video_original_is_not_reused_as_a_quote_thumbnail() {
    use koushi_protocol::command::MediaDownloadSelection;

    let data_dir = tempfile::tempdir().expect("data dir");
    let mut entry = quote_media_entry("mxc://test/video-cached");
    entry.mimetype = Some("video/mp4".to_owned());
    let room_id = "!room:example.invalid";
    let event_id = "$video-cached:example.invalid";
    let room_hash = super::sanitize_matrix_id_for_path(room_id);
    let event_hash = super::sanitize_matrix_id_for_path(event_id);
    let (_, path) = super::managed_media_download_entry(
        data_dir.path(),
        &room_hash,
        &event_hash,
        &MediaDownloadSelection::File,
    )
    .expect("cache entry");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("cache dir");
    std::fs::write(&path, b"mp4bytes").expect("cache file");

    assert!(
        super::reply_quote_thumbnail_from_cached_file(&entry, data_dir.path(), room_id, event_id,)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn a_cached_animated_image_is_not_reused_as_a_static_quote_thumbnail() {
    use koushi_protocol::command::MediaDownloadSelection;

    let data_dir = tempfile::tempdir().expect("data dir");
    let mut entry = quote_media_entry("mxc://test/animated-cached");
    entry.mimetype = Some("image/gif".to_owned());
    let room_id = "!room:example.invalid";
    let event_id = "$animated-cached:example.invalid";
    let room_hash = super::sanitize_matrix_id_for_path(room_id);
    let event_hash = super::sanitize_matrix_id_for_path(event_id);
    let (_, path) = super::managed_media_download_entry(
        data_dir.path(),
        &room_hash,
        &event_hash,
        &MediaDownloadSelection::File,
    )
    .expect("cache entry");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("cache dir");
    std::fs::write(&path, b"GIF89a").expect("cache file");

    assert!(
        super::reply_quote_thumbnail_from_cached_file(&entry, data_dir.path(), room_id, event_id,)
            .await
            .is_none()
    );
}

/// #2505: `TimelineActor::download_media_for` already persists attachments in
/// Koushi's managed `media-downloads/` cache. Passing `use_cache = true` to the
/// SDK duplicated every downloaded attachment through `rmp_serde` + encryption
/// + SQLite (measured ~4x peak MALLOC_LARGE/MALLOC_REALLOC amplification for a
/// 16 MiB video on macOS). The SDK media store must stay empty after a managed
/// timeline download.
#[tokio::test]
async fn timeline_media_download_does_not_duplicate_bytes_into_sdk_media_store() {
    use koushi_protocol::command::MediaDownloadSelection;
    use matrix_sdk::test_utils::mocks::MatrixMockServer;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    server.mock_authed_media_download().ok_image().mount().await;
    let session = std::sync::Arc::new(koushi_sdk::MatrixClientSession::from_client_for_testing(
        client.clone(),
        koushi_state::SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().expect("user id").to_string(),
            device_id: client.device_id().expect("device id").to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let data_dir = tempfile::tempdir().expect("data dir");
    let selection = MediaDownloadSelection::File;
    let entry = media_entry();
    let request = super::media_request_for_download(&entry, &selection).expect("supported request");

    let ready = download_cached(&session, data_dir.path(), &selection).await;
    assert_eq!(
        std::fs::read(&ready.path).expect("managed cache file"),
        b"binaryjpegfullimagedata",
        "managed disk cache must hold the downloaded attachment"
    );

    let sdk_cached = client
        .media_store()
        .lock()
        .await
        .expect("media store lock")
        .get_media_content(&request)
        .await
        .expect("media store query");
    assert!(
        sdk_cached.is_none(),
        "timeline media download must not duplicate bytes into the SDK media store"
    );
}

/// Review finding (p180.13) 2: a cache hit on an entry older than the residency
/// window is handed to a consumer; another download's pass under budget pressure
/// must not evict it before that consumer is done. Once the consumer releases
/// the handoff, the same entry is evictable again.
#[tokio::test]
async fn an_aged_cache_hit_is_not_evicted_while_its_consumer_holds_it() {
    use super::super::media_cache_budget::{
        MEDIA_DOWNLOAD_CACHE_MIN_RESIDENCY, evict_managed_media_download_cache,
    };
    use koushi_protocol::command::MediaDownloadSelection;
    use matrix_sdk::test_utils::mocks::MatrixMockServer;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    server.mock_authed_media_download().ok_image().mount().await;
    let session = std::sync::Arc::new(koushi_sdk::MatrixClientSession::from_client_for_testing(
        client.clone(),
        koushi_state::SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().expect("user id").to_string(),
            device_id: client.device_id().expect("device id").to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = data_dir.path().join("media-downloads");
    let selection = MediaDownloadSelection::File;
    let aged = |seconds: u64| {
        std::time::SystemTime::now()
            - MEDIA_DOWNLOAD_CACHE_MIN_RESIDENCY
            - std::time::Duration::from_secs(seconds)
    };

    // The first download publishes the entry; the consumer of that download
    // is done with it, and the entry then ages past the residency window — the
    // oldest entry in the directory.
    let first = download_cached(&session, data_dir.path(), &selection).await;
    let path = first.path.clone();
    drop(first);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .expect("entry")
        .set_modified(aged(3_600))
        .expect("age the entry");

    // A later request is a cache hit on that aged entry and is handed out.
    let hit = download_cached(&session, data_dir.path(), &selection).await;
    assert_eq!(hit.path, path, "the second request is a cache hit");

    // Budget pressure from other downloads: aged filler plus a fresh entry,
    // and a pass whose budget only leaves room for the fresh entry.
    let filler_dir = root.join("room-filler");
    std::fs::create_dir_all(&filler_dir).expect("filler dir");
    for index in 0..4_u64 {
        let file = std::fs::File::create(filler_dir.join(format!("{index}.bin"))).expect("filler");
        file.set_len(1024 * 1024).expect("filler length");
        file.set_modified(aged(60 + index)).expect("filler mtime");
    }
    let fresh = filler_dir.join("fresh.bin");
    std::fs::File::create(&fresh)
        .expect("fresh")
        .set_len(1024 * 1024)
        .expect("fresh length");
    evict_managed_media_download_cache(&root, 1024 * 1024, Some(&fresh)).expect("eviction");

    assert_eq!(
        std::fs::read(&hit.path).expect("the handed-out cache hit survives the pass"),
        b"binaryjpegfullimagedata"
    );

    // The consumer is done: the entry is an ordinary aged entry again.
    drop(hit);
    evict_managed_media_download_cache(&root, 1024 * 1024, Some(&fresh)).expect("eviction");
    assert!(
        !path.exists(),
        "an entry nobody holds is evictable again once it has aged"
    );
}

/// Display and explicit readers own independent holds on the same path.
#[test]
fn last_reader_releases_the_file_even_if_its_event_is_resident() {
    use super::super::media_cache_budget::{
        MEDIA_DOWNLOAD_CACHE_MIN_RESIDENCY, MediaCachePin, evict_managed_media_download_cache,
    };

    let data_dir = tempfile::tempdir().expect("data dir");
    let root = data_dir.path().join("media-downloads");
    let room = root.join("room-a");
    std::fs::create_dir_all(&room).expect("room dir");
    let held = room.join("held.bin");
    let file = std::fs::File::create(&held).expect("entry");
    file.set_len(1024 * 1024).expect("length");
    file.set_modified(
        std::time::SystemTime::now()
            - MEDIA_DOWNLOAD_CACHE_MIN_RESIDENCY
            - std::time::Duration::from_secs(60),
    )
    .expect("age");

    let display = MediaCachePin::acquire(&held);
    let player = MediaCachePin::acquire(&held);
    drop(display);
    let report = evict_managed_media_download_cache(&root, 0, None).expect("eviction");
    assert!(held.exists(), "a held entry is never the victim");
    assert_eq!(report.entries_protected, 1);

    drop(player);
    evict_managed_media_download_cache(&root, 0, None).expect("eviction");
    assert!(!held.exists(), "released and aged: evictable");
}

/// Review round 2 (media.rs:936): a reply-quote preview's pin follows the rows
/// that quote it. While a resident row quotes the event the preview is held;
/// once the last quoting row leaves the window the hold is released, so quote
/// churn over a long session does not grow the protected set.
#[test]
fn reply_quote_pins_are_released_with_the_rows_that_quote_them() {
    use super::super::media_cache_budget::{MediaCachePin, evict_managed_media_download_cache};

    let data_dir = tempfile::tempdir().expect("data dir");
    let root = data_dir.path().join("media-downloads");
    let room = root.join("room-a");
    std::fs::create_dir_all(&room).expect("room dir");
    let mut pins = super::MediaCachePins::default();
    let mut previews = Vec::new();
    for index in 0..3 {
        let preview = room.join(format!("quoted-{index}.bin"));
        let file = std::fs::File::create(&preview).expect("entry");
        file.set_len(64 * 1024).expect("length");
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
            .expect("age");
        pins.hold(
            &format!("$quoted-{index}:test"),
            MediaCachePin::acquire(&preview),
        );
        previews.push(preview);
    }

    let mut by_relation = timeline_item("$reply-0:test", Some("re"), "@a:test", false);
    by_relation.in_reply_to_event_id = Some("$quoted-0:test".to_owned());
    let mut by_quote = timeline_item("$reply-1:test", Some("re"), "@a:test", false);
    by_quote.reply_quote = Some(koushi_state::ReplyQuote {
        event_id: "$quoted-1:test".to_owned(),
        sender: None,
        sender_label: None,
        body_preview: None,
        formatted: None,
        mentioned_user_ids: Vec::new(),
        media: None,
        permalink: None,
        can_open: true,
        state: koushi_state::ReplyQuoteState::Ready,
    });
    let unrelated = timeline_item("$other:test", Some("hi"), "@a:test", false);

    pins.retain_quoted_by(&[by_relation.clone(), by_quote, unrelated.clone()]);
    assert!(
        pins.is_holding("$quoted-0:test"),
        "quoted by a reply relation"
    );
    assert!(
        pins.is_holding("$quoted-1:test"),
        "quoted by a projected quote"
    );
    assert!(
        !pins.is_holding("$quoted-2:test"),
        "no resident row quotes it"
    );
    evict_managed_media_download_cache(&root, 0, None).expect("eviction");
    assert!(previews[0].exists() && previews[1].exists());
    assert!(!previews[2].exists(), "a released preview is evictable");

    // The second quoting row scrolls out of the window.
    pins.retain_quoted_by(&[by_relation, unrelated]);
    assert!(pins.is_holding("$quoted-0:test"));
    assert!(!pins.is_holding("$quoted-1:test"));
    evict_managed_media_download_cache(&root, 0, None).expect("eviction");
    assert!(previews[0].exists());
    assert!(!previews[1].exists());

    pins.retain_quoted_by(&[]);
    assert!(!pins.is_holding("$quoted-0:test"));
}

// ----- #2545 stage 5: reply-quote release marks ----------------------------

fn quoting_row(event_id: &str, quoted: &str) -> koushi_protocol::event::TimelineItem {
    let mut item = timeline_item(event_id, Some("reply"), "@alice:example.invalid", false);
    item.in_reply_to_event_id = Some(quoted.to_owned());
    item
}

/// Gap 2 of the stage-4 audit: a release that finds a retiring job's ticket
/// still waiting (no `Cancel` reached it, as for a job that cannot be
/// cancelled) records the release, and the worker's completion is dropped
/// instead of publishing a ready state and a pin nobody owns.
#[test]
fn a_release_while_a_worker_runs_drops_its_completion_without_a_cancel() {
    use super::{ReplyQuoteReleaseAction, ReplyQuoteReleaseMarks};
    let mut marks = ReplyQuoteReleaseMarks::default();
    let mut interim = std::collections::HashSet::new();
    let resident = vec![quoting_row("$reply", "$img")];
    assert_eq!(
        marks.on_release("$img", true, &resident, &mut interim),
        ReplyQuoteReleaseAction::AwaitWorker
    );
    assert!(marks.take_released_completion("$img"));
    // Taken once: a second completion (or a cancel after it) finds nothing.
    assert!(!marks.take_released_completion("$img"));
    assert_eq!(marks.len(), 0);
}

#[test]
fn a_new_demand_after_the_release_keeps_the_running_workers_output() {
    use super::{ReplyQuoteReleaseAction, ReplyQuoteReleaseMarks};
    let mut marks = ReplyQuoteReleaseMarks::default();
    let mut interim = std::collections::HashSet::new();
    let resident = vec![quoting_row("$reply", "$img")];
    // A ledger `Start` after the release.
    marks.on_release("$img", true, &resident, &mut interim);
    marks.on_demand("$img");
    assert!(!marks.take_released_completion("$img"));
    // An interim consumer's request after the release.
    marks.on_release("$img", true, &resident, &mut interim);
    interim.insert("$img".to_owned());
    marks.on_demand("$img");
    assert!(!marks.take_released_completion("$img"));
    // An interim consumer already waiting for the worker: the release
    // consumes its registration and keeps the output only while a resident
    // row still quotes the event.
    assert_eq!(
        marks.on_release("$img", true, &resident, &mut interim),
        ReplyQuoteReleaseAction::AwaitWorker
    );
    assert!(interim.is_empty(), "the registration is consumed");
    assert!(marks.is_kept_for_interim("$img"));
    assert!(!marks.take_released_completion("$img"));
    assert!(!marks.take_completion_to_drop("$img", &resident, &interim));
    assert!(marks.is_kept_for_interim("$img"), "swept with its rows");
    marks.sweep_kept_for_interim::<()>(&[], &interim, &Default::default());
    assert_eq!(marks.len(), 0);
    // An invalidation forgets the mark with the worker it aborted.
    marks.on_release("$img", true, &resident, &mut interim);
    assert!(marks.forget("$img"));
    assert!(!marks.take_released_completion("$img"));
    assert_eq!(marks.len(), 0);
}

/// Gap 1 of the stage-4 audit: the release that consumes an interim
/// registration keeps the quote's state for that consumer while a resident row
/// still quotes it, and the kept state leaves with the last resident row
/// quoting the event, unless the consumer registered again or the ledger
/// demands it again. If no resident row quotes the event when `Release`
/// arrives, it clears immediately without leaving a `kept_for_interim` mark.
#[test]
fn a_quote_kept_for_an_interim_consumer_leaves_with_its_last_quoting_row() {
    use super::{ReplyQuoteReleaseAction, ReplyQuoteReleaseMarks};
    let no_jobs: std::collections::HashMap<String, ()> = Default::default();
    let resident = vec![quoting_row("$reply", "$img")];
    let mut marks = ReplyQuoteReleaseMarks::default();
    let mut interim = std::collections::HashSet::from(["$img".to_owned()]);
    assert_eq!(
        marks.on_release("$img", false, &resident, &mut interim),
        ReplyQuoteReleaseAction::KeepForInterim
    );
    assert!(interim.is_empty(), "the registration is consumed");
    // A resident row still quotes it: kept.
    assert!(
        marks
            .sweep_kept_for_interim(&resident, &interim, &no_jobs)
            .is_empty()
    );
    // The row left the window: released, once.
    assert_eq!(
        marks.sweep_kept_for_interim(&[], &interim, &no_jobs),
        vec!["$img".to_owned()]
    );
    assert!(
        marks
            .sweep_kept_for_interim(&[], &interim, &no_jobs)
            .is_empty()
    );
    assert_eq!(marks.len(), 0);

    // If no resident row quotes the event when `Release` arrives, the interim
    // registration is consumed and the quote clears immediately (no mark left).
    interim.insert("$img".to_owned());
    assert_eq!(
        marks.on_release("$img", false, &[], &mut interim),
        ReplyQuoteReleaseAction::Clear
    );
    assert!(interim.is_empty(), "the registration is consumed");
    assert!(!marks.is_kept_for_interim("$img"));
    assert_eq!(marks.len(), 0);

    // Same with a waiting job and no resident quoting row: records
    // `released_while_running` (not `kept_for_interim`) so the completion drops.
    interim.insert("$img".to_owned());
    assert_eq!(
        marks.on_release("$img", true, &[], &mut interim),
        ReplyQuoteReleaseAction::AwaitWorker
    );
    assert!(interim.is_empty(), "the registration is consumed");
    assert!(!marks.is_kept_for_interim("$img"));
    assert!(marks.is_released_while_running("$img"));
    assert!(marks.take_completion_to_drop("$img", &resident, &interim));
    assert_eq!(marks.len(), 0);

    // A consumer that registered again keeps it past its rows.
    interim.insert("$img".to_owned());
    marks.on_release("$img", false, &resident, &mut interim);
    interim.insert("$img".to_owned());
    assert!(
        marks
            .sweep_kept_for_interim(&[], &interim, &no_jobs)
            .is_empty()
    );
    interim.clear();
    // A waiting display job keeps it too.
    let jobs = std::collections::HashMap::from([("$img".to_owned(), ())]);
    assert!(
        marks
            .sweep_kept_for_interim(&[], &interim, &jobs)
            .is_empty()
    );
    // A ledger start forgets the mark: the ledger's next release decides.
    marks.on_demand("$img");
    assert!(
        marks
            .sweep_kept_for_interim(&[], &interim, &no_jobs)
            .is_empty()
    );
    assert_eq!(
        marks.on_release("$img", false, &resident, &mut interim),
        ReplyQuoteReleaseAction::Clear
    );
    assert_eq!(marks.len(), 0);
}

/// Bounds: churning many distinct quotes through releases leaves no marks
/// once their rows and consumers are gone.
#[test]
fn release_marks_do_not_grow_with_quote_churn() {
    use super::ReplyQuoteReleaseMarks;
    let no_jobs: std::collections::HashMap<String, ()> = Default::default();
    let mut marks = ReplyQuoteReleaseMarks::default();
    let mut interim = std::collections::HashSet::new();
    for index in 0..10_000 {
        let quoted = format!("$img{index}");
        let resident = vec![quoting_row(&format!("$reply{index}"), &quoted)];
        interim.insert(quoted.clone());
        marks.on_release(&quoted, false, &resident, &mut interim);
        marks.sweep_kept_for_interim(&resident, &interim, &no_jobs);
        assert!(marks.len() <= 1, "index={index}");
    }
    marks.sweep_kept_for_interim(&[], &interim, &no_jobs);
    assert_eq!(marks.len(), 0);
    assert!(interim.is_empty());
}

/// Audit item 1 (stage 5): a release that finds both a waiting ticket of a
/// retiring job and an interim registration records the quote as kept for
/// the consumer and consumes the registration. Once the last quoting row has
/// left, the late completion is dropped and leaves no mark behind.
#[test]
fn a_release_with_a_waiting_ticket_and_an_interim_registration_drops_a_late_completion() {
    use super::{ReplyQuoteReleaseAction, ReplyQuoteReleaseMarks};
    let mut marks = ReplyQuoteReleaseMarks::default();
    let mut interim = std::collections::HashSet::from(["$img".to_owned()]);
    let resident = vec![quoting_row("$reply", "$img")];
    assert_eq!(
        marks.on_release("$img", true, &resident, &mut interim),
        ReplyQuoteReleaseAction::AwaitWorker
    );
    assert!(interim.is_empty(), "the registration is consumed");
    assert!(marks.is_kept_for_interim("$img"));
    assert!(!marks.is_released_while_running("$img"));
    // The batch that evicts the last quoting row runs while the worker still
    // waits: the sweep keeps the quote for the running job.
    let jobs = std::collections::HashMap::from([("$img".to_owned(), ())]);
    assert!(
        marks
            .sweep_kept_for_interim(&[], &interim, &jobs)
            .is_empty()
    );
    // The late completion finds nothing that needs the quote: dropped.
    assert!(marks.take_completion_to_drop("$img", &[], &interim));
    assert_eq!(marks.len(), 0);
    assert!(!marks.take_completion_to_drop("$img", &[], &interim));
}

/// Regression (#2567): a resident original media row is a consumer for both
/// kept-quote cleanup (`sweep_kept_for_interim`, `take_completion_to_drop`,
/// `on_release`) and pin retention (`retain_for_consumers`).
#[test]
fn original_media_row_alone_preserves_kept_quote_and_pin() {
    use super::super::media_cache_budget::MediaCachePin;
    use super::{MediaCachePins, ReplyQuoteReleaseAction, ReplyQuoteReleaseMarks};

    let data_dir = tempfile::tempdir().expect("data dir");
    let preview = data_dir.path().join("quoted.bin");
    std::fs::write(&preview, b"png").expect("preview");

    let original_only = vec![timeline_media_item(
        "$img",
        "@alice:example.invalid",
        None,
        1,
        "photo.png",
        TimelineMediaKind::Image,
    )];
    let reply_and_original = vec![original_only[0].clone(), quoting_row("$reply", "$img")];
    let no_jobs: std::collections::HashMap<String, ()> = Default::default();

    let mut marks = ReplyQuoteReleaseMarks::default();
    let mut pins = MediaCachePins::default();
    pins.hold("$img", MediaCachePin::acquire(&preview));
    let mut interim = std::collections::HashSet::from(["$img".to_owned()]);

    // Release consumes interim registration while the reply row is resident.
    assert_eq!(
        marks.on_release("$img", false, &reply_and_original, &mut interim),
        ReplyQuoteReleaseAction::KeepForInterim
    );
    assert!(interim.is_empty());

    // Reply leaves; only the original media row remains (no interim, no jobs).
    assert!(
        marks
            .sweep_kept_for_interim(&original_only, &interim, &no_jobs)
            .is_empty()
    );
    assert!(marks.is_kept_for_interim("$img"));
    pins.retain_for_consumers(&original_only, &interim, &no_jobs);
    assert!(pins.is_holding("$img"));
    assert!(!marks.take_completion_to_drop("$img", &original_only, &interim));

    // Release arriving after the reply left still keeps while original stays.
    let mut marks_late_release = ReplyQuoteReleaseMarks::default();
    let mut interim_late = std::collections::HashSet::from(["$img".to_owned()]);
    assert_eq!(
        marks_late_release.on_release("$img", false, &original_only, &mut interim_late),
        ReplyQuoteReleaseAction::KeepForInterim
    );

    // Once the original media row is redacted (no media) or evicted, both clear.
    let redacted_original = vec![timeline_item("$img", None, "@alice:example.invalid", false)];
    assert_eq!(
        marks.sweep_kept_for_interim(&redacted_original, &interim, &no_jobs),
        vec!["$img".to_owned()]
    );
    pins.retain_for_consumers(&redacted_original, &interim, &no_jobs);
    assert!(!pins.is_holding("$img"));
    assert_eq!(marks.len(), 0);
}

/// Investigation row "Compatibility" (#2605): interim quote marks are kept
/// until an explicit post-diff sweep runs (`sweep_kept_for_interim`), and
/// only normal relay diff batches currently call that sweep; projection
/// recovery sweeps are #2567 territory and stay untouched by stage 0.
#[test]
fn repro_2605_interim_quote_mark_persists_until_an_explicit_sweep() {
    use super::{ReplyQuoteReleaseAction, ReplyQuoteReleaseMarks};
    let mut marks = ReplyQuoteReleaseMarks::default();
    let mut interim = std::collections::HashSet::from(["$img".to_owned()]);
    let resident = vec![quoting_row("$reply", "$img")];
    assert_eq!(
        marks.on_release("$img", false, &resident, &mut interim),
        ReplyQuoteReleaseAction::KeepForInterim
    );
    assert!(
        marks.is_kept_for_interim("$img"),
        "current behavior: the mark remains after Release"
    );
    let no_jobs: std::collections::HashMap<String, ()> = Default::default();
    // A recovery projection that replaces `navigation_items` without calling
    // this sweep leaves the mark; only the explicit sweep clears it.
    assert_eq!(
        marks.sweep_kept_for_interim(&[], &interim, &no_jobs),
        vec!["$img".to_owned()]
    );
    assert_eq!(marks.len(), 0);
}
