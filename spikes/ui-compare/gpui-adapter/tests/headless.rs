extern crate gpui_kit as gpui;
use compare_core::conformance;
use compare_core::engine::Engine;
use gpui_adapter::App;
use gpui_kit::component::Root;
use gpui_kit::test::{TestEventExt, TestInput, TestWindowExt};
use gpui_kit::{AppContext as _, ElementInputHandler, TestAppContext, VisualTestContext};

fn open(cx: &mut TestAppContext) -> (gpui_kit::Entity<App>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let mut app = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| App::new(840.0, 700.0, window, cx));
        app = Some(view.clone());
        Root::new(view, window, cx)
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    (app.unwrap(), vcx)
}

#[gpui_kit::test]
fn shared_engine_conformance_inside_gpui_entity(cx: &mut TestAppContext) {
    let (app, vcx) = open(cx);
    // The engine lives in the GPUI entity; run the suite on a detached copy
    // handed back in afterwards so the entity's engine is what is exercised.
    let mut d = compare_core::HeadlessDriver(app.update(vcx, |a, _| {
        std::mem::replace(&mut a.engine, Engine::new(900.0, 700.0))
    }));
    let fails: Vec<_> = conformance::run_all(&mut d)
        .into_iter()
        .filter_map(|r| r.result.err().map(|e| format!("{}: {e}", r.name)))
        .collect();
    app.update(vcx, |a, cx| {
        a.engine = d.0;
        a.reset_list();
        cx.notify();
    });
    assert!(fails.is_empty(), "{fails:#?}");
}

fn textarea_input<'a>(
    app: &gpui_kit::Entity<App>,
    window: &'a mut gpui_kit::Window,
    cx: &gpui_kit::App,
) -> TestInput<'a> {
    let ta = app.read(cx).textarea.clone();
    let bounds = window.find(("input", ta.entity_id())).bounds();
    TestInput::new(ElementInputHandler::new(bounds, ta), window)
}

#[gpui_kit::test]
fn enter_during_composition_never_sends_and_later_enter_sends_once(cx: &mut TestAppContext) {
    let (app, vcx) = open(cx);
    vcx.update(|window, cx| {
        let ta = app.read(cx).textarea.clone();
        ta.update(cx, |s, cx| s.focus(window, cx));
    });
    vcx.update(|window, cx| {
        textarea_input(&app, window, cx).compose_text(None, "にほん", None, cx)
    });
    vcx.update(|window, cx| window.press("enter", cx));
    app.read_with(vcx, |a, _| {
        assert!(
            a.engine.composer.sent.is_empty(),
            "Enter during composition sent"
        )
    });
    vcx.update(|window, cx| textarea_input(&app, window, cx).commit_text("日本", cx));
    app.read_with(vcx, |a, _| {
        assert!(a.engine.composer.sent.is_empty(), "commit alone sent")
    });
    vcx.update(|window, cx| window.press("enter", cx));
    vcx.update(|window, cx| window.press("enter", cx));
    app.read_with(vcx, |a, _| {
        assert_eq!(a.engine.composer.sent.len(), 1);
        assert_eq!(a.engine.composer.sent[0].text, "日本");
    });
}

fn first_visible(
    app: &gpui_kit::Entity<App>,
    window: &mut gpui_kit::Window,
    cx: &gpui_kit::App,
) -> (u64, f32) {
    let top = window.find("timeline").bounds().origin.y;
    let a = app.read(cx);
    let id = a.engine.timeline.items[a.list.logical_scroll_top().item_ix].id;
    let b = window.find(("m", id as usize)).bounds();
    (id, f32::from(b.origin.y - top))
}

#[gpui_kit::test]
fn framework_measured_anchor_drift_on_prepend(cx: &mut TestAppContext) {
    use compare_core::engine::Command;
    use compare_core::timeline::TimelineEvent;
    let (app, vcx) = open(cx);
    vcx.update(|window, cx| {
        app.update(cx, |a, cx| {
            a.jump_to(a.list.item_count() - 1500, 10.0, cx);
        });
        window.draw(cx).clear(cx);
    });
    let before = vcx.update(|window, cx| first_visible(&app, window, cx));
    let older = compare_core::dataset::messages(1, 20_000, 50);
    vcx.update(|window, cx| {
        app.update(cx, |a, cx| {
            a.dispatch(Command::Timeline(TimelineEvent::PrependHistory(older)), cx)
        });
        window.draw(cx).clear(cx);
    });
    let after = vcx.update(|window, _cx| {
        let top = window.find("timeline").bounds().origin.y;
        f32::from(window.find(("m", before.0 as usize)).bounds().origin.y - top)
    });
    let drift = (after - before.1).abs();
    eprintln!(
        "GPUI anchor drift after prepend: {drift:.2}px (id {})",
        before.0
    );
    assert!(drift < 1.0, "drift {drift}");
}

#[gpui_kit::test]
fn pdf_review_flow_zoom_select_comment_goto(cx: &mut TestAppContext) {
    use compare_core::engine::Command;
    use gpui_kit::{MouseButton, point, px};
    let (app, vcx) = open(cx);
    vcx.update(|window, cx| {
        app.update(cx, |a, cx| a.open_pdf(window, cx));
        window.draw(cx).clear(cx);
    });
    // Drag a rectangle on page 1 at zoom 1.0.
    let b = vcx.update(|window, _| window.find(("pg", 0usize)).bounds());
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let (x0, y0) = (b.origin.x + px(w * 0.2), b.origin.y + px(h * 0.3));
    let (x1, y1) = (b.origin.x + px(w * 0.6), b.origin.y + px(h * 0.45));
    vcx.update(|window, cx| {
        window.pointer_down(point(x0, y0), MouseButton::Left, cx);
        window.pointer_move(point(x1, y1), Some(MouseButton::Left), cx);
        window.pointer_up(point(x1, y1), MouseButton::Left, cx);
    });
    let sel = app
        .read_with(vcx, |a, _| a.engine.pending_selection)
        .expect("selection");
    assert_eq!(sel.0, 0);
    assert!(
        (sel.1.x - 0.2).abs() < 0.02 && (sel.1.y - 0.3).abs() < 0.02,
        "rect {:?}",
        sel.1
    );
    // Japanese comment via the IME path of the comment field.
    let ci = app.read_with(vcx, |a, _| a.pdf.as_ref().unwrap().comment.clone());
    vcx.update(|window, cx| {
        ci.update(cx, |s, cx| s.focus(window, cx));
        let bounds = window.find(("input", ci.entity_id())).bounds();
        let mut t = TestInput::new(ElementInputHandler::new(bounds, ci.clone()), window);
        t.compose_text(None, "ずひょう", None, cx);
        t.commit_text("図表の凡例", cx);
    });
    vcx.update(|window, cx| {
        app.update(cx, |a, cx| {
            let text = a.pdf.as_ref().unwrap().comment.read(cx).value().to_string();
            a.pdf_cmd(Command::PdfComment { text }, cx);
        });
        window.draw(cx).clear(cx);
    });
    app.read_with(vcx, |a, _| {
        assert_eq!(a.engine.review.comments.len(), 1);
        assert_eq!(a.engine.review.comments[0].text, "図表の凡例");
    });
    // Zoom, resize, reopen, then navigate back from the comment.
    vcx.update(|window, cx| {
        app.update(cx, |a, cx| {
            a.pdf_cmd(Command::PdfZoom(1.25), cx);
            a.pdf_cmd(Command::PdfResize { w: 900.0, h: 600.0 }, cx);
            a.pdf_cmd(Command::PdfReopen, cx);
            a.pdf_cmd(Command::PdfGoto { id: 1 }, cx);
        });
        window.draw(cx).clear(cx);
    });
    let (cy, vp) = vcx.update(|window, _| {
        let c = window.find(("c", 1usize)).bounds();
        let v = window.find("pdf-vp").bounds();
        (
            f32::from(c.origin.y + c.size.height / 2.0),
            (f32::from(v.origin.y), f32::from(v.origin.y + v.size.height)),
        )
    });
    eprintln!(
        "GPUI pdf highlight centre y={cy:.1} viewport=[{:.1},{:.1}]",
        vp.0, vp.1
    );
    assert!(cy > vp.0 && cy < vp.1, "highlight outside viewport");
    eprintln!(
        "GPUI pdf pages rasterised: {}",
        app.read_with(vcx, |a, _| a.pdf.as_ref().unwrap().rasterised)
    );
}

#[gpui_kit::test]
fn thread_pane_opens_from_reply_and_mention_inserts(cx: &mut TestAppContext) {
    use gpui_kit::{MouseButton, point, px};
    let (app, vcx) = open(cx);
    // Scroll back through history until a reply row is on screen.
    let mut target = None;
    for step in 1..200 {
        vcx.update(|window, cx| {
            app.update(cx, |a, cx| {
                a.jump_to(a.list.item_count() - step * 8, 0.0, cx)
            });
            window.draw(cx).clear(cx);
        });
        target = vcx.update(|window, cx| {
            let tl = window.find("timeline").bounds();
            let a = app.read(cx);
            let first = a.list.logical_scroll_top().item_ix;
            a.engine.timeline.items[first..]
                .iter()
                .take(12)
                .find_map(|m| {
                    let id = m.id;
                    m.thread_root?;
                    let b = window.try_find(("m", id as usize))?.bounds();
                    (b.origin.y > tl.origin.y && b.bottom() < tl.bottom()).then_some(b)
                })
        });
        if target.is_some() {
            break;
        }
    }
    let b = target.expect("a reply row became visible");
    vcx.update(|window, cx| {
        let p = point(b.origin.x + px(40.0), b.origin.y + b.size.height / 2.0);
        window.pointer_down(p, MouseButton::Left, cx);
        window.pointer_up(p, MouseButton::Left, cx);
    });
    let thread = app.read_with(vcx, |a, _| a.engine.snapshot().thread);
    assert!(thread.len() >= 2, "thread {thread:?}");
    vcx.update(|window, cx| {
        let t = window.find(("t", thread[0] as usize)).bounds();
        assert!(t.size.height > px(0.0));
        let _ = cx;
        app.update(cx, |a, cx| a.mention("山田", window, cx));
    });
    app.read_with(vcx, |a, _| {
        assert_eq!(a.engine.composer.current_draft().mentions, ["山田"])
    });
}

#[gpui_kit::test]
fn delayed_image_sizing_decodes_visible_rows_without_anchor_drift(cx: &mut TestAppContext) {
    use compare_core::engine::Command;
    let (app, vcx) = open(cx);
    vcx.update(|window, cx| {
        app.update(cx, |a, cx| a.jump_to(a.list.item_count() - 1500, 10.0, cx));
        window.draw(cx).clear(cx);
    });
    let before = vcx.update(|window, cx| first_visible(&app, window, cx));
    let pending = app.read_with(vcx, |a, _| a.engine.timeline.pending_images());
    for id in pending {
        let ev = compare_core::timeline::Timeline::image_event(compare_core::engine::SEED, id);
        vcx.update(|window, cx| {
            app.update(cx, |a, cx| a.dispatch(Command::Timeline(ev), cx));
            window.draw(cx).clear(cx);
        });
    }
    let after = vcx.update(|window, _| {
        let top = window.find("timeline").bounds().origin.y;
        f32::from(window.find(("m", before.0 as usize)).bounds().origin.y - top)
    });
    let decodes = app.read_with(vcx, |a, _| a.decodes.get());
    eprintln!(
        "GPUI image sizing: decodes={decodes} drift={:.2}px",
        (after - before.1).abs()
    );
    assert!((after - before.1).abs() < 1.0);
    assert!(decodes < 40, "decoded off-screen rows: {decodes}");
}
