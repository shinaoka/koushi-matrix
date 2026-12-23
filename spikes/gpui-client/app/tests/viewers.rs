//! The PDF viewer and the date question, without a server.

extern crate gpui_kit as gpui;

use gpui_kit::{
    AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext, component::Root,
    test::TestWindowExt as _,
};
use koushi_gpui_bridge::Bridge;
use koushi_gpui_client::{
    date_jump::DateJump, media::MediaCache, pdf::Document, pdf_viewer::PdfViewer, store::Store,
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
