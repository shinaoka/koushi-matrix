extern crate gpui_kit as gpui;
use compare_core::conformance;
use compare_core::engine::Engine;
use gpui_adapter::App;
use gpui_kit::component::Root;
use gpui_kit::test::{TestInput, TestWindowExt};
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
    let mut d = compare_core::HeadlessDriver(app.update(vcx, |a, _| std::mem::replace(&mut a.engine, Engine::new(900.0, 700.0))));
    let fails: Vec<_> = conformance::run_all(&mut d)
        .into_iter()
        .filter_map(|r| r.result.err().map(|e| format!("{}: {e}", r.name)))
        .collect();
    app.update(vcx, |a, cx| {
        a.engine = d.0;
        a.rebuild_sizes();
        cx.notify();
    });
    assert!(fails.is_empty(), "{fails:#?}");
}

fn textarea_input<'a>(app: &gpui_kit::Entity<App>, window: &'a mut gpui_kit::Window, cx: &gpui_kit::App) -> TestInput<'a> {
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
    vcx.update(|window, cx| textarea_input(&app, window, cx).compose_text(None, "にほん", None, cx));
    vcx.update(|window, cx| window.press("enter", cx));
    app.read_with(vcx, |a, _| assert!(a.engine.composer.sent.is_empty(), "Enter during composition sent"));
    vcx.update(|window, cx| textarea_input(&app, window, cx).commit_text("日本", cx));
    app.read_with(vcx, |a, _| assert!(a.engine.composer.sent.is_empty(), "commit alone sent"));
    vcx.update(|window, cx| window.press("enter", cx));
    vcx.update(|window, cx| window.press("enter", cx));
    app.read_with(vcx, |a, _| {
        assert_eq!(a.engine.composer.sent.len(), 1);
        assert_eq!(a.engine.composer.sent[0].text, "日本");
    });
}

fn first_visible(app: &gpui_kit::Entity<App>, window: &mut gpui_kit::Window, cx: &gpui_kit::App) -> (u64, f32) {
    let top = window.find("timeline").bounds().origin.y;
    let items = app.read(cx).engine.timeline.visible_ids();
    let id = items[0];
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
            a.scroll_to(100_000.0, cx);
        });
        window.draw(cx).clear(cx);
    });
    let before = vcx.update(|window, cx| first_visible(&app, window, cx));
    let older = compare_core::dataset::messages(1, 20_000, 50);
    vcx.update(|window, cx| {
        app.update(cx, |a, cx| a.dispatch(Command::Timeline(TimelineEvent::PrependHistory(older)), cx));
        window.draw(cx).clear(cx);
    });
    let after = vcx.update(|window, _cx| {
        let top = window.find("timeline").bounds().origin.y;
        f32::from(window.find(("m", before.0 as usize)).bounds().origin.y - top)
    });
    let drift = (after - before.1).abs();
    eprintln!("GPUI anchor drift after prepend: {drift:.2}px (id {})", before.0);
    assert!(drift < 1.0, "drift {drift}");
}
