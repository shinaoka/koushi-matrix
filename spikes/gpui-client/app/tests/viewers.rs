//! The image/PDF viewers and the date question, without a server.

use gpui_kit::{
    AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext, component::Root,
    test::TestWindowExt as _,
};
use koushi_gpui_bridge::Bridge;
use koushi_gpui_bridge::{
    BridgeMsg,
    protocol::AccountKey,
    state::{
        AppState, MediaGalleryPagination, TimelineMediaGalleryItem, TimelineMediaGalleryMedia,
        TimelineMediaGallerySource, TimelineMediaKind,
    },
};
use koushi_gpui_client::{
    date_jump::DateJump,
    image_viewer::{Paging, Picture, Viewer},
    media::{MediaCache, MediaState, Variant},
    pdf::Document,
    pdf_viewer::PdfViewer,
    store::Store,
};

/// `count` empty pages, 600 points wide.
fn pages(count: usize) -> Vec<u8> {
    let kids: String = (0..count).map(|n| format!("{} 0 R ", n + 3)).collect();
    let mut objects = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
        format!("<</Type/Pages/Kids[{kids}]/Count {count}>>"),
    ];
    objects
        .extend((0..count).map(|_| "<</Type/Page/Parent 2 0 R/MediaBox[0 0 600 800]>>".to_owned()));
    let mut file = b"%PDF-1.7\n".to_vec();
    let mut table = String::new();
    for (ix, object) in objects.iter().enumerate() {
        table.push_str(&format!("{:010} 00000 n \n", file.len()));
        file.extend(format!("{} 0 obj\n{object}\nendobj\n", ix + 1).bytes());
    }
    let (at, size) = (file.len(), objects.len() + 1);
    file.extend(
        format!(
            "xref\n0 {size}\n0000000000 65535 f \n{table}trailer<</Size {size}/Root 1 0 R>>\n\
             startxref\n{at}\n%%EOF"
        )
        .bytes(),
    );
    file
}

fn store(cx: &mut TestAppContext, tag: &str) -> Entity<Store> {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-{tag}-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    cx.new(|cx| Store::new(bridge, futures::stream::pending(), cx))
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..3 {
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        vcx.run_until_parked();
    }
}

#[gpui_kit::test]
fn a_pdf_is_paged_with_the_buttons_and_the_keyboard(cx: &mut TestAppContext) {
    let store = store(cx, "pdf-viewer");
    let document = Document::parse(pages(3)).unwrap();
    let mut viewer = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let media = cx.new(|_| MediaCache::new(store));
        let view = cx.new(|cx| PdfViewer::showing(document, media, cx));
        window.focus(&view.focus_handle(cx), cx);
        viewer = Some(view.clone());
        Root::new(view, window, cx)
    });
    let viewer = viewer.unwrap();
    settle(vcx);
    let shown = |vcx: &mut VisualTestContext| vcx.read(|cx| viewer.read(cx).shown());
    assert_eq!(shown(vcx), Some((0, true)));

    vcx.update(|window, cx| window.click("pdf-next", cx));
    settle(vcx);
    assert_eq!(shown(vcx), Some((1, true)));
    // Past the end stays at the end.
    for _ in 0..3 {
        vcx.update(|window, cx| window.press("right", cx));
        settle(vcx);
    }
    assert_eq!(shown(vcx), Some((2, true)));
    vcx.update(|window, cx| window.press("left", cx));
    settle(vcx);
    assert_eq!(shown(vcx), Some((1, true)));

    // A zoomed page keeps its place and is drawn anew.
    let width = |vcx: &mut VisualTestContext| {
        vcx.debug_bounds("pdf-page")
            .expect("a page is shown")
            .size
            .width
    };
    let fitted = width(vcx);
    vcx.update(|window, cx| window.click("pdf-zoom-in", cx));
    settle(vcx);
    assert!(width(vcx) > fitted);
    assert_eq!(shown(vcx), Some((1, true)));
    vcx.update(|window, cx| window.click("pdf-fit", cx));
    settle(vcx);
    assert_eq!(width(vcx), fitted);
}

#[gpui_kit::test]
fn a_chosen_date_is_a_time_on_this_computers_clock(cx: &mut TestAppContext) {
    let store = store(cx, "date-jump");
    let mut jump = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| DateJump::new(store, "!room:example.invalid".into(), window, cx));
        jump = Some(view.clone());
        Root::new(view, window, cx)
    });
    let jump = jump.unwrap();
    settle(vcx);
    // It starts at this moment, cut to the minute or not.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let at = vcx.read(|cx| jump.read(cx).timestamp_ms(cx)).unwrap();
    assert!(now.abs_diff(at) < 5 * 60_000, "{at} is not {now}");

    let chosen = jiff::civil::date(2026, 3, 4).at(5, 6, 0, 0);
    vcx.update(|window, cx| {
        let picker = jump.read(cx).picker().clone();
        picker.update(cx, |picker, cx| picker.set_date_time(chosen, window, cx));
    });
    let at = vcx.read(|cx| jump.read(cx).timestamp_ms(cx)).unwrap();
    let there = jiff::Timestamp::from_millisecond(at as i64)
        .unwrap()
        .to_zoned_datetime(jiff::tz::TimeZone::system());
    assert_eq!(there.datetime(), chosen);
}

const ROOM: &str = "!room:example.invalid";

fn item(n: usize, kind: TimelineMediaKind) -> TimelineMediaGalleryItem {
    TimelineMediaGalleryItem {
        event_id: format!("$e{n}"),
        room_id: ROOM.into(),
        sender: None,
        sender_label: None,
        timestamp_ms: 1000 - n as u64,
        media: TimelineMediaGalleryMedia {
            kind,
            filename: format!("picture{n}.png"),
            source: TimelineMediaGallerySource {
                mxc_uri: format!("mxc://example.invalid/{n}"),
                encrypted: false,
                encryption_version: None,
            },
            mimetype: None,
            size: None,
            width: Some(800),
            height: Some(400),
            thumbnail: None,
        },
    }
}

/// A viewer over a gallery of pictures `$e0` (newest) to `$e{n-1}`, with a
/// video in between. Core's states are sent through the returned sender.
fn viewer<'a>(
    cx: &'a mut TestAppContext,
    count: usize,
    open: &str,
) -> (
    Entity<Viewer>,
    Entity<MediaCache>,
    &'a mut VisualTestContext,
    futures::channel::mpsc::UnboundedSender<BridgeMsg>,
) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    // Tests run side by side in one process.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "koushi-gpui-viewer-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let (tx, rx) = futures::channel::mpsc::unbounded();
    let mut state = AppState::default();
    state.timeline.room_id = Some(ROOM.into());
    state.timeline.media_gallery = (0..count)
        .map(|n| item(n, TimelineMediaKind::Image))
        .collect();
    tx.unbounded_send(BridgeMsg::State(std::sync::Arc::new(state)))
        .unwrap();
    let store = cx.new(|cx| Store::new(bridge, rx, cx));
    let (mut media_out, mut viewer_out) = (None, None);
    let opened = open.to_owned();
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let media = cx.new(|_| MediaCache::new(store.clone()));
        let picture = Picture {
            event_id: opened,
            filename: "opened.png".into(),
            size: None,
            dimensions: Some((800, 400)),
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
    (viewer_out.unwrap(), media_out.unwrap(), vcx, tx)
}

fn showing(vcx: &mut VisualTestContext, viewer: &Entity<Viewer>) -> String {
    vcx.read(|cx| viewer.read(cx).showing().0.to_owned())
}

#[gpui_kit::test]
fn the_viewer_moves_through_the_pictures_and_stops_at_both_ends(cx: &mut TestAppContext) {
    let (viewer, media, vcx, _tx) = viewer(cx, 3, "$e0");
    for n in 0..3 {
        vcx.update(|_, cx| {
            media.update(cx, |media, cx| {
                media.answer(
                    &format!("$e{n}"),
                    Variant::Original,
                    MediaState::Loading,
                    cx,
                )
            })
        });
    }
    settle(vcx);
    assert_eq!(showing(vcx, &viewer), "$e0");
    // Before the newest there is nothing.
    vcx.update(|window, cx| window.press("left", cx));
    settle(vcx);
    assert_eq!(showing(vcx, &viewer), "$e0");
    vcx.update(|window, cx| window.click("viewer-next", cx));
    settle(vcx);
    assert_eq!(showing(vcx, &viewer), "$e1");
    vcx.update(|window, cx| window.press("right", cx));
    vcx.update(|window, cx| window.press("right", cx));
    settle(vcx);
    assert_eq!(showing(vcx, &viewer), "$e2");
    vcx.update(|window, cx| window.press("home", cx));
    settle(vcx);
    assert_eq!(showing(vcx, &viewer), "$e0");
    vcx.update(|window, cx| window.press("end", cx));
    settle(vcx);
    assert_eq!(showing(vcx, &viewer), "$e2");
}

#[gpui_kit::test]
fn a_late_answer_for_a_picture_left_behind_does_not_replace_the_one_shown(cx: &mut TestAppContext) {
    let (viewer, media, vcx, _tx) = viewer(cx, 3, "$e0");
    let answer = |vcx: &mut VisualTestContext, id: &str, state: MediaState| {
        vcx.update(|_, cx| {
            media.update(cx, |media, cx| {
                media.answer(id, Variant::Original, state, cx)
            })
        });
    };
    answer(vcx, "$e0", MediaState::Loading);
    answer(vcx, "$e1", MediaState::Ready("/synthetic/one.png".into()));
    settle(vcx);
    vcx.update(|window, cx| window.press("right", cx));
    settle(vcx);
    assert_eq!(
        vcx.read(|cx| viewer.read(cx).showing().1.map(|p| p.to_path_buf())),
        Some("/synthetic/one.png".into())
    );
    // The answer for the first picture comes after the reader left it.
    answer(vcx, "$e0", MediaState::Ready("/synthetic/zero.png".into()));
    settle(vcx);
    let (id, path) = vcx.read(|cx| {
        let (id, path) = viewer.read(cx).showing();
        (id.to_owned(), path.map(|p| p.to_path_buf()))
    });
    assert_eq!(id, "$e1");
    assert_eq!(path, Some("/synthetic/one.png".into()));
}

#[gpui_kit::test]
fn older_media_are_asked_for_once_near_the_old_end(cx: &mut TestAppContext) {
    let (viewer, _media, vcx, tx) = viewer(cx, 6, "$e0");
    settle(vcx);
    // Far from the old end: nothing is asked.
    assert_eq!(vcx.read(|cx| viewer.read(cx).older_requests()), 0);
    for _ in 0..4 {
        vcx.update(|window, cx| window.press("right", cx));
    }
    settle(vcx);
    assert_eq!(showing(vcx, &viewer), "$e4");
    assert_eq!(vcx.read(|cx| viewer.read(cx).older_requests()), 1);
    // More state arrives and redraws; the standing request is not repeated.
    let mut state = AppState::default();
    state.timeline.room_id = Some(ROOM.into());
    state.timeline.media_gallery = (0..6).map(|n| item(n, TimelineMediaKind::Image)).collect();
    for _ in 0..3 {
        tx.unbounded_send(BridgeMsg::State(std::sync::Arc::new(state.clone())))
            .unwrap();
        settle(vcx);
    }
    assert_eq!(vcx.read(|cx| viewer.read(cx).older_requests()), 1);
}

#[core::prelude::v1::test]
fn paging_rules() {
    use MediaGalleryPagination::*;
    let mut paging = Paging::default();
    assert!(!paging.wanted(false, Idle, 6));
    assert!(paging.wanted(true, Idle, 6));
    assert!(!paging.wanted(true, Idle, 6));
    assert!(!paging.wanted(true, Loading, 6));
    // Failed shows Retry and does not retry on its own; the end asks no more.
    assert!(!paging.wanted(true, Failed, 6));
    assert!(!paging.wanted(true, ReachedStart, 6));
}

#[gpui_kit::test]
fn zoom_uses_the_original_after_a_thumbnail_is_cached(cx: &mut TestAppContext) {
    let (viewer, media, vcx, tx) = viewer(cx, 1, "$e0");
    let mut state = AppState::default();
    state.timeline.room_id = Some(ROOM.into());
    let mut original = item(0, TimelineMediaKind::Image);
    original.media.width = Some(4800);
    original.media.height = Some(2400);
    state.timeline.media_gallery = vec![original];
    tx.unbounded_send(BridgeMsg::State(std::sync::Arc::new(state)))
        .unwrap();

    let dir = std::env::temp_dir().join(format!("koushi-viewer-zoom-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let thumbnail = dir.join("thumbnail.png");
    let original = dir.join("original.png");
    image::GrayImage::from_pixel(48, 24, image::Luma([128]))
        .save(&thumbnail)
        .unwrap();
    image::GrayImage::from_fn(4800, 2400, |x, y| {
        image::Luma([if x % 4 == 0 || y % 4 == 0 { 0 } else { 255 }])
    })
    .save(&original)
    .unwrap();
    vcx.update(|_, cx| {
        media.update(cx, |media, cx| {
            media.answer("$e0", Variant::Thumbnail, MediaState::Ready(thumbnail), cx);
            media.answer("$e0", Variant::Original, MediaState::Loading, cx);
        });
    });
    settle(vcx);
    assert!(vcx.read(|cx| viewer.read(cx).showing().1.is_none()));
    vcx.update(|_, cx| {
        media.update(cx, |media, cx| {
            media.answer("$e0", Variant::Original, MediaState::Failed, cx);
        });
    });
    settle(vcx);
    assert!(vcx.debug_bounds("viewer-image").is_none());
    vcx.update(|_, cx| {
        media.update(cx, |media, cx| {
            media.answer("$e0", Variant::Original, MediaState::Ready(original), cx);
        });
    });
    settle(vcx);
    // Inspect the painted texture, not only the selected download path.
    let original_drawn = |vcx: &mut VisualTestContext| {
        vcx.update(|window, _| {
            window
                .rendered_scene()
                .polychrome_sprites
                .iter()
                .any(|sprite| {
                    let size = sprite.tile.bounds.size;
                    size.width.0 == 4800 && size.height.0 == 2400
                })
        })
    };
    let fitted = original_drawn(vcx);
    vcx.update(|window, cx| window.press("+", cx));
    settle(vcx);
    let zoomed = original_drawn(vcx);
    std::fs::remove_dir_all(dir).unwrap();
    assert!(
        fitted && zoomed,
        "both fit and zoom must draw the original texture"
    );
}

#[gpui_kit::test]
fn zoom_buttons_stop_at_the_limits_and_fit_returns(cx: &mut TestAppContext) {
    let (viewer, media, vcx, _tx) = viewer(cx, 1, "$e0");
    vcx.update(|_, cx| {
        media.update(cx, |media, cx| {
            media.answer("$e0", Variant::Original, MediaState::Loading, cx)
        })
    });
    settle(vcx);
    let scale = |vcx: &mut VisualTestContext| vcx.read(|cx| viewer.read(cx).zoom().scale());
    for _ in 0..20 {
        vcx.update(|window, cx| window.press("+", cx));
    }
    assert_eq!(scale(vcx), 3.);
    for _ in 0..20 {
        vcx.update(|window, cx| window.press("-", cx));
    }
    assert_eq!(scale(vcx), 0.5);
    vcx.update(|window, cx| window.press("0", cx));
    assert_eq!(scale(vcx), 1.);
}
