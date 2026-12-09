//! #2360: Audio and video uploads carry `info.size` matching what the SDK builds.
//!
//! `matrix-sdk`'s `Room::make_attachment_type` picks `m.audio` for `audio/*`
//! and `m.video` for `video/*`, then converts `AttachmentInfo` via
//! `AudioInfo::from` / `VideoInfo::from`, which drop metadata from any other
//! variant. `attachment_info_for_upload` must emit the matching variant so
//! `size` survives conversion.

use koushi_protocol::command::{UploadMediaKind, UploadMediaRequest};
use matrix_sdk::ruma::events::room::ImageInfo;
use matrix_sdk::ruma::events::room::message::{AudioInfo, FileInfo, VideoInfo};
use matrix_sdk::ruma::uint;

use super::attachment_info_for_upload;

fn file_upload_request(filename: &str, mime_type: &str, byte_len: usize) -> UploadMediaRequest {
    UploadMediaRequest {
        filename: filename.to_owned(),
        mime_type: mime_type.to_owned(),
        bytes: vec![0xAB; byte_len],
        kind: UploadMediaKind::File,
        compression: None,
        thumbnail: None,
        caption: None,
    }
}

#[test]
fn video_upload_preserves_size_through_sdk_video_info() {
    for (filename, mime_type) in [
        ("clip-silent.mp4", "video/mp4"),
        ("clip.webm", "video/webm"),
        ("clip.m4v", "video/x-m4v"),
        ("clip.mov", "video/quicktime"),
        ("clip-params.mp4", "VIDEO/MP4; codecs=\"avc1.42E01E\""),
    ] {
        let request = file_upload_request(filename, mime_type, 123_456);
        let info = VideoInfo::from(attachment_info_for_upload(&request));

        assert_eq!(
            info.size,
            Some(uint!(123_456)),
            "SDK VideoInfo must keep upload byte length for {mime_type}"
        );
        assert_eq!(info.duration, None);
        assert_eq!(info.width, None);
        assert_eq!(info.height, None);
    }
}

#[test]
fn audio_upload_preserves_size_through_sdk_audio_info() {
    for (filename, mime_type) in [
        ("tone.ogg", "audio/ogg"),
        ("tone.wav", "audio/wav"),
        ("tone-vnd.wav", "audio/vnd.wave"),
        ("tone-x.wav", "audio/x-wav"),
        ("track.mp3", "audio/mpeg"),
        ("track.m4a", "audio/mp4"),
        ("track-x.m4a", "audio/x-m4a"),
        ("track.aac", "audio/aac"),
        ("track.flac", "audio/flac"),
        ("track.opus", "audio/opus"),
        ("voice.ogg", "AUDIO/OGG; codecs=opus"),
    ] {
        let request = file_upload_request(filename, mime_type, 441_078);
        let info = AudioInfo::from(attachment_info_for_upload(&request));

        assert_eq!(
            info.size,
            Some(uint!(441_078)),
            "SDK AudioInfo must keep upload byte length for {mime_type}"
        );
        assert_eq!(info.duration, None);
    }
}

#[test]
fn generic_file_upload_preserves_size_through_sdk_file_info() {
    for (filename, mime_type) in [
        ("report.pdf", "application/pdf"),
        ("blob.bin", "application/octet-stream"),
        ("notes.txt", "text/plain"),
        ("malformed", "audio/"),
    ] {
        let request = file_upload_request(filename, mime_type, 2_048);
        let info = FileInfo::from(attachment_info_for_upload(&request));

        assert_eq!(
            info.size,
            Some(uint!(2_048)),
            "SDK FileInfo must keep upload byte length for {mime_type}"
        );
    }
}

#[test]
fn image_upload_preserves_size_and_dimensions_through_sdk_image_info() {
    let request = UploadMediaRequest {
        filename: "photo.png".to_owned(),
        mime_type: "image/png".to_owned(),
        bytes: vec![0xCD; 1_755],
        kind: UploadMediaKind::Image {
            width: Some(640),
            height: Some(480),
        },
        compression: None,
        thumbnail: None,
        caption: None,
    };

    let info = ImageInfo::from(attachment_info_for_upload(&request));

    assert_eq!(info.size, Some(uint!(1_755)));
    assert_eq!(info.width, Some(uint!(640)));
    assert_eq!(info.height, Some(uint!(480)));
}
