extern crate gpui_kit as gpui;

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    AppContext as _, Entity, TestAppContext, VisualTestContext,
    component::Root,
    test::{TestEventExt as _, TestInput, TestWindowExt as _},
};
use koushi_gpui_bridge::{Bridge, protocol::TimelineKey};
use koushi_gpui_client::{
    composer::{Composer, ComposerEvent, Format},
    store::Store,
};

fn open(cx: &mut TestAppContext) -> (Entity<Composer>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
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
    let textarea = composer.read(cx).input_state().clone();
    let bounds = window.find(("input", textarea.entity_id())).bounds();
    TestInput::new(gpui_kit::ElementInputHandler::new(bounds, textarea), window)
}

#[gpui_kit::test]
fn enter_that_confirms_an_ime_candidate_never_sends(cx: &mut TestAppContext) {
    let (composer, vcx) = open(cx);
    vcx.update(|window, cx| input(&composer, window, cx).compose_text(None, "にほん", None, cx));
    vcx.update(|window, cx| window.press("enter", cx));
    assert_eq!(composer.read_with(vcx, |c, _| c.submit_attempts()), 0);
    vcx.update(|window, cx| input(&composer, window, cx).commit_text("日本", cx));
    vcx.update(|window, cx| window.press("enter", cx));
    assert_eq!(composer.read_with(vcx, |c, _| c.submit_attempts()), 1);
}

#[gpui_kit::test]
fn shift_enter_makes_a_new_line(cx: &mut TestAppContext) {
    let (composer, vcx) = open(cx);
    vcx.update(|window, cx| input(&composer, window, cx).commit_text("a", cx));
    vcx.update(|window, cx| window.press("shift-enter", cx));
    vcx.update(|window, cx| input(&composer, window, cx).commit_text("b", cx));
    assert_eq!(composer.read_with(vcx, |c, _| c.submit_attempts()), 0);
    assert_eq!(composer.read_with(vcx, |c, cx| c.text(cx)), "a\nb");
}

#[gpui_kit::test]
fn up_in_an_empty_composer_asks_to_edit_the_last_message(cx: &mut TestAppContext) {
    let (composer, vcx) = open(cx);
    let asked = Rc::new(Cell::new(0));
    let seen = asked.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&composer, move |_, ComposerEvent::EditLast, _| {
            seen.set(seen.get() + 1)
        })
        .detach();
    });
    vcx.update(|window, cx| window.press("up", cx));
    assert_eq!(asked.get(), 1);
    vcx.update(|window, cx| input(&composer, window, cx).commit_text("x", cx));
    vcx.update(|window, cx| window.press("up", cx));
    assert_eq!(asked.get(), 1, "Up with text must move the caret instead");
}

fn select_all(vcx: &mut VisualTestContext) {
    vcx.update(|window, cx| window.press("secondary-a", cx));
}

fn mentions_in_document(composer: &Entity<Composer>, vcx: &mut VisualTestContext) -> usize {
    use koushi_gpui_bridge::state::ComposerInline;
    composer.read_with(vcx, |c, cx| {
        koushi_gpui_client::composer::document::to_document(&c.input_state().read(cx).content())
            .inlines
            .iter()
            .filter(|inline| matches!(inline, ComposerInline::Mention { .. }))
            .count()
    })
}

#[gpui_kit::test]
fn a_format_command_is_one_undo_step(cx: &mut TestAppContext) {
    let (composer, vcx) = open(cx);
    vcx.update(|window, cx| input(&composer, window, cx).commit_text("hello", cx));
    select_all(vcx);
    vcx.update(|window, cx| {
        composer.update(cx, |c, cx| c.format(Format::Bold, window, cx));
    });
    assert_eq!(composer.read_with(vcx, |c, cx| c.text(cx)), "**hello**");
    // Bold puts two marks round the text; one undo takes both away.
    vcx.update(|window, cx| window.press("secondary-z", cx));
    assert_eq!(composer.read_with(vcx, |c, cx| c.text(cx)), "hello");
}

#[gpui_kit::test]
fn formatting_across_a_mention_keeps_the_mention(cx: &mut TestAppContext) {
    use gpui_kit::component::input::InputContent;
    use koushi_gpui_bridge::state::MentionTarget;
    let (composer, vcx) = open(cx);
    let token = koushi_gpui_client::composer::document::mention_token(&MentionTarget::User {
        user_id: "@ann:example.invalid".into(),
        display_label: "Ann".into(),
    });
    let content = InputContent::new("hi @Ann there")
        .with_token(3..7, token)
        .expect("a token inside the text");
    vcx.update(|window, cx| {
        composer.update(cx, |c, cx| {
            c.input_state()
                .update(cx, |input, cx| input.set_value(content, window, cx));
        });
    });
    assert_eq!(mentions_in_document(&composer, vcx), 1);

    // The whole line, token included.
    select_all(vcx);
    vcx.update(|window, cx| {
        composer.update(cx, |c, cx| c.format(Format::Bold, window, cx));
    });
    assert_eq!(
        composer.read_with(vcx, |c, cx| c.text(cx)),
        "**hi @Ann there**"
    );
    assert_eq!(
        mentions_in_document(&composer, vcx),
        1,
        "the mention stays a mention"
    );

    // Only the token.
    vcx.update(|window, cx| {
        composer.update(cx, |c, cx| {
            c.input_state()
                .update(cx, |input, cx| input.set_selected_range(5..9, cx));
            c.format(Format::Italic, window, cx);
        });
    });
    assert_eq!(
        composer.read_with(vcx, |c, cx| c.text(cx)),
        "**hi _@Ann_ there**"
    );
    assert_eq!(mentions_in_document(&composer, vcx), 1);
}

#[gpui_kit::test]
fn choosing_a_shortcode_puts_the_emoji_in_the_text(cx: &mut TestAppContext) {
    let (composer, vcx) = open(cx);
    vcx.update(|window, cx| input(&composer, window, cx).commit_text(":tada", cx));
    vcx.update(|window, cx| window.press("enter", cx));
    assert_eq!(composer.read_with(vcx, |c, cx| c.text(cx)), "🎉");
    assert_eq!(
        composer.read_with(vcx, |c, _| c.submit_attempts()),
        0,
        "Enter chose the suggestion instead of sending"
    );
}

#[gpui_kit::test]
fn the_completion_list_leaves_an_ime_composition_alone(cx: &mut TestAppContext) {
    let (composer, vcx) = open(cx);
    vcx.update(|window, cx| input(&composer, window, cx).compose_text(None, ":tada", None, cx));
    assert!(composer.read_with(vcx, |c, cx| c.is_composing(cx)));
    vcx.update(|window, cx| window.press("enter", cx));
    assert_eq!(
        composer.read_with(vcx, |c, cx| c.text(cx)),
        ":tada",
        "Enter belongs to the IME while it composes, not to the list"
    );
    assert_eq!(composer.read_with(vcx, |c, _| c.submit_attempts()), 0);
    vcx.update(|window, cx| input(&composer, window, cx).commit_text(":tada", cx));
    vcx.update(|window, cx| window.press("enter", cx));
    assert_eq!(composer.read_with(vcx, |c, cx| c.text(cx)), "🎉");
}
