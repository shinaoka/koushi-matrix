//! Long-timeline checks on GPUI's self-measuring `list`: jump accuracy, wheel
//! scrolling after a jump, scrollbar position, window resize and tail follow.
//! Run with `--release --nocapture`; `UI_COMPARE_N` sets the timeline length.
extern crate gpui_kit as gpui;
use compare_core::engine::Command;
use compare_core::timeline::TimelineEvent;
use gpui_adapter::App;
use gpui_kit::component::Root;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AppContext as _, Entity, ListAlignment, ListState, ScrollDelta, ScrollEvent,
    TestAppContext, VisualTestContext, point, px, size,
};
use std::time::Instant;

fn open(cx: &mut TestAppContext) -> (Entity<App>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let mut app = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| App::new(840.0, 760.0, window, cx));
        app = Some(view.clone());
        Root::new(view, window, cx)
    });
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    draw(vcx);
    (app.unwrap(), vcx)
}

fn draw(vcx: &mut VisualTestContext) -> f64 {
    let t = Instant::now();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    t.elapsed().as_secs_f64() * 1000.0
}

fn id_at(app: &Entity<App>, vcx: &mut VisualTestContext, ix: usize) -> u64 {
    app.read_with(vcx, |a, _| a.engine.timeline.items[ix].id)
}

/// Row (index, top relative to the list viewport) currently at the top.
fn top_row(app: &Entity<App>, vcx: &mut VisualTestContext) -> (usize, f32) {
    let ix = app.read_with(vcx, |a, _| a.list.logical_scroll_top().item_ix);
    (ix, y_of(app, vcx, ix).expect("top row rendered"))
}

fn y_of(app: &Entity<App>, vcx: &mut VisualTestContext, ix: usize) -> Option<f32> {
    let id = id_at(app, vcx, ix) as usize;
    vcx.update(|window, _| {
        let top = window.find("timeline").bounds().origin.y;
        window
            .try_find(("m", id))
            .map(|e| f32::from(e.bounds().origin.y - top))
    })
}

fn wheel(vcx: &mut VisualTestContext, dy: f32) {
    let p = vcx.update(|window, _| window.find("timeline").bounds().center());
    vcx.simulate_event(ScrollEvent {
        position: p,
        delta: ScrollDelta::Pixels(point(px(0.0), px(dy))),
        ..Default::default()
    });
    draw(vcx);
}

fn scrollbar_fraction(app: &Entity<App>, vcx: &mut VisualTestContext) -> f32 {
    app.read_with(vcx, |a, _| {
        let max = f32::from(a.list.max_offset_for_scrollbar().y);
        let at = -f32::from(a.list.scroll_px_offset_for_scrollbar().y);
        if max > 0.0 { at / max } else { f32::NAN }
    })
}

#[gpui_kit::test]
fn far_jump_scroll_and_scrollbar(cx: &mut TestAppContext) {
    let (app, vcx) = open(cx);
    let n = app.read_with(vcx, |a, _| a.list.item_count());
    println!("N={n}");
    println!(
        "fraction  target_ix  landed_ix  first_draw_ms  idle_shift  wheel_jitter  bar_fraction(no hint)"
    );
    for f in [0.1f32, 0.25, 0.5, 0.75, 0.9] {
        let target = (n as f32 * f) as usize;
        app.update(vcx, |a, cx| a.jump_to(target, 0.0, cx));
        let ms = draw(vcx);
        let (ix, y0) = top_row(&app, vcx);
        let bar = scrollbar_fraction(&app, vcx);
        for _ in 0..5 {
            draw(vcx);
        }
        let idle = (y_of(&app, vcx, ix).unwrap() - y0).abs();
        // Real wheel input, towards older rows (unmeasured above) and back.
        let mut jitter = 0.0f32;
        for step in 0..60 {
            let dy = if step < 30 { 36.0 } else { -36.0 };
            // Reference row: one that stays on screen after a 36 px move.
            let (first, _) = top_row(&app, vcx);
            let (i0, t0) = (first..first + 40)
                .find_map(|i| y_of(&app, vcx, i).filter(|y| *y >= 40.0).map(|y| (i, y)))
                .expect("reference row");
            wheel(vcx, dy);
            let t1 = y_of(&app, vcx, i0).expect("reference row still rendered");
            jitter = jitter.max((t1 - t0 - dy).abs());
        }
        println!(
            "{f:>8.2}  {target:>9}  {ix:>9}  {ms:>13.2}  {idle:>10.2}  {jitter:>12.2}  {bar:>8.4}"
        );
        assert_eq!(ix, target);
    }
    // Same jumps with a uniform height hint for unmeasured rows.
    app.update(vcx, |a, cx| {
        a.list =
            ListState::new(n, ListAlignment::Bottom, px(200.0)).with_uniform_item_height(px(70.0));
        cx.notify();
    });
    draw(vcx);
    let bars: Vec<String> = [0.1f32, 0.25, 0.5, 0.75, 0.9]
        .iter()
        .map(|f| {
            app.update(vcx, |a, cx| a.jump_to((n as f32 * f) as usize, 0.0, cx));
            draw(vcx);
            format!("{f}->{:.4}", scrollbar_fraction(&app, vcx))
        })
        .collect();
    println!("bar fraction with 70px hint: {bars:?}");
    // Measuring everything up front: exact scrollbar, at this first-frame cost.
    app.update(vcx, |a, cx| {
        a.list = ListState::new(n, ListAlignment::Bottom, px(200.0)).measure_all();
        cx.notify();
    });
    println!("measure_all first draw: {:.1} ms", draw(vcx));
    for f in [0.25f32, 0.5, 0.75] {
        app.update(vcx, |a, cx| a.jump_to((n as f32 * f) as usize, 0.0, cx));
        draw(vcx);
        println!(
            "measure_all bar fraction {f} -> {:.4}",
            scrollbar_fraction(&app, vcx)
        );
    }
    vcx.simulate_resize(size(px(1100.0), px(800.0)));
    println!(
        "measure_all: draw after a width change {:.1} ms; bar {:.4}",
        draw(vcx),
        scrollbar_fraction(&app, vcx)
    );
}

#[gpui_kit::test]
fn resize_keeps_the_reading_row(cx: &mut TestAppContext) {
    let (app, vcx) = open(cx);
    let n = app.read_with(vcx, |a, _| a.list.item_count());
    app.update(vcx, |a, cx| a.jump_to(n / 2, 0.0, cx));
    draw(vcx);
    let steady = draw(vcx);
    let (ix, y0) = top_row(&app, vcx);
    let width = |vcx: &mut VisualTestContext| {
        vcx.update(|window, _| f32::from(window.find("timeline").bounds().size.width))
    };
    let h = |app: &Entity<App>, vcx: &mut VisualTestContext| {
        y_of(app, vcx, ix + 3).unwrap() - y_of(app, vcx, ix).unwrap()
    };
    let (w0, h0) = (width(vcx), h(&app, vcx));
    vcx.simulate_resize(size(px(560.0), px(800.0)));
    let first = draw(vcx);
    let (w1, h1) = (width(vcx), h(&app, vcx));
    let y1 = y_of(&app, vcx, ix).expect("reading row still rendered");
    let mut drag_max = 0.0f64;
    let mut w = 560.0;
    for i in 0..80 {
        w += if i < 40 { -2.0 } else { 2.0 };
        vcx.simulate_resize(size(px(w), px(800.0)));
        drag_max = drag_max.max(draw(vcx));
    }
    let y2 = y_of(&app, vcx, ix).expect("reading row still rendered");
    println!(
        "N={n} width {w0} -> {w1}; three rows {h0:.0} -> {h1:.0} px; steady {steady:.2} ms, resize {first:.2} ms, drag max {drag_max:.2} ms; reading row top {y0:.1} -> {y1:.1} -> {y2:.1}"
    );
    assert!((y1 - y0).abs() < 1.0 && (y2 - y0).abs() < 1.0);
}

#[gpui_kit::test]
fn tail_is_followed_only_when_at_the_bottom(cx: &mut TestAppContext) {
    let (app, vcx) = open(cx);
    let msg = |i: u64| compare_core::dataset::messages(1, 30_000 + i, 1).remove(0);
    let append = |app: &Entity<App>, vcx: &mut VisualTestContext, i| {
        let m = msg(i);
        app.update(vcx, |a, cx| {
            a.dispatch(Command::Timeline(TimelineEvent::Append(m)), cx)
        });
        draw(vcx);
    };
    let bottom_gap = |app: &Entity<App>, vcx: &mut VisualTestContext| {
        let last = app.read_with(vcx, |a, _| a.list.item_count() - 1);
        let id = id_at(app, vcx, last) as usize;
        vcx.update(|window, _| {
            let v = window.find("timeline").bounds().bottom();
            window
                .try_find(("m", id))
                .map(|e| f32::from(v - e.bounds().bottom()))
        })
    };
    append(&app, vcx, 0);
    let gap = bottom_gap(&app, vcx).expect("new message rendered");
    println!("gap below newest row while following: {gap:.2} px");
    assert!(gap.abs() < 1.0);
    for _ in 0..10 {
        wheel(vcx, 80.0);
    }
    let (ix, y0) = top_row(&app, vcx);
    append(&app, vcx, 1);
    let y1 = y_of(&app, vcx, ix).unwrap();
    println!(
        "append while scrolled up moved the reading row by {:.2} px",
        y1 - y0
    );
    assert!((y1 - y0).abs() < 1.0);
}
