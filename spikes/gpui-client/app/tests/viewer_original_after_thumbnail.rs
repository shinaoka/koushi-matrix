//! A headless regression check for the GPUI image viewer: after a timeline
//! thumbnail is warm in the media cache, the viewer must consume the original
//! image for the same event, not the thumbnail.

extern crate gpui_kit as gpui;

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext, component::Root};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    protocol::AccountKey,
    state::{
        AppState, TimelineMediaGalleryItem, TimelineMediaGalleryMedia, TimelineMediaGallerySource,
        TimelineMediaKind,
    },
};
use koushi_gpui_client::{
    image_viewer::{Picture, Viewer},
    media::{MediaCache, MediaState, Variant},
    store::Store,
};

const ROOM: &str = "!room:example.invalid";
const EVENT: &str = "$e0";

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in bytes {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in bytes {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + data.len());
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut checked = Vec::with_capacity(4 + data.len());
    checked.extend_from_slice(kind);
    checked.extend_from_slice(data);
    out.extend_from_slice(&crc32(&checked).to_be_bytes());
    out
}

/// A valid RGB PNG filled with one colour, encoded with uncompressed deflate
/// so the test needs no image encoder of its own.
fn solid_png(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
    let stride = 1 + width as usize * 3;
    let mut raw = vec![0u8; height as usize * stride];
    for row in raw.chunks_exact_mut(stride) {
        for pixel in row[1..].as_chunks_mut::<3>().0 {
            pixel.copy_from_slice(&rgb);
        }
    }
    assert!(raw.len() <= u16::MAX as usize);
    let len = raw.len() as u16;
    let mut zlib = vec![0x78, 0x01, 0x01];
    zlib.extend_from_slice(&len.to_le_bytes());
    zlib.extend_from_slice(&(!len).to_le_bytes());
    zlib.extend_from_slice(&raw);
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);

    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend(chunk(b"IHDR", &ihdr));
    png.extend(chunk(b"IDAT", &zlib));
    png.extend(chunk(b"IEND", &[]));
    png
}

fn item() -> TimelineMediaGalleryItem {
    TimelineMediaGalleryItem {
        event_id: EVENT.into(),
        room_id: ROOM.into(),
        sender: None,
        sender_label: None,
        timestamp_ms: 1000,
        media: TimelineMediaGalleryMedia {
            kind: TimelineMediaKind::Image,
            filename: "picture.png".into(),
            source: TimelineMediaGallerySource {
                mxc_uri: "mxc://example.invalid/0".into(),
                encrypted: false,
                encryption_version: None,
            },
            mimetype: None,
            size: None,
            width: Some(8),
            height: Some(8),
            thumbnail: None,
        },
    }
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..3 {
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        vcx.run_until_parked();
    }
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[gpui_kit::test]
fn the_viewer_consumes_the_original_after_a_thumbnail_is_warm(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "koushi-gpui-viewer-original-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let _cleanup = TempDir(dir.clone());

    // Two clearly different synthetic images: a tiny red thumbnail and a
    // larger blue original.
    let thumb_bytes = solid_png(2, 2, [255, 0, 0]);
    let original_bytes = solid_png(8, 8, [0, 0, 255]);
    assert_ne!(thumb_bytes, original_bytes);
    let thumb_path = dir.join("thumbnail.png");
    let original_path = dir.join("original.png");
    std::fs::write(&thumb_path, &thumb_bytes).unwrap();
    std::fs::write(&original_path, &original_bytes).unwrap();

    let (bridge, rx) = Bridge::start(dir.join("bridge")).unwrap();
    drop(rx);
    let (tx, rx) = futures::channel::mpsc::unbounded();
    let mut state = AppState::default();
    state.timeline.room_id = Some(ROOM.into());
    state.timeline.media_gallery = vec![item()];
    tx.unbounded_send(BridgeMsg::State(Arc::new(state)))
        .unwrap();
    let store = cx.new(|cx| Store::new(bridge, rx, cx));

    let (mut viewer_out, mut media_out) = (None, None);
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let media = cx.new(|_| MediaCache::new(store.clone()));
        // Warm the thumbnail variant of the timeline image before the viewer
        // asks for anything.
        media.update(cx, |media, cx| {
            media.answer(
                EVENT,
                Variant::Thumbnail,
                MediaState::Ready(thumb_path.clone()),
                cx,
            );
        });
        let picture = Picture {
            event_id: EVENT.into(),
            filename: "picture.png".into(),
            size: None,
            dimensions: Some((8, 8)),
            encrypted: false,
        };
        let view = cx.new(|cx| {
            Viewer::new(
                store.clone(),
                media.clone(),
                ROOM.into(),
                Some(AccountKey("@me:example.invalid".into())),
                picture,
                cx,
            )
        });
        window.focus(&gpui_kit::Focusable::focus_handle(&view, cx), cx);
        media_out = Some(media);
        viewer_out = Some(view.clone());
        Root::new(view, window, cx)
    });
    let viewer: Entity<Viewer> = viewer_out.unwrap();
    let media: Entity<MediaCache> = media_out.unwrap();
    settle(vcx);

    let shown: Option<PathBuf> = vcx.read(|cx| viewer.read(cx).showing().1.map(Path::to_path_buf));
    assert_eq!(
        shown, None,
        "the viewer must not fall back to the warm thumbnail while the original is loading"
    );

    // Wait for the signed-out fetch the viewer started for the original to
    // finish, so its failure cannot land after the answer below and clobber
    // it. Seeing the retry control proves both that the task exited and that
    // the viewer asked for Variant::Original.
    let start = std::time::Instant::now();
    while vcx.debug_bounds("viewer-retry").is_none() {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "the signed-out fetch of the original never finished"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        settle(vcx);
    }

    // Core answers the original variant for the same event while the
    // thumbnail entry stays warm.
    vcx.update(|_, cx| {
        media.update(cx, |media, cx| {
            media.answer(
                EVENT,
                Variant::Original,
                MediaState::Ready(original_path.clone()),
                cx,
            );
        });
    });
    settle(vcx);

    let shown: Option<PathBuf> = vcx.read(|cx| viewer.read(cx).showing().1.map(Path::to_path_buf));
    assert_eq!(
        shown.as_deref(),
        Some(original_path.as_path()),
        "the viewer must show the original path, not the warm thumbnail"
    );
    let consumed = std::fs::read(shown.unwrap()).unwrap();
    assert_eq!(consumed, original_bytes);
    assert_ne!(consumed, thumb_bytes);
    assert!(
        vcx.debug_bounds("viewer-image").is_some(),
        "the viewer must draw the original image once it is ready"
    );
}
