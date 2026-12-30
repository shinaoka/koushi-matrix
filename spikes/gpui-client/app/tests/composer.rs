extern crate gpui_kit as gpui;

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    AppContext as _, Entity, TestAppContext, VisualTestContext,
    component::Root,
    test::{TestInput, TestWindowExt as _},
};
use koushi_gpui_bridge::{Bridge, protocol::TimelineKey};
use koushi_gpui_client::{
    composer::{Composer, ComposerEvent, Format},
    store::Store,
};

fn field(
    composer: &Entity<Composer>,
    cx: &gpui_kit::App,
) -> Entity<koushi_gpui_client::composer::field::MessageField> {
    composer.read(cx).field().clone()
}

fn open(cx: &mut TestAppContext) -> (Entity<Composer>, &mut VisualTestContext) {
    open_with(cx, |_| {})
}

fn open_with(
    cx: &mut TestAppContext,
    setup: impl FnOnce(&mut koushi_gpui_bridge::state::AppState),
) -> (Entity<Composer>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-composer-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    // Core runs on its own threads; a receiver that nothing wakes keeps the
    // test scheduler deterministic.
    drop(rx);
    let mut state = bridge.snapshot();
    setup(&mut state);
    let msgs = futures::stream::iter(vec![koushi_gpui_bridge::BridgeMsg::State(
        std::sync::Arc::new(state),
    )]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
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
        koushi_gpui_client::composer::document::to_document(
            &c.field().read(cx).input().read(cx).content(),
        )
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
        field(&composer, cx).update(cx, |c, cx| c.format(Format::Bold, window, cx));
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
            c.field()
                .read(cx)
                .input()
                .clone()
                .update(cx, |input, cx| input.set_value(content, window, cx));
        });
    });
    assert_eq!(mentions_in_document(&composer, vcx), 1);

    // The whole line, token included.
    select_all(vcx);
    vcx.update(|window, cx| {
        field(&composer, cx).update(cx, |c, cx| c.format(Format::Bold, window, cx));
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
            c.field()
                .read(cx)
                .input()
                .clone()
                .update(cx, |input, cx| input.set_selected_range(5..9, cx));
            c.field()
                .clone()
                .update(cx, |c, cx| c.format(Format::Italic, window, cx));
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

#[gpui_kit::test]
fn the_list_button_marks_every_selected_line_once(cx: &mut TestAppContext) {
    let (composer, vcx) = open(cx);
    vcx.update(|window, cx| input(&composer, window, cx).commit_text("a\n- b\nc", cx));
    select_all(vcx);
    vcx.update(|window, cx| {
        field(&composer, cx).update(cx, |c, cx| c.format(Format::List, window, cx))
    });
    assert_eq!(composer.read_with(vcx, |c, cx| c.text(cx)), "- a\n- b\n- c");
}

#[gpui_kit::test]
fn escape_leaves_the_preview_and_keeps_the_text(cx: &mut TestAppContext) {
    let (composer, vcx) = open(cx);
    vcx.update(|window, cx| input(&composer, window, cx).commit_text("**hi**", cx));
    vcx.update(|window, cx| field(&composer, cx).update(cx, |c, cx| c.toggle_preview(window, cx)));
    assert!(composer.read_with(vcx, |c, cx| c.field().read(cx).previewing()));
    vcx.update(|window, cx| window.press("escape", cx));
    assert!(!composer.read_with(vcx, |c, cx| c.field().read(cx).previewing()));
    assert_eq!(composer.read_with(vcx, |c, cx| c.text(cx)), "**hi**");
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..3 {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }
}

#[gpui_kit::test]
fn a_custom_emoji_of_a_pack_shows_as_a_chip(cx: &mut TestAppContext) {
    let (composer, vcx) = open_with(cx, |state| {
        state.image_packs = serde_json::from_value(serde_json::json!({
            "account_pack": {
                "scope": {"kind": "account"},
                "images": {"party": {"url": "mxc://example.invalid/party", "body": "party"}},
            },
        }))
        .unwrap();
    });
    settle(vcx);
    vcx.update(|window, cx| input(&composer, window, cx).commit_text("hi :party: and :nope:", cx));
    settle(vcx);
    assert_eq!(
        composer.read_with(vcx, |c, cx| c.field().read(cx).resolved_emoji_codes(cx)),
        vec!["party".to_owned()]
    );
    vcx.update(|window, _| {
        window.find("composer-resolved-emojis");
    });
}

#[gpui_kit::test]
fn a_custom_emoji_is_completed_and_the_packs_are_asked_for(cx: &mut TestAppContext) {
    let (composer, vcx) = open_with(cx, |state| {
        state.image_packs = serde_json::from_value(serde_json::json!({
            "account_pack": {
                "scope": {"kind": "account"},
                "images": {"party": {"url": "mxc://example.invalid/party", "body": "party"}},
            },
        }))
        .unwrap();
    });
    vcx.update(|window, cx| input(&composer, window, cx).commit_text(":par", cx));
    settle(vcx);
    assert!(composer.read_with(vcx, |c, cx| c.field().read(cx).asked_image_packs()));
    vcx.update(|window, cx| window.press("enter", cx));
    assert_eq!(composer.read_with(vcx, |c, cx| c.text(cx)), ":party:");
}

#[gpui_kit::test]
fn a_colon_inside_a_word_opens_no_completion(cx: &mut TestAppContext) {
    let (composer, vcx) = open(cx);
    vcx.update(|window, cx| input(&composer, window, cx).commit_text("nobody:tada", cx));
    settle(vcx);
    assert!(!composer.read_with(vcx, |c, cx| c.field().read(cx).asked_image_packs()));
}

#[gpui_kit::test]
fn the_preview_draws_a_formula_and_leaving_keeps_the_draft(cx: &mut TestAppContext) {
    let (composer, vcx) = open(cx);
    let draft = "energy $x^2$ here";
    vcx.update(|window, cx| input(&composer, window, cx).commit_text(draft, cx));
    vcx.update(|window, cx| {
        field(&composer, cx).update(cx, |c, cx| c.toggle_preview(window, cx));
    });
    settle(vcx);
    assert!(composer.read_with(vcx, |c, cx| c.field().read(cx).previewing()));
    let html = composer
        .read_with(vcx, |c, cx| c.field().read(cx).preview_html())
        .expect("formatted");
    assert!(html.contains("data-mx-maths"), "{html}");
    // The shared text function turns the formula into a picture.
    let drawn = koushi_gpui_client::math::formulas(&html, 16., 0x111111);
    assert!(drawn.contains("<img src=\"koushi-tex:"), "{drawn}");
    vcx.update(|window, _| {
        window.find("composer-preview");
    });
    vcx.update(|window, cx| window.press("escape", cx));
    settle(vcx);
    assert!(!composer.read_with(vcx, |c, cx| c.field().read(cx).previewing()));
    assert_eq!(composer.read_with(vcx, |c, cx| c.text(cx)), draft);
}

#[gpui_kit::test]
fn the_preview_shows_text_before_a_list(cx: &mut TestAppContext) {
    let (composer, vcx) = open(cx);
    let draft = "A-text\n- A-item 1\n- A-item 2";
    vcx.update(|window, cx| {
        input(&composer, window, cx).commit_text(draft, cx);
    });
    vcx.update(|window, cx| {
        field(&composer, cx).update(cx, |c, cx| c.toggle_preview(window, cx));
    });
    settle(vcx);
    assert!(composer.read_with(vcx, |c, cx| c.field().read(cx).previewing()));
    let shown: Vec<_> = vcx.update(|window, _| {
        gpui_kit::base::test_support::texts(window)
            .into_iter()
            .filter(|line| line.visible())
            .map(|line| (line.text().to_string(), line.bounds()))
            .collect()
    });
    let find = |needle: &str| {
        shown
            .iter()
            .find(|(text, _)| text.contains(needle))
            .unwrap_or_else(|| panic!("no preview text contains {needle:?}: {shown:?}"))
    };
    let text = find("A-text");
    let item = find("A-item 1");
    assert!(
        text.1.top() < item.1.top(),
        "A-text ({:?}) must be drawn above the list ({:?})",
        text.1,
        item.1
    );
}

#[gpui_kit::test]
fn dragging_a_selection_in_the_preview_keeps_it_open(cx: &mut TestAppContext) {
    use gpui_kit::{MouseButton, point, px};
    let (composer, vcx) = open(cx);
    vcx.update(|window, cx| input(&composer, window, cx).commit_text("some words to select", cx));
    vcx.update(|window, cx| {
        field(&composer, cx).update(cx, |c, cx| c.toggle_preview(window, cx));
    });
    settle(vcx);
    let bounds = vcx.update(|window, _| window.find("composer-preview").bounds());
    let from = point(bounds.origin.x + px(20.), bounds.origin.y + px(20.));
    let to = point(from.x + px(80.), from.y);
    vcx.simulate_mouse_down(from, MouseButton::Left, Default::default());
    vcx.simulate_mouse_move(to, MouseButton::Left, Default::default());
    vcx.simulate_mouse_up(to, MouseButton::Left, Default::default());
    settle(vcx);
    assert!(
        composer.read_with(vcx, |c, cx| c.field().read(cx).previewing()),
        "a drag selection must not leave the preview"
    );
    // A plain click, with no drag, leaves as the shipped pane does.
    vcx.simulate_click(from, Default::default());
    settle(vcx);
    assert!(!composer.read_with(vcx, |c, cx| c.field().read(cx).previewing()));
}
