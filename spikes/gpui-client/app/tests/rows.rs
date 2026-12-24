//! What a message row shows and what its parts ask for.

extern crate gpui_kit as gpui;

use std::{cell::RefCell, rc::Rc, sync::Arc};

use gpui_kit::{
    AppContext as _, Bounds, Context, Entity, IntoElement, ParentElement as _, Pixels, Render,
    Styled as _, TestAppContext, VisualTestContext, Window, component::Root, div, px,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    protocol::{
        AccountKey, TimelineEvent, TimelineGeneration, TimelineItem, TimelineItemId, TimelineKey,
    },
    state::AppState,
};
use koushi_gpui_client::{
    media::MediaCache,
    row::RowEvent,
    store::{Store, StoreEvent},
    timeline_view::TimelineView,
};

struct Frame(Entity<TimelineView>);

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(800.)).h(px(600.)).flex().child(self.0.clone())
    }
}

fn event_id(n: u32) -> String {
    format!("$e{n}:example.invalid")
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

struct Room {
    events: Rc<RefCell<Vec<RowEvent>>>,
    _dir: std::path::PathBuf,
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    tag: &str,
    items: Vec<TimelineItem>,
) -> (Room, &'a mut VisualTestContext) {
    open_as(cx, tag, AppState::default(), items)
}

fn open_as<'a>(
    cx: &'a mut TestAppContext,
    tag: &str,
    state: AppState,
    items: Vec<TimelineItem>,
) -> (Room, &'a mut VisualTestContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-rows-{tag}-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir.clone()).unwrap();
    drop(rx);
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    cx.run_until_parked();
    let media = cx.new(|_| MediaCache::new(store.clone()));
    let key = TimelineKey::room(
        AccountKey("@me:example.invalid".into()),
        "!room:example.invalid",
    );
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut subscription = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let timeline = cx.new(|cx| TimelineView::new(store.clone(), media, key.clone(), cx));
        let seen = events.clone();
        subscription = Some(cx.subscribe(&timeline, move |_, _, event: &RowEvent, _| {
            seen.borrow_mut().push(event.clone())
        }));
        let frame = cx.new(|_| Frame(timeline));
        Root::new(frame, window, cx)
    });
    std::mem::forget(subscription);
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
    (Room { events, _dir: dir }, vcx)
}

fn bounds(vcx: &mut VisualTestContext, name: &'static str) -> Bounds<Pixels> {
    vcx.debug_bounds(name)
        .unwrap_or_else(|| panic!("{name} is not drawn"))
}

fn click(vcx: &mut VisualTestContext, name: &'static str) {
    let at = bounds(vcx, name).center();
    vcx.simulate_click(at, Default::default());
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
}

#[gpui_kit::test]
fn a_thread_reply_is_tinted_and_names_its_origin(cx: &mut TestAppContext) {
    let root = message(1, serde_json::json!({}));
    let reply = message(2, serde_json::json!({ "thread_root": event_id(1) }));
    let (_room, vcx) = open(cx, "thread", vec![root, reply]);
    assert!(
        vcx.debug_bounds("row-thread").is_some(),
        "the reply is tinted"
    );
    assert!(
        vcx.debug_bounds("thread-origin").is_some(),
        "with its origin line"
    );
    // The root, and a message outside any thread, are not.
    assert!(vcx.debug_bounds("row").is_some());
}

#[gpui_kit::test]
fn a_reply_quote_asks_to_show_the_original(cx: &mut TestAppContext) {
    let target = message(1, serde_json::json!({}));
    let reply = message(
        2,
        serde_json::json!({
            "in_reply_to_event_id": event_id(1),
            "reply_quote": {
                "event_id": event_id(1),
                "sender": "@member:example.invalid",
                "sender_label": "Member",
                "body_preview": "Message 1",
                "state": "ready",
                "can_open": true,
            },
        }),
    );
    let (room, vcx) = open(cx, "quote", vec![target, reply]);
    click(vcx, "reply-quote");
    let events = room.events.borrow();
    assert!(
        matches!(events.as_slice(), [RowEvent::Reveal { event_id: e }] if *e == event_id(1)),
        "{} events",
        events.len()
    );
}

#[gpui_kit::test]
fn a_reaction_pill_shows_whether_it_is_mine(cx: &mut TestAppContext) {
    let reactions = serde_json::json!([
        { "key": "👍", "count": 2, "reacted_by_me": true, "my_reaction_event_id": "$r",
          "sender_preview": [] },
        { "key": "🎉", "count": 1, "reacted_by_me": false, "my_reaction_event_id": null,
          "sender_preview": [] },
    ]);
    let (_room, vcx) = open(
        cx,
        "reactions",
        vec![message(1, serde_json::json!({ "reactions": reactions }))],
    );
    assert!(vcx.debug_bounds("reaction-own-👍").is_some());
    assert!(vcx.debug_bounds("reaction-other-🎉").is_some());
    assert!(vcx.debug_bounds("reaction-own-🎉").is_none());
}

fn markdown(n: u32, version: serde_json::Value) -> TimelineItem {
    message(
        n,
        serde_json::json!({
            "body": "plan.md",
            "media": {
                "kind": "File",
                "filename": "plan.md",
                "source": { "mxc_uri": "mxc://example.invalid/a", "encrypted": false,
                            "encryption_version": null },
                "mimetype": "text/markdown",
                "size": 40,
                "width": null, "height": null, "thumbnail": null,
                "document_version": version,
            },
        }),
    )
}

#[gpui_kit::test]
fn a_markdown_card_opens_the_document_and_the_diff(cx: &mut TestAppContext) {
    let first = markdown(1, serde_json::Value::Null);
    let second = markdown(
        2,
        serde_json::json!({ "version": 2, "previous_event_id": event_id(1) }),
    );
    let (room, vcx) = open(cx, "markdown", vec![first, second]);
    click(vcx, "file-open");
    click(vcx, "file-diff");
    let events = room.events.borrow();
    assert!(matches!(
        &events[0],
        RowEvent::OpenDocument { filename, .. } if filename == "plan.md"
    ));
    assert!(matches!(
        &events[1],
        RowEvent::OpenDocumentDiff {
            previous_version: 1,
            current_version: 2,
            previous_event_id,
            current_event_id,
            ..
        } if *previous_event_id == event_id(1) && *current_event_id == event_id(2)
    ));
}

const FORMULA: &str = r#"Energy: <span data-mx-maths="E=mc^2"><code>E=mc^2</code></span>"#;

#[gpui_kit::test]
fn a_formula_in_a_message_becomes_a_picture_in_the_line(cx: &mut TestAppContext) {
    let formula = message(
        1,
        serde_json::json!({
            "body": "Energy: $E=mc^2$",
            "formatted": { "html": FORMULA, "plain_text": "Energy: $E=mc^2$", "code_blocks": [] },
        }),
    );
    let (_room, vcx) = open(cx, "formula", vec![formula]);
    assert!(bounds(vcx, "row-body").size.height > px(10.));
    let typeset = koushi_gpui_client::math::formulas(FORMULA, 16., 0);
    assert!(
        typeset.contains("<img") && !typeset.contains("data-mx-maths"),
        "{typeset}"
    );
    assert!(typeset.contains("align=\"middle\""), "on the baseline");
}

#[gpui_kit::test]
fn a_code_block_copies_its_code_to_the_clipboard(cx: &mut TestAppContext) {
    let code = message(
        1,
        serde_json::json!({
            "body": "x",
            "formatted": {
                "html": "<pre><code class=\"language-rust\">fn main() {}</code></pre>",
                "plain_text": "x",
                "code_blocks": [],
            },
        }),
    );
    let (_room, vcx) = open(cx, "copy", vec![code]);
    click(vcx, "code-copy");
    let copied = vcx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref().map(str::trim), Some("fn main() {}"));
}

fn failed(n: u32, reason: &str) -> TimelineItem {
    serde_json::from_value(serde_json::json!({
        "id": TimelineItemId::Transaction { transaction_id: format!("txn-{n}") },
        "sender": "@me:example.invalid",
        "sender_label": "Me",
        "body": "This one failed",
        "timestamp_ms": 1_700_000_000_000u64,
        "in_reply_to_event_id": null,
        "send_state": { "kind": "notSent", "reason": reason },
    }))
    .unwrap()
}

#[gpui_kit::test]
fn a_failed_message_offers_retry_and_remove_when_retrying_can_help(cx: &mut TestAppContext) {
    let (_room, vcx) = open(cx, "failed", vec![failed(1, "recoverable")]);
    assert!(vcx.debug_bounds("send-retry").is_some());
    assert!(vcx.debug_bounds("send-remove").is_some());
    // Both only ask Core; neither may touch the row itself.
    click(vcx, "send-retry");
    click(vcx, "send-remove");
}

#[gpui_kit::test]
fn a_message_that_can_never_be_sent_can_only_be_removed(cx: &mut TestAppContext) {
    let (_room, vcx) = open(cx, "unrecoverable", vec![failed(2, "unrecoverable")]);
    assert!(vcx.debug_bounds("send-retry").is_none());
    assert!(vcx.debug_bounds("send-remove").is_some());
}

#[gpui_kit::test]
fn a_deleted_thread_root_keeps_its_thread_pill_as_shipped(cx: &mut TestAppContext) {
    let root = message(
        1,
        serde_json::json!({
            "is_redacted": true,
            "body": "Unable to decrypt message",
            "message_kind": "notice",
            "notice_i18n": { "key": "timeline.notice.unableToDecrypt" },
            "thread_summary": { "reply_count": 2, "latest_event_id": null, "latest_sender": null,
                "latest_body_preview": null, "latest_timestamp_ms": null },
        }),
    );
    let (_room, vcx) = open(cx, "deleted-root", vec![root]);
    assert!(vcx.debug_bounds("thread-summary").is_some());
}

fn undecryptable(n: u32, reason: &str) -> TimelineItem {
    message(
        n,
        serde_json::json!({
            "body": "Unable to decrypt message",
            "message_kind": "notice",
            "notice_i18n": { "key": "timeline.notice.unableToDecrypt" },
            "unable_to_decrypt": { "session_id": null, "reason": reason,
                "can_request_keys": false, "recovery_stage": null, "recovery_guidance": null }
        }),
    )
}

#[gpui_kit::test]
fn a_message_without_its_key_leads_to_the_import_from_element(cx: &mut TestAppContext) {
    let mut state = AppState::default();
    state.session = serde_json::from_value(serde_json::json!({
        "Ready": {
            "homeserver": "https://hs.example.invalid",
            "user_id": "@me:example.invalid",
            "device_id": "DEVICE1",
        }
    }))
    .unwrap();
    let items = vec![undecryptable(1, "missingRoomKey")];
    let (_room, vcx) = open_as(cx, "import", state, items);
    click(vcx, "import-keys");
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    assert!(vcx.debug_bounds("migration").is_some());
}

#[gpui_kit::test]
fn a_broken_message_does_not_promise_that_keys_help(cx: &mut TestAppContext) {
    let (_room, vcx) = open(cx, "broken", vec![undecryptable(1, "malformed")]);
    assert!(vcx.debug_bounds("import-keys").is_none());
}

/// How high one message is drawn.
fn height(
    cx: &mut TestAppContext,
    tag: &str,
    compact: bool,
    item: TimelineItem,
    read: bool,
) -> f32 {
    let mut state = AppState::default();
    state.settings.values.appearance.density =
        serde_json::from_value(serde_json::json!(if compact {
            "compact"
        } else {
            "default"
        }))
        .unwrap();
    if read {
        let room = state
            .live_signals
            .rooms
            .entry("!room:example.invalid".into());
        room.or_default().receipts_by_event.insert(
            event_id(1),
            serde_json::from_value(serde_json::json!({
                "readers": [{ "user_id": "@reader:example.invalid", "display_name": "Reader",
                              "avatar": null, "timestamp_ms": null }],
                "total_count": 1,
                "overflow_count": 0,
            }))
            .unwrap(),
        );
    }
    let (_room, vcx) = open_as(cx, tag, state, vec![item]);
    f32::from(bounds(vcx, "row").size.height)
}

#[gpui_kit::test]
fn a_message_keeps_its_height_when_it_is_sent_read_or_reacted_to(cx: &mut TestAppContext) {
    let own = |id: TimelineItemId, state: &str| {
        message(
            1,
            serde_json::json!({ "id": id, "send_state": { "kind": state } }),
        )
    };
    let going = || {
        own(
            TimelineItemId::Transaction {
                transaction_id: "txn-1".into(),
            },
            "sending",
        )
    };
    let event = || TimelineItemId::Event {
        event_id: event_id(1),
    };
    let plain = height(
        cx,
        "h-plain",
        false,
        message(1, serde_json::json!({})),
        false,
    );
    assert_eq!(height(cx, "h-sending", false, going(), false), plain);
    assert_eq!(
        height(cx, "h-sent", false, own(event(), "sent"), false),
        plain
    );
    assert_eq!(
        height(cx, "h-read", false, message(1, serde_json::json!({})), true),
        plain
    );
    let reacted = message(
        1,
        serde_json::json!({ "reactions": [
            { "key": "👍", "count": 1, "reacted_by_me": true, "my_reaction_event_id": "$r",
              "sender_preview": [] },
        ] }),
    );
    assert_eq!(height(cx, "h-reacted", false, reacted, true), plain);

    // Compact keeps no room under a message, but sending does not move it.
    let plain = height(
        cx,
        "h-compact",
        true,
        message(1, serde_json::json!({})),
        false,
    );
    assert_eq!(height(cx, "h-compact-sending", true, going(), false), plain);
}

const BARE_URL: &str = "https://example.invalid/docs/123";

#[gpui_kit::test]
fn a_bare_https_url_in_a_thread_reply_opens_only_the_url(cx: &mut TestAppContext) {
    let text = format!("{BARE_URL} See details");
    let reply = message(
        2,
        serde_json::json!({
            "thread_root": event_id(1),
            "body": text,
            "link_ranges": [{ "start_utf16": 0, "end_utf16": BARE_URL.len(), "url": BARE_URL }],
        }),
    );
    let (_room, vcx) = open(cx, "bare-url-thread-reply", vec![reply]);
    assert!(vcx.debug_bounds("row-thread").is_some());
    let body = bounds(vcx, "row-body");

    // Clicking the trailing prose after the URL must not open a link.
    vcx.simulate_click(
        gpui_kit::point(body.origin.x + px(360.), body.center().y),
        Default::default(),
    );
    assert_eq!(
        vcx.opened_url(),
        None,
        "prose after URL should not be linked"
    );

    // Clicking the URL itself opens exactly the URL without the following prose.
    vcx.simulate_click(
        gpui_kit::point(body.origin.x + px(16.), body.center().y),
        Default::default(),
    );
    assert_eq!(vcx.opened_url().as_deref(), Some(BARE_URL));
}

#[gpui_kit::test]
fn a_bare_https_url_below_a_formatted_blockquote_opens_only_the_url(cx: &mut TestAppContext) {
    let text = format!("{BARE_URL} See details");
    let quoted = message(
        1,
        serde_json::json!({
            "body": format!("> Quoted text\n\n{text}"),
            "formatted": {
                "html": format!("<blockquote><p>Quoted text</p></blockquote>\n<p>{text}</p>"),
                "plain_text": format!("Quoted text\n{text}"),
                "code_blocks": [],
            },
        }),
    );
    let (_room, vcx) = open(cx, "bare-url-blockquote", vec![quoted]);
    let body = bounds(vcx, "row-body");

    // Clicking inside the blockquote must not open a URL.
    vcx.simulate_click(
        gpui_kit::point(body.origin.x + px(16.), body.origin.y + px(10.)),
        Default::default(),
    );
    assert_eq!(
        vcx.opened_url(),
        None,
        "blockquote text should not open a URL"
    );

    // Clicking the trailing prose on the paragraph line must not open a URL.
    let line_y = body.origin.y + body.size.height - px(8.);
    vcx.simulate_click(
        gpui_kit::point(body.origin.x + px(360.), line_y),
        Default::default(),
    );
    assert_eq!(
        vcx.opened_url(),
        None,
        "prose after URL should not be linked"
    );

    // Clicking the bare URL below the blockquote opens exactly the URL.
    vcx.simulate_click(
        gpui_kit::point(body.origin.x + px(16.), line_y),
        Default::default(),
    );
    assert_eq!(vcx.opened_url().as_deref(), Some(BARE_URL));
}

#[gpui_kit::test]
fn an_existing_anchor_and_a_bare_https_url_below_a_blockquote_both_open_their_targets(
    cx: &mut TestAppContext,
) {
    let existing_url = "https://example.invalid/target";
    let quoted = message(
        1,
        serde_json::json!({
            "body": format!("> Quoted text\n\nExisting\n{BARE_URL} See details"),
            "formatted": {
                "html": format!(
                    "<blockquote><p>Quoted text</p></blockquote>\n<p><a href=\"{existing_url}\">Existing</a></p>\n<p>{BARE_URL} See details</p>"
                ),
                "plain_text": format!("Quoted text\nExisting\n{BARE_URL} See details"),
                "code_blocks": [],
            },
        }),
    );
    let (_room, vcx) = open(cx, "bare-url-existing-anchor", vec![quoted]);
    let body = bounds(vcx, "row-body");

    // Existing anchor in the middle paragraph opens its explicit href.
    vcx.simulate_click(
        gpui_kit::point(body.origin.x + px(16.), body.center().y),
        Default::default(),
    );
    assert_eq!(vcx.opened_url().as_deref(), Some(existing_url));

    // Bare URL in the following paragraph opens exactly the bare URL.
    let last_line_y = body.origin.y + body.size.height - px(8.);
    vcx.simulate_click(
        gpui_kit::point(body.origin.x + px(16.), last_line_y),
        Default::default(),
    );
    assert_eq!(vcx.opened_url().as_deref(), Some(BARE_URL));
}

#[gpui_kit::test]
fn a_bare_https_url_in_inline_code_does_not_open(cx: &mut TestAppContext) {
    let msg = message(
        1,
        serde_json::json!({
            "body": BARE_URL,
            "formatted": {
                "html": format!("<p><code>{BARE_URL}</code></p>"),
                "plain_text": BARE_URL,
                "code_blocks": [],
            },
        }),
    );
    let (_room, vcx) = open(cx, "bare-url-inline-code", vec![msg]);
    let body = bounds(vcx, "row-body");
    vcx.simulate_click(
        gpui_kit::point(body.origin.x + px(16.), body.center().y),
        Default::default(),
    );
    assert_eq!(vcx.opened_url(), None, "inline code URL must not open");
}

#[gpui_kit::test]
fn a_disallowed_scheme_anchor_in_formatted_body_does_not_open(cx: &mut TestAppContext) {
    let msg = message(
        1,
        serde_json::json!({
            "body": "click",
            "formatted": {
                "html": "<p><a href=\"javascript:alert(1)\">click</a></p>",
                "plain_text": "click",
                "code_blocks": [],
            },
        }),
    );
    let (_room, vcx) = open(cx, "disallowed-scheme", vec![msg]);
    let body = bounds(vcx, "row-body");
    vcx.simulate_click(
        gpui_kit::point(body.origin.x + px(10.), body.center().y),
        Default::default(),
    );
    assert_eq!(vcx.opened_url(), None, "javascript: link must not open");
}
