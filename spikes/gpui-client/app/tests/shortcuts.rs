extern crate gpui_kit as gpui;

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    AppContext as _, Entity, TestAppContext, VisualTestContext,
    component::Root,
    test::{TestInput, TestWindowExt as _},
};
use koushi_gpui_bridge::{Bridge, protocol::TimelineKey};
use koushi_gpui_client::{
    composer::{Composer, DismissRequested, Format},
    store::Store,
};

fn field(
    composer: &Entity<Composer>,
    cx: &gpui_kit::App,
) -> Entity<koushi_gpui_client::composer::field::MessageField> {
    composer.read(cx).field().clone()
}

fn open(cx: &mut TestAppContext) -> (Entity<Composer>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-composer-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    // Core runs on its own threads; a receiver that nothing wakes keeps the
    // test scheduler deterministic.
    drop(rx);
    let store = cx.new(|cx| Store::new(bridge, futures::stream::pending(), cx));
    let key = TimelineKey::room(
        koushi_gpui_bridge::protocol::AccountKey("@me:example.invalid".into()),
        "!room:example.invalid",
    );
    let mut composer = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| Composer::new(store, key, "Message".into(), window, cx));
        view.update(cx, |c, cx| c.focus(window, cx));
        composer = Some(view.clone());
        Root::new(view, window, cx)
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    (composer.unwrap(), vcx)
}

fn input<'a>(
    composer: &Entity<Composer>,
    window: &'a mut gpui_kit::Window,
    cx: &gpui_kit::App,
) -> TestInput<'a> {
    let textarea = composer.read(cx).field().read(cx).input().clone();
    let bounds = window.find(("input", textarea.entity_id())).bounds();
    TestInput::new(gpui_kit::ElementInputHandler::new(bounds, textarea), window)
}

fn format(composer: &Entity<Composer>, kind: Format, vcx: &mut VisualTestContext) {
    vcx.update(|window, cx| {
        field(composer, cx).update(cx, |c, cx| c.format(kind, window, cx));
    });
}

fn select_all(vcx: &mut VisualTestContext) {
    vcx.update(|window, cx| window.press("secondary-a", cx));
}

#[gpui_kit::test]
fn bold_wraps_the_selection_and_unwraps_it_again(cx: &mut TestAppContext) {
    let (composer, vcx) = open(cx);
    vcx.update(|window, cx| input(&composer, window, cx).commit_text("hello", cx));
    select_all(vcx);
    format(&composer, Format::Bold, vcx);
    assert_eq!(composer.read_with(vcx, |c, cx| c.text(cx)), "**hello**");
    format(&composer, Format::Bold, vcx);
    assert_eq!(composer.read_with(vcx, |c, cx| c.text(cx)), "hello");
}

#[gpui_kit::test]
fn an_empty_selection_gets_a_placeholder_that_typing_replaces(cx: &mut TestAppContext) {
    let (composer, vcx) = open(cx);
    format(&composer, Format::Italic, vcx);
    assert_eq!(composer.read_with(vcx, |c, cx| c.text(cx)), "_italic_");
    vcx.update(|window, cx| input(&composer, window, cx).commit_text("x", cx));
    assert_eq!(composer.read_with(vcx, |c, cx| c.text(cx)), "_x_");
}

#[gpui_kit::test]
fn link_code_and_quote_use_the_shipping_markdown(cx: &mut TestAppContext) {
    let (composer, vcx) = open(cx);
    vcx.update(|window, cx| input(&composer, window, cx).commit_text("a\nb", cx));
    select_all(vcx);
    format(&composer, Format::Quote, vcx);
    assert_eq!(composer.read_with(vcx, |c, cx| c.text(cx)), "> a\n> b");
    let (composer, vcx) = open(cx);
    vcx.update(|window, cx| input(&composer, window, cx).commit_text("t", cx));
    select_all(vcx);
    format(&composer, Format::Link, vcx);
    assert_eq!(composer.read_with(vcx, |c, cx| c.text(cx)), "[t](https://)");
}

#[gpui_kit::test]
fn formatting_waits_for_the_ime(cx: &mut TestAppContext) {
    let (composer, vcx) = open(cx);
    vcx.update(|window, cx| input(&composer, window, cx).compose_text(None, "にほん", None, cx));
    format(&composer, Format::Bold, vcx);
    assert!(!composer.read_with(vcx, |c, cx| c.text(cx)).contains("**"));
}

#[gpui_kit::test]
fn escape_with_nothing_to_cancel_asks_to_dismiss_the_pane(cx: &mut TestAppContext) {
    let (composer, vcx) = open(cx);
    let asked = Rc::new(Cell::new(0));
    let seen = asked.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&composer, move |_, _: &DismissRequested, _| {
            seen.set(seen.get() + 1)
        })
        .detach();
    });
    vcx.update(|window, cx| window.press("escape", cx));
    assert_eq!(asked.get(), 1);
}
