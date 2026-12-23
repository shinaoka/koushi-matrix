//! The GIF picker of the composer, the GIF that waits to be sent, and the cache
//! of decoded GIFs. Synthetic data only: nothing here reaches a provider, and
//! no key exists.

extern crate gpui_kit as gpui;

use std::sync::Arc;

use gpui_kit::{
    AppContext as _, Entity, TestAppContext, VisualTestContext, component::Root,
    test::TestWindowExt as _,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    protocol::{AccountKey, TimelineKey},
    state::{
        AppState, GifPickerFailureKind, GifPickerSearchState, GifQueryKind, GifRemoteMediaState,
        GifSearchResult,
    },
};
use koushi_gpui_client::{
    composer::{Composer, gif},
    gif_media::{GifImages, GifPicture},
    store::Store,
};

/// A GIF of one pixel with two frames.
fn two_frames() -> Vec<u8> {
    frames(1, 2)
}

/// A GIF on a square screen of `edge`, with `count` frames of one pixel.
fn frames(edge: u16, count: usize) -> Vec<u8> {
    let mut bytes = b"GIF89a".to_vec();
    bytes.extend(edge.to_le_bytes());
    bytes.extend(edge.to_le_bytes());
    bytes.extend([0x80, 0, 0, 0, 0, 0, 0xff, 0xff, 0xff]);
    for _ in 0..count {
        bytes.extend([0x21, 0xf9, 4, 0, 10, 0, 0, 0]);
        bytes.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0]);
        bytes.extend([2, 2, 0x44, 1, 0]);
    }
    bytes.push(0x3b);
    bytes
}

fn settle(cx: &mut TestAppContext) {
    for _ in 0..4 {
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn a_gif_is_decoded_with_all_its_frames_off_the_ui_thread(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let images = cx.update(|cx| GifImages::new(4, cx));
    let first = images.update(cx, |images, cx| images.load("a", || Some(two_frames()), cx));
    assert!(matches!(first, GifPicture::Decoding));
    settle(cx);
    let second = images.update(cx, |images, cx| images.load("a", || None, cx));
    let GifPicture::Ready(image) = second else {
        panic!("decoded");
    };
    assert_eq!(image.frame_count(), 2, "it can animate");
}

#[gpui_kit::test]
fn what_is_not_a_picture_fails_and_gone_bytes_are_missing(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let images = cx.update(|cx| GifImages::new(4, cx));
    let missing = images.update(cx, |images, cx| images.load("gone", || None, cx));
    assert!(matches!(missing, GifPicture::Missing));
    images.update(cx, |images, cx| {
        images.load("bad", || Some(vec![1, 2, 3]), cx)
    });
    settle(cx);
    assert!(images.read_with(cx, |images, _| images.failed("bad")));
    // One with edges over the limit is not drawn.
    images.update(cx, |images, cx| {
        images.load("big", || Some(frames(2049, 1)), cx)
    });
    settle(cx);
    assert!(images.read_with(cx, |images, _| images.failed("big")));
}

#[gpui_kit::test]
fn a_gif_whose_frames_would_take_too_much_shows_the_first(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let images = cx.update(|cx| GifImages::new(4, cx));
    // A few hundred bytes that would be 16 MB for each frame.
    images.update(cx, |images, cx| {
        images.load("many", || Some(frames(2048, 5)), cx)
    });
    settle(cx);
    let shown = images.update(cx, |images, cx| images.load("many", || None, cx));
    let GifPicture::Ready(image) = shown else {
        panic!("a still");
    };
    assert_eq!(image.frame_count(), 1);
}

#[gpui_kit::test]
fn the_cache_is_bounded_and_gives_pictures_back(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let images = cx.update(|cx| GifImages::new(2, cx));
    for key in ["a", "b", "c"] {
        images.update(cx, |images, cx| images.load(key, || Some(two_frames()), cx));
        settle(cx);
    }
    assert_eq!(images.read_with(cx, |images, _| images.len()), 2);
    // "a" was the least recently asked for: it is asked from the bytes again.
    let again = images.update(cx, |images, cx| images.load("a", || None, cx));
    assert!(matches!(again, GifPicture::Missing));
    images.update(cx, |images, cx| images.forget("b", cx));
    assert_eq!(images.read_with(cx, |images, _| images.len()), 1);
    images.update(cx, |images, cx| images.clear(cx));
    assert!(images.read_with(cx, |images, _| images.is_empty()));
}

fn result(id: &str) -> GifSearchResult {
    GifSearchResult {
        id: id.into(),
        title: format!("Title {id}"),
        media_url: format!("https://media.example.invalid/{id}.gif"),
        preview_url: format!("https://media.example.invalid/{id}-small.gif"),
        width: 200,
        height: 150,
        preview_width: 100,
        preview_height: 75,
    }
}

fn state(configured: bool, search: GifPickerSearchState) -> AppState {
    let mut state = AppState::default();
    state.settings.values.gif_picker.enabled = true;
    state.gif_picker.api_key_configured = configured;
    state.gif_picker.search = search;
    // A picture Core failed to fetch: tiles show their label instead.
    state.gif_picker.media_cache.insert(
        "https://media.example.invalid/a-small.gif".into(),
        GifRemoteMediaState::Failed {
            failure_kind: GifPickerFailureKind::InvalidMedia,
        },
    );
    state
}

fn ready(count: usize, has_more: bool) -> GifPickerSearchState {
    GifPickerSearchState::Ready {
        request_id: 1,
        query_kind: GifQueryKind::Trending,
        results: (0..count)
            .map(|i| result(["a", "b", "c", "d", "e"][i]))
            .collect(),
        has_more,
        next_offset: 24,
    }
}

struct Opened {
    composer: Entity<Composer>,
    store: Entity<Store>,
}

fn open(cx: &mut TestAppContext, state: AppState) -> (Opened, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-gif-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let key = TimelineKey::room(
        AccountKey("@me:example.invalid".into()),
        "!room:example.invalid",
    );
    let mut composer = None;
    let shared = store.clone();
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| Composer::new(shared, key, "Message".into(), window, cx));
        composer = Some(view.clone());
        Root::new(view, window, cx)
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    (
        Opened {
            composer: composer.unwrap(),
            store,
        },
        vcx,
    )
}

fn open_picker(opened: &Opened, vcx: &mut VisualTestContext) {
    let (store, composer) = (opened.store.clone(), opened.composer.downgrade());
    vcx.update(|window, cx| gif::open(store, composer, window, cx));
    for _ in 0..3 {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }
}

fn exists(vcx: &mut VisualTestContext, id: &'static str) -> bool {
    vcx.update(|window, _| window.try_find(id).is_some())
}

fn tile(vcx: &mut VisualTestContext, index: usize) -> bool {
    vcx.update(|window, _| window.try_find(("gif", index)).is_some())
}

#[gpui_kit::test]
fn without_a_key_the_picker_points_to_the_settings(cx: &mut TestAppContext) {
    let (opened, vcx) = open(cx, state(false, GifPickerSearchState::Idle));
    open_picker(&opened, vcx);
    assert!(exists(vcx, "gif-open-settings"));
    assert!(!exists(vcx, "gif-grid"));
}

#[gpui_kit::test]
fn failures_offer_a_retry_or_the_settings(cx: &mut TestAppContext) {
    let failed = |failure_kind| GifPickerSearchState::Failed {
        request_id: 1,
        query_kind: GifQueryKind::Trending,
        failure_kind,
    };
    let (opened, vcx) = open(cx, state(true, failed(GifPickerFailureKind::Timeout)));
    open_picker(&opened, vcx);
    assert!(exists(vcx, "gif-retry"));
    assert!(!exists(vcx, "gif-open-settings"));
}

#[gpui_kit::test]
fn a_rejected_key_points_to_the_settings(cx: &mut TestAppContext) {
    let failed = GifPickerSearchState::Failed {
        request_id: 1,
        query_kind: GifQueryKind::Trending,
        failure_kind: GifPickerFailureKind::InvalidApiKey,
    };
    let (opened, vcx) = open(cx, state(true, failed));
    open_picker(&opened, vcx);
    assert!(exists(vcx, "gif-open-settings"));
    assert!(!exists(vcx, "gif-retry"));
}

#[gpui_kit::test]
fn results_are_tiles_and_more_results_a_button(cx: &mut TestAppContext) {
    let (opened, vcx) = open(cx, state(true, ready(3, true)));
    open_picker(&opened, vcx);
    assert!(exists(vcx, "gif-grid"));
    assert!(tile(vcx, 0) && tile(vcx, 1) && tile(vcx, 2));
    assert!(!tile(vcx, 3));
    assert!(exists(vcx, "gif-more"));
}

#[gpui_kit::test]
fn the_last_page_has_no_load_more_and_an_empty_one_no_grid(cx: &mut TestAppContext) {
    let (opened, vcx) = open(cx, state(true, ready(2, false)));
    open_picker(&opened, vcx);
    assert!(exists(vcx, "gif-grid"));
    assert!(!exists(vcx, "gif-more"));
}

#[gpui_kit::test]
fn an_empty_result_shows_no_grid(cx: &mut TestAppContext) {
    let (opened, vcx) = open(cx, state(true, ready(0, false)));
    open_picker(&opened, vcx);
    assert!(!exists(vcx, "gif-grid"));
}

#[gpui_kit::test]
fn the_keyboard_chooses_a_gif_for_the_composer(cx: &mut TestAppContext) {
    let (opened, vcx) = open(cx, state(true, ready(3, false)));
    open_picker(&opened, vcx);
    // Enter with nothing selected chooses nothing.
    vcx.update(|window, cx| window.press("enter", cx));
    assert!(
        opened
            .composer
            .read_with(vcx, |c, _| c.pending_gif().is_none())
    );
    // Down selects the first, Right the second.
    vcx.update(|window, cx| window.press("down", cx));
    vcx.update(|window, cx| window.press("right", cx));
    vcx.update(|window, cx| window.press("enter", cx));
    vcx.run_until_parked();
    let chosen = opened
        .composer
        .read_with(vcx, |c, _| c.pending_gif().map(|p| p.gif.id.clone()));
    assert_eq!(chosen.as_deref(), Some("b"));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(!exists(vcx, "gif-picker"), "choosing closes the picker");
}

#[gpui_kit::test]
fn a_click_on_a_tile_chooses_it_and_the_chip_can_remove_it(cx: &mut TestAppContext) {
    let (opened, vcx) = open(cx, state(true, ready(3, false)));
    open_picker(&opened, vcx);
    vcx.update(|window, cx| window.click(("gif", 2usize), cx));
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        opened
            .composer
            .read_with(vcx, |c, _| c.pending_gif().is_some())
    );
    assert!(exists(vcx, "composer-pending-gif"));
    vcx.update(|window, cx| window.click("composer-pending-gif-remove", cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        opened
            .composer
            .read_with(vcx, |c, _| c.pending_gif().is_none())
    );
    assert!(!exists(vcx, "composer-pending-gif"));
}

#[gpui_kit::test]
fn turning_the_picker_off_drops_the_waiting_gif(cx: &mut TestAppContext) {
    let mut off = state(true, ready(1, false));
    off.settings.values.gif_picker.enabled = false;
    let (opened, vcx) = open(cx, off);
    vcx.update(|window, cx| {
        opened
            .composer
            .update(cx, |c, cx| c.set_gif(result("a"), window, cx))
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        opened
            .composer
            .read_with(vcx, |c, _| c.pending_gif().is_none())
    );
}

#[gpui_kit::test]
fn the_settings_offer_removing_a_key_only_when_core_holds_one(cx: &mut TestAppContext) {
    use koushi_gpui_client::settings::{Page, SettingsDialog};
    for (configured, expected) in [(false, false), (true, true)] {
        let (opened, vcx) = open(cx, state(configured, GifPickerSearchState::Idle));
        let store = opened.store.clone();
        vcx.update(|window, cx| {
            SettingsDialog::open_page(store, Page::Preferences, window, cx);
        });
        for _ in 0..4 {
            vcx.run_until_parked();
            vcx.update(|window, cx| window.draw(cx).clear(cx));
        }
        assert!(exists(vcx, "gif-key-save"));
        assert_eq!(exists(vcx, "gif-key-remove"), expected);
        assert!(exists(vcx, "gif-enabled"));
    }
}
