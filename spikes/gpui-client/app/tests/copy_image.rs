//! Copying a sent image from the timeline puts the original image bytes on the
//! clipboard, not the thumbnail and not a string, and keeps message/permalink
//! copying separate.

extern crate gpui_kit as gpui;

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::test::TestQueryExt as _;
use gpui_kit::{
    AppContext as _, Bounds, ClipboardEntry, ClipboardItem, Context, Entity, ImageFormat,
    IntoElement, MouseButton, ParentElement as _, Pixels, Point, Render, Styled as _,
    TestAppContext, VisualTestContext, Window, component::Root, div, px,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    protocol::{
        AccountKey, TimelineEvent, TimelineGeneration, TimelineItem, TimelineItemId, TimelineKey,
    },
    state::AppState,
};
use koushi_gpui_client::{
    i18n::t,
    media::{MediaCache, MediaState, Variant},
    store::Store,
    timeline_view::TimelineView,
};

const ROOM: &str = "!room:example.invalid";
const EVENT: &str = "$sent-image:example.invalid";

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

/// A valid RGB PNG filled with one colour, encoded with uncompressed deflate.
fn solid_png(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
    let stride = 1 + width as usize * 3;
    let mut raw = vec![0u8; height as usize * stride];
    for row in raw.chunks_exact_mut(stride) {
        for pixel in row[1..].as_chunks_mut::<3>().0 {
            pixel.copy_from_slice(&rgb);
        }
    }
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

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "koushi-gpui-copy-image-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Frame {
    timeline: Entity<TimelineView>,
}

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(800.))
            .h(px(600.))
            .flex()
            .child(self.timeline.clone())
    }
}

fn image_item(caption: Option<&str>, can_copy: bool, permalink: &str) -> TimelineItem {
    serde_json::from_value(serde_json::json!({
        "id": TimelineItemId::Event { event_id: EVENT.to_owned() },
        "sender": "@member:example.invalid",
        "sender_label": "Member",
        "body": caption,
        "timestamp_ms": 1_700_000_000_000u64,
        "in_reply_to_event_id": null,
        "can_react": true,
        "actions": {
            "can_copy": can_copy,
            "can_forward": false,
            "can_pin": false,
            "can_permalink": true,
            "can_view_source": true,
            "permalink": permalink,
        },
        "media": {
            "kind": "Image",
            "filename": "sent.png",
            "source": {
                "mxc_uri": "mxc://example.invalid/sent",
                "encrypted": false,
                "encryption_version": null,
            },
            "mimetype": "image/png",
            "size": 100u64,
            "width": 8,
            "height": 8,
            "thumbnail": {
                "source": {
                    "mxc_uri": "mxc://example.invalid/sent-thumb",
                    "encrypted": false,
                    "encryption_version": null,
                },
                "mimetype": "image/png",
                "size": 20u64,
                "width": 2,
                "height": 2,
            },
        },
    }))
    .unwrap()
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    scratch: &Scratch,
    item: TimelineItem,
    seed: impl FnOnce(&mut MediaCache, &mut Context<MediaCache>),
) -> &'a mut VisualTestContext {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let (bridge, rx) = Bridge::start(scratch.0.join("data")).unwrap();
    drop(rx);
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(AppState::default()))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    cx.run_until_parked();
    let media = cx.new(|cx| {
        let mut cache = MediaCache::new(store.clone());
        seed(&mut cache, cx);
        cache
    });
    let key = TimelineKey::room(AccountKey("@me:example.invalid".into()), ROOM);
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let timeline =
            cx.new(|cx| TimelineView::new(store.clone(), media.clone(), key.clone(), cx));
        let frame = cx.new(|_| Frame { timeline });
        Root::new(frame, window, cx)
    });
    vcx.update(|window, cx| {
        store.update(cx, |_, cx| {
            cx.emit(koushi_gpui_client::store::StoreEvent::Timeline(
                TimelineEvent::InitialItems {
                    request_id: None,
                    cause_request_id: None,
                    key,
                    actor_generation: 1,
                    generation: TimelineGeneration(1),
                    items: vec![item],
                },
            ))
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    vcx
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }
}

fn bounds(vcx: &mut VisualTestContext, name: &'static str) -> Bounds<Pixels> {
    vcx.debug_bounds(name)
        .unwrap_or_else(|| panic!("{name} is not drawn"))
}

fn menu_item_bounds(vcx: &mut VisualTestContext, label: &str) -> Option<Bounds<Pixels>> {
    vcx.update(|window, _| {
        window
            .elements()
            .into_iter()
            .find(|element| element.label() == Some(label))
            .map(|element| element.bounds())
    })
}

fn click_menu_item(vcx: &mut VisualTestContext, label: &str) {
    let at = menu_item_bounds(vcx, label)
        .unwrap_or_else(|| panic!("menu item {label:?} is not shown"))
        .center();
    vcx.simulate_mouse_down(at, MouseButton::Left, Default::default());
    vcx.simulate_mouse_up(at, MouseButton::Left, Default::default());
    settle(vcx);
}

fn right_click(vcx: &mut VisualTestContext, at: Point<Pixels>) {
    vcx.simulate_mouse_down(at, MouseButton::Right, Default::default());
    vcx.simulate_mouse_up(at, MouseButton::Right, Default::default());
    settle(vcx);
}

fn wait_for_image(vcx: &mut VisualTestContext) -> gpui_kit::Image {
    let start = Instant::now();
    loop {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        if let Some(item) = vcx.read_from_clipboard()
            && let Some(ClipboardEntry::Image(image)) = item.entries().first()
        {
            return image.clone();
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "the copied image never reached the clipboard"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui_kit::test]
fn right_clicking_a_captionless_sent_image_copies_the_original(cx: &mut TestAppContext) {
    let scratch = Scratch::new("captionless");
    let thumbnail = solid_png(2, 2, [255, 0, 0]);
    let original = solid_png(8, 8, [0, 0, 255]);
    assert_ne!(thumbnail, original);
    let thumb_path = scratch.0.join("thumbnail.png");
    let original_path = scratch.0.join("original.png");
    std::fs::write(&thumb_path, &thumbnail).unwrap();
    std::fs::write(&original_path, &original).unwrap();

    let permalink = "https://matrix.to/#/!room:example.invalid/$sent-image:example.invalid";
    let vcx = open(
        cx,
        &scratch,
        image_item(None, false, permalink),
        |media, cx| {
            media.answer(EVENT, Variant::Thumbnail, MediaState::Ready(thumb_path), cx);
            media.answer(
                EVENT,
                Variant::Original,
                MediaState::Ready(original_path),
                cx,
            );
        },
    );
    settle(vcx);

    vcx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("sentinel".into())));
    let picture = bounds(vcx, "picture-frame").center();
    vcx.simulate_mouse_move(picture, None, Default::default());
    settle(vcx);
    assert_eq!(
        vcx.read_from_clipboard().and_then(|item| item.text()),
        Some("sentinel".to_owned()),
        "drawing or hovering over the image must not copy it"
    );

    right_click(vcx, picture);
    let copy_image = t("timeline.copyImage");
    assert!(
        menu_item_bounds(vcx, copy_image.as_ref()).is_some(),
        "right-clicking a captionless sent image must offer Copy image"
    );
    assert!(
        menu_item_bounds(vcx, t("timeline.copyPermalink").as_ref()).is_some(),
        "the rest of the message menu is still offered"
    );
    assert_eq!(
        vcx.read_from_clipboard().and_then(|item| item.text()),
        Some("sentinel".to_owned()),
        "opening the menu must not copy anything"
    );

    click_menu_item(vcx, copy_image.as_ref());
    let copied = wait_for_image(vcx);
    assert_eq!(copied.format, ImageFormat::Png);
    assert_eq!(
        copied.bytes, original,
        "Copy image must put the original picture on the clipboard, not its thumbnail"
    );
    assert_ne!(copied.bytes, thumbnail);

    right_click(vcx, picture);
    click_menu_item(vcx, t("timeline.copyPermalink").as_ref());
    assert_eq!(
        vcx.read_from_clipboard().and_then(|item| item.text()),
        Some(permalink.to_owned()),
        "Copy permalink still writes the link as text"
    );
}

#[gpui_kit::test]
fn copy_message_and_copy_image_stay_separate_in_the_message_menu(cx: &mut TestAppContext) {
    let scratch = Scratch::new("captioned");
    let thumbnail = solid_png(2, 2, [255, 0, 0]);
    let original = solid_png(8, 8, [0, 0, 255]);
    let thumb_path = scratch.0.join("thumbnail.png");
    let original_path = scratch.0.join("original.png");
    std::fs::write(&thumb_path, &thumbnail).unwrap();
    std::fs::write(&original_path, &original).unwrap();

    let caption = "Look at this";
    let permalink = "https://matrix.to/#/!room:example.invalid/$sent-image:example.invalid";
    let vcx = open(
        cx,
        &scratch,
        image_item(Some(caption), true, permalink),
        |media, cx| {
            media.answer(EVENT, Variant::Thumbnail, MediaState::Ready(thumb_path), cx);
            media.answer(
                EVENT,
                Variant::Original,
                MediaState::Ready(original_path),
                cx,
            );
        },
    );
    settle(vcx);

    let open_toolbar_menu = |vcx: &mut VisualTestContext| {
        let row = bounds(vcx, "row").center();
        vcx.simulate_mouse_move(row, None, Default::default());
        settle(vcx);
        let menu = bounds(vcx, "toolbar-menu").center();
        vcx.simulate_click(menu, Default::default());
        settle(vcx);
    };

    open_toolbar_menu(vcx);
    assert!(menu_item_bounds(vcx, t("timeline.copyImage").as_ref()).is_some());
    assert!(menu_item_bounds(vcx, t("timeline.copyMessage").as_ref()).is_some());
    assert!(menu_item_bounds(vcx, t("timeline.copyPermalink").as_ref()).is_some());

    click_menu_item(vcx, t("timeline.copyMessage").as_ref());
    assert_eq!(
        vcx.read_from_clipboard().and_then(|item| item.text()),
        Some(caption.to_owned()),
        "Copy message still writes the message text"
    );

    open_toolbar_menu(vcx);
    click_menu_item(vcx, t("timeline.copyImage").as_ref());
    let copied = wait_for_image(vcx);
    assert_eq!(copied.bytes, original);
    assert_ne!(copied.bytes, thumbnail);
}
