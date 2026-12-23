//! A video in the viewer, played by an engine that plays nothing.
#![cfg(target_os = "macos")]

extern crate gpui_kit as gpui;

use std::{cell::RefCell, rc::Rc, time::Duration};

use gpui_kit::{
    AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext, component::Root,
    test::TestWindowExt as _,
};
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
    player::{self, Engine, Frame, Poll, Status},
    store::Store,
};

const ROOM: &str = "!room:example.invalid";

#[derive(Default)]
struct Log {
    made: u32,
    plays: u32,
    dropped: u32,
}

struct Fake(Rc<RefCell<Log>>);

impl Engine for Fake {
    fn play(&mut self) {
        self.0.borrow_mut().plays += 1;
    }
    fn pause(&mut self) {}
    fn seek(&mut self, _: Duration) {}
    fn set_volume(&mut self, _: f32) {}
    fn set_muted(&mut self, _: bool) {}
    fn poll(&mut self) -> Poll {
        Poll {
            status: Status::Ready,
            position: Duration::ZERO,
            duration: Some(Duration::from_secs(10)),
            ended: false,
        }
    }
    fn frame(&mut self) -> Option<Frame> {
        None
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.0.borrow_mut().dropped += 1;
    }
}

fn item(n: usize, kind: TimelineMediaKind) -> TimelineMediaGalleryItem {
    TimelineMediaGalleryItem {
        event_id: format!("$e{n}"),
        room_id: ROOM.into(),
        sender: None,
        sender_label: None,
        timestamp_ms: 1000 - n as u64,
        media: TimelineMediaGalleryMedia {
            kind,
            filename: format!("media{n}"),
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

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..3 {
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        vcx.run_until_parked();
    }
}

/// What Core's gallery of the room lists from now on.
fn list(
    tx: &futures::channel::mpsc::UnboundedSender<BridgeMsg>,
    gallery: Vec<TimelineMediaGalleryItem>,
) {
    let mut state = AppState::default();
    state.timeline.room_id = Some(ROOM.into());
    state.timeline.media_gallery = gallery;
    tx.unbounded_send(BridgeMsg::State(std::sync::Arc::new(state)))
        .unwrap();
}

/// A viewer over an image, a video and an image, opened on the video, with
/// every file "there".
fn viewer(
    cx: &mut TestAppContext,
    play: bool,
) -> (
    Entity<Viewer>,
    &mut VisualTestContext,
    Rc<RefCell<Log>>,
    Entity<MediaCache>,
    futures::channel::mpsc::UnboundedSender<BridgeMsg>,
) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let log = Rc::new(RefCell::new(Log::default()));
    let made = log.clone();
    player::use_engines(move |_, _, _| {
        made.borrow_mut().made += 1;
        Some(Box::new(Fake(made.clone())) as Box<dyn Engine>)
    });
    let dir = std::env::temp_dir().join(format!("koushi-gpui-video-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let (tx, rx) = futures::channel::mpsc::unbounded();
    list(
        &tx,
        vec![
            item(0, TimelineMediaKind::Image),
            item(1, TimelineMediaKind::Video),
            item(2, TimelineMediaKind::Image),
        ],
    );
    let store = cx.new(|cx| Store::new(bridge, rx, cx));
    let (mut media_out, mut viewer_out) = (None, None);
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let media = cx.new(|_| MediaCache::new(store.clone()));
        for n in 0..3 {
            media.update(cx, |media, cx| {
                media.answer(
                    &format!("$e{n}"),
                    Variant::Original,
                    MediaState::Ready(std::env::temp_dir().join("synthetic-media")),
                    cx,
                )
            });
        }
        let picture = Picture {
            event_id: "$e1".into(),
            filename: "media1".into(),
            size: None,
            dimensions: Some((800, 400)),
            encrypted: false,
        };
        let view = cx.new(|cx| {
            let mut viewer = Viewer::new(
                store.clone(),
                media.clone(),
                ROOM.into(),
                Some(AccountKey("@me:example.invalid".into())),
                picture,
                cx,
            );
            if play {
                viewer.play_when_ready();
            }
            viewer
        });
        window.focus(&view.focus_handle(cx), cx);
        media_out = Some(media);
        viewer_out = Some(view.clone());
        Root::new(view, window, cx)
    });
    (viewer_out.unwrap(), vcx, log, media_out.unwrap(), tx)
}

#[gpui_kit::test]
fn the_video_pressed_on_plays_and_paging_away_releases_its_player(cx: &mut TestAppContext) {
    let (viewer, vcx, log, _media, _tx) = viewer(cx, true);
    settle(vcx);
    assert!(vcx.read(|cx| viewer.read(cx).player().is_some()));
    assert_eq!((log.borrow().made, log.borrow().plays), (1, 1));

    // Paged to a picture: the player is gone, and so is the engine.
    vcx.update(|window, cx| window.click("viewer-next", cx));
    settle(vcx);
    assert!(vcx.read(|cx| viewer.read(cx).player().is_none()));
    assert_eq!(log.borrow().dropped, 1);

    // Paged back: a new player, which waits to be played.
    vcx.update(|window, cx| window.click("viewer-previous", cx));
    settle(vcx);
    assert!(vcx.read(|cx| viewer.read(cx).player().is_some()));
    assert_eq!((log.borrow().made, log.borrow().plays), (2, 1));
    // The keyboard plays it.
    vcx.update(|window, cx| window.press("space", cx));
    settle(vcx);
    assert_eq!(log.borrow().plays, 2);
}

#[gpui_kit::test]
fn a_video_that_is_redacted_stops(cx: &mut TestAppContext) {
    let (viewer, vcx, log, _media, tx) = viewer(cx, true);
    settle(vcx);
    assert_eq!(log.borrow().plays, 1);
    list(
        &tx,
        vec![
            item(0, TimelineMediaKind::Image),
            item(2, TimelineMediaKind::Image),
        ],
    );
    settle(vcx);
    assert!(vcx.read(|cx| viewer.read(cx).player().is_none()));
    assert_eq!(log.borrow().dropped, 1);
}

#[gpui_kit::test]
fn a_window_that_is_put_away_silences_the_video(cx: &mut TestAppContext) {
    let (viewer, vcx, _log, _media, _tx) = viewer(cx, true);
    settle(vcx);
    let player = vcx.read(|cx| viewer.read(cx).player().cloned()).unwrap();
    assert!(vcx.read(|cx| player.read(cx).is_playing()));
    vcx.update(|_, cx| player::pause_all(cx));
    assert!(!vcx.read(|cx| player.read(cx).is_playing()));
}

#[gpui_kit::test]
fn closing_the_viewer_releases_the_player(cx: &mut TestAppContext) {
    let (viewer, vcx, log, media, _tx) = viewer(cx, false);
    settle(vcx);
    // Nothing started by itself.
    assert_eq!((log.borrow().made, log.borrow().plays), (1, 0));
    vcx.update(|window, _| window.remove_window());
    drop(viewer);
    // Any update lets the dropped views go.
    media.update(vcx, |_, _| ());
    assert_eq!(log.borrow().dropped, 1);
}
