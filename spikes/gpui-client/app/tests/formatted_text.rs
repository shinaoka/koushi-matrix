//! Formatted message text drawn as Koushi's timeline shows it (#2791).

extern crate gpui_kit as gpui;

use std::sync::Arc;

use gpui_kit::{
    AppContext as _, Entity, ParentElement as _, Render, Styled as _, TestAppContext,
    VisualTestContext, Window,
    base::test_support::{TextSnapshot, texts},
    component::Root,
    div, px,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    protocol::{
        AccountKey, TimelineEvent, TimelineGeneration, TimelineItem, TimelineItemId, TimelineKey,
    },
    state::AppState,
};
use koushi_gpui_client::{
    media::{MediaCache, MediaState, Variant},
    store::{Store, StoreEvent},
    timeline_view::TimelineView,
};
use koushi_state::build_formatted_message_draft;

struct Frame {
    timeline: Entity<TimelineView>,
}

impl Render for Frame {
    fn render(
        &mut self,
        _: &mut Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        div()
            .w(px(800.))
            .h(px(600.))
            .flex()
            .child(self.timeline.clone())
    }
}

fn event_id(n: u32) -> String {
    format!("$e{n}:example.invalid")
}

/// A message body as Core sends it: the plain body and the formatted HTML
/// built by the composer's own shortcut formatter.
fn formatted(body: &str) -> serde_json::Value {
    let draft = build_formatted_message_draft(body, Default::default());
    let html = draft.formatted_body.unwrap_or_else(|| body.to_owned());
    serde_json::json!({
        "html": html,
        "plain_text": body,
        "code_blocks": [],
    })
}

fn message(n: u32, extra: serde_json::Value) -> TimelineItem {
    let mut value = serde_json::json!({
        "id": TimelineItemId::Event { event_id: event_id(n) },
        "sender": "@member:example.invalid",
        "sender_label": "Member",
        "body": format!("Message {n}"),
        "timestamp_ms": 1_700_000_000_000u64 + u64::from(n) * 60_000,
        "in_reply_to_event_id": null,
        "can_react": true,
    });
    value
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    serde_json::from_value(value).unwrap()
}

fn open_with_media<'a>(
    cx: &'a mut TestAppContext,
    tag: &str,
    items: Vec<TimelineItem>,
    seed_media: impl FnOnce(&mut MediaCache, &mut gpui_kit::Context<MediaCache>),
) -> &'a mut VisualTestContext {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!(
        "koushi-gpui-formatted-{tag}-{}",
        std::process::id()
    ));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(AppState::default()))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    cx.run_until_parked();
    let media = cx.new(|cx| {
        let mut cache = MediaCache::new(store.clone());
        seed_media(&mut cache, cx);
        cache
    });
    let key = TimelineKey::room(
        AccountKey("@me:example.invalid".into()),
        "!room:example.invalid",
    );
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let timeline =
            cx.new(|cx| TimelineView::new(store.clone(), media.clone(), key.clone(), cx));
        Root::new(cx.new(|_| Frame { timeline }), window, cx)
    });
    vcx.update(|window, cx| {
        store.update(cx, |_, cx| {
            cx.emit(StoreEvent::Timeline(TimelineEvent::InitialItems {
                request_id: None,
                cause_request_id: None,
                key,
                actor_generation: 1,
                generation: TimelineGeneration(1),
                items,
            }))
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    vcx
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    tag: &str,
    items: Vec<TimelineItem>,
) -> &'a mut VisualTestContext {
    open_with_media(cx, tag, items, |_, _| {})
}

fn visible_texts(vcx: &mut VisualTestContext) -> Vec<TextSnapshot> {
    vcx.update(|window, _| {
        texts(window)
            .into_iter()
            .filter(|line| line.visible())
            .collect()
    })
}

fn painted(vcx: &mut VisualTestContext, needle: &str) -> TextSnapshot {
    let all = visible_texts(vcx);
    let found = all
        .iter()
        .find(|line| line.text().contains(needle))
        .cloned();
    found.unwrap_or_else(|| {
        panic!(
            "no painted text contains {needle:?}; painted {:?}",
            all.iter()
                .map(|line| (line.text(), line.bounds()))
                .collect::<Vec<_>>()
        )
    })
}

fn assert_above(vcx: &mut VisualTestContext, upper: &str, lower: &str) {
    let upper_line = painted(vcx, upper);
    let lower_line = painted(vcx, lower);
    assert!(
        upper_line.bounds().top() < lower_line.bounds().top(),
        "{upper:?} ({:?}) must be drawn above {lower:?} ({:?})",
        upper_line.bounds(),
        lower_line.bounds()
    );
}

#[gpui_kit::test]
fn an_edited_message_can_mix_dollar_tex_and_marked_math(cx: &mut TestAppContext) {
    let body = r"Check $ \ket{u} = a_2 Q^2 \ket{v} $. Compare $ \ket{v} $ with $z^3$.";
    let html = body.replace(
        "$z^3$",
        r#"<span data-mx-maths="z^3"><code>z^3</code></span>"#,
    );
    let mixed = serde_json::json!({ "html": html, "plain_text": body, "code_blocks": [] });
    let edit = |n, contents| {
        message(
            n,
            serde_json::json!({
                "body": body, "is_edited": true, "formatted": contents,
            }),
        )
    };
    let vcx = open(
        cx,
        "mixed-math",
        vec![edit(1, formatted(body)), edit(2, mixed)],
    );
    let lines = visible_texts(vcx);
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.text().contains("Compare"))
            .count(),
        2
    );
    assert!(
        lines.iter().all(|line| !line.text().contains(['$', '\\'])),
        "the message still shows inline TeX source"
    );
}

#[gpui_kit::test]
fn text_before_a_list_is_shown(cx: &mut TestAppContext) {
    let body = "A-text\n- A-item 1\n- A-item 2";
    let item = message(
        1,
        serde_json::json!({ "body": body, "formatted": formatted(body) }),
    );
    let vcx = open(cx, "before-list", vec![item]);
    painted(vcx, "A-text");
    painted(vcx, "A-item 1");
    painted(vcx, "A-item 2");
    assert_above(vcx, "A-text", "A-item 1");
}

#[gpui_kit::test]
fn text_before_a_quote_stays_outside_the_quote_box(cx: &mut TestAppContext) {
    let body = "B-text\n> B-quote";
    let item = message(
        1,
        serde_json::json!({ "body": body, "formatted": formatted(body) }),
    );
    let vcx = open(cx, "before-quote", vec![item]);
    let text = painted(vcx, "B-text");
    let quote = painted(vcx, "B-quote");
    assert!(
        text.bounds().top() < quote.bounds().top(),
        "B-text ({:?}) must stand above B-quote ({:?})",
        text.bounds(),
        quote.bounds()
    );
    assert!(
        text.bounds().left() + px(4.) < quote.bounds().left(),
        "B-text ({:?}) must stand outside the quote box, whose text starts at {:?}",
        text.bounds(),
        quote.bounds()
    );
}

#[gpui_kit::test]
fn a_quote_with_a_bold_word_and_a_second_line_stays_one_line_per_quoted_line(
    cx: &mut TestAppContext,
) {
    let body = "> C-one **C-two** C-three\n> C-second line";
    let item = message(
        1,
        serde_json::json!({ "body": body, "formatted": formatted(body) }),
    );
    let vcx = open(cx, "quote-lines", vec![item]);
    let quote = painted(vcx, "C-one");
    let text = quote.text();
    assert!(
        text.contains("C-one C-two C-three\nC-second line"),
        "the quoted text must be one paragraph with two lines: {text:?}"
    );
}

#[gpui_kit::test]
fn a_quote_with_a_link_and_a_second_line_stays_one_line_per_quoted_line(cx: &mut TestAppContext) {
    let body = "> C-one [C-link](https://example.invalid/) C-three\n> C-second line";
    let draft = build_formatted_message_draft(body, Default::default());
    let html = draft.formatted_body.expect("a formatted quote");
    assert!(html.contains("<a href="), "{html}");
    let item = message(
        1,
        serde_json::json!({ "body": body, "formatted": formatted(body) }),
    );
    let vcx = open(cx, "quote-link", vec![item]);
    let quote = painted(vcx, "C-one");
    let text = quote.text();
    assert!(
        text.contains("C-one C-link C-three\nC-second line"),
        "the linked quoted text must be one paragraph with two lines: {text:?}"
    );
}

#[gpui_kit::test]
fn a_quote_with_a_bare_url_and_a_second_line_stays_one_line_per_quoted_line(
    cx: &mut TestAppContext,
) {
    let body = "> C-one https://example.invalid/ C-three\n> C-second line";
    let item = message(
        1,
        serde_json::json!({ "body": body, "formatted": formatted(body) }),
    );
    let vcx = open(cx, "quote-bare-url", vec![item]);
    let quote = painted(vcx, "C-one");
    let text = quote.text();
    assert!(
        text.contains("C-one https://example.invalid/ C-three\nC-second line"),
        "the quoted bare URL text must be one paragraph with two lines: {text:?}"
    );
}

#[gpui_kit::test]
fn a_space_at_the_end_of_a_bold_word_is_kept(cx: &mut TestAppContext) {
    let body = "**D-one **D-two";
    let item = message(
        1,
        serde_json::json!({ "body": body, "formatted": formatted(body) }),
    );
    let vcx = open(cx, "bold-space", vec![item]);
    let all = visible_texts(vcx);
    let mut pieces: Vec<_> = all
        .iter()
        .filter(|line| line.text().contains("D-one") || line.text().contains("D-two"))
        .cloned()
        .collect();
    pieces.sort_by(|a, b| {
        a.bounds()
            .left()
            .partial_cmp(&b.bounds().left())
            .expect("finite bounds")
    });
    assert!(!pieces.is_empty(), "D-one and D-two are drawn");
    let joined: String = pieces.iter().map(|line| line.text()).collect();
    assert!(
        joined.contains("D-one D-two"),
        "the space between the words must be kept: {joined:?} from {:?}",
        pieces
            .iter()
            .map(|line| (line.text(), line.bounds()))
            .collect::<Vec<_>>()
    );
}

#[gpui_kit::test]
fn a_table_with_an_empty_cell_keeps_values_under_their_columns(cx: &mut TestAppContext) {
    let html = "<table><tr><th>E-1</th><th>E-2</th><th>E-3</th></tr><tr><td></td><td>value 2</td><td>value 3</td></tr></table>";
    let item = message(
        1,
        serde_json::json!({
            "body": "E table",
            "formatted": { "html": html, "plain_text": "E table", "code_blocks": [] },
        }),
    );
    let vcx = open(cx, "empty-cell", vec![item]);
    let (e1, e2, e3) = (
        painted(vcx, "E-1"),
        painted(vcx, "E-2"),
        painted(vcx, "E-3"),
    );
    let (v2, v3) = (painted(vcx, "value 2"), painted(vcx, "value 3"));
    assert!(
        (v2.bounds().left() - e2.bounds().left()).abs() <= px(4.),
        "value 2 ({:?}) must stay under E-2 ({:?}), not E-1 ({:?})",
        v2.bounds(),
        e2.bounds(),
        e1.bounds()
    );
    assert!(
        (v3.bounds().left() - e3.bounds().left()).abs() <= px(4.),
        "value 3 ({:?}) must stay under E-3 ({:?})",
        v3.bounds(),
        e3.bounds()
    );
}

#[gpui_kit::test]
fn paragraphs_and_lists_in_a_table_cell_stay_apart(cx: &mut TestAppContext) {
    let html = "<table><tr><th>F-1</th><th>F-2</th></tr><tr><td><p>F-one</p><p>F-two</p></td><td>F-three</td></tr></table>";
    let item = message(
        1,
        serde_json::json!({
            "body": "F table",
            "formatted": { "html": html, "plain_text": "F table", "code_blocks": [] },
        }),
    );
    let vcx = open(cx, "cell-paragraphs", vec![item]);
    let cell = painted(vcx, "F-one");
    let text = cell.text();
    assert!(
        text.contains("F-one\nF-two"),
        "the cell's paragraphs must stay on separate lines: {text:?}"
    );
    let f3 = painted(vcx, "F-three");
    let header2 = painted(vcx, "F-2");
    assert!(
        (f3.bounds().left() - header2.bounds().left()).abs() <= px(4.),
        "F-three ({:?}) must stay under F-2 ({:?})",
        f3.bounds(),
        header2.bounds()
    );

    let list_html = "<table><tr><th>G-1</th><th>G-2</th></tr><tr><td><ul><li>G-one</li><li>G-two</li></ul></td><td>G-three</td></tr></table>";
    let list_item = message(
        2,
        serde_json::json!({
            "body": "G table",
            "formatted": { "html": list_html, "plain_text": "G table", "code_blocks": [] },
        }),
    );
    let vcx = open(cx, "cell-list", vec![list_item]);
    let cell = painted(vcx, "G-one");
    let text = cell.text();
    assert!(
        text.contains("G-one\nG-two"),
        "the cell's list items must stay on separate lines: {text:?}"
    );
}

#[gpui_kit::test]
fn text_before_a_list_is_shown_in_an_emote(cx: &mut TestAppContext) {
    let body = "A-text\n- A-item 1\n- A-item 2";
    let item = message(
        1,
        serde_json::json!({
            "message_kind": "emote",
            "body": body,
            "formatted": formatted(body),
        }),
    );
    let vcx = open(cx, "emote-list", vec![item]);
    let all = visible_texts(vcx);
    let shown: Vec<_> = all.iter().map(|line| line.text()).collect();
    assert!(
        shown.iter().any(|text| text.contains("A-text")),
        "A-text must be shown in an emote: {shown:?}"
    );
    assert!(
        shown.iter().any(|text| text.contains("A-item 1")),
        "the list must be shown in an emote: {shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|text| text.contains('*') && text.contains("Member")),
        "the sender's name must be shown in the emote body: {shown:?}"
    );
    assert_above(vcx, "A-text", "A-item 1");
}

#[gpui_kit::test]
fn text_before_a_list_is_shown_in_an_image_caption(cx: &mut TestAppContext) {
    let body = "A-text\n- A-item 1\n- A-item 2";
    let item = message(
        1,
        serde_json::json!({
            "body": body,
            "formatted": formatted(body),
            "media": {
                "kind": "Image",
                "filename": "photo.png",
                "source": {
                    "mxc_uri": "mxc://example.invalid/photo",
                    "encrypted": false,
                    "encryption_version": null,
                },
                "mimetype": "image/png",
                "size": 100,
                "width": 10,
                "height": 10,
                "thumbnail": null,
            },
        }),
    );
    let vcx = open_with_media(cx, "caption-list", vec![item], |media, cx| {
        media.answer(&event_id(1), Variant::Original, MediaState::Failed, cx);
    });
    painted(vcx, "A-text");
    painted(vcx, "A-item 1");
    assert_above(vcx, "A-text", "A-item 1");
}

#[gpui_kit::test]
fn text_before_a_list_is_shown_in_a_thread_reply(cx: &mut TestAppContext) {
    let body = "A-text\n- A-item 1\n- A-item 2";
    let item = message(
        2,
        serde_json::json!({
            "thread_root": event_id(1),
            "body": body,
            "formatted": formatted(body),
        }),
    );
    let vcx = open(cx, "thread-list", vec![item]);
    assert!(vcx.debug_bounds("row-thread").is_some());
    painted(vcx, "A-text");
    painted(vcx, "A-item 1");
    assert_above(vcx, "A-text", "A-item 1");
}
