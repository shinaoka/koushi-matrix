//! What a message row shows and what its parts ask for.

extern crate gpui_kit as gpui;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use gpui_kit::{
    AppContext as _, Bounds, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ListOffset, MouseButton, ParentElement as _, Pixels, Point, Render, Styled as _,
    TestAppContext, VisualTestContext, Window,
    base::{TextSelection, test_support::texts},
    component::{Root, v_flex},
    div, point, px,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    protocol::{
        AccountKey, TimelineBatchId, TimelineDiff, TimelineEvent, TimelineGeneration, TimelineItem,
        TimelineItemId, TimelineKey,
    },
    state::AppState,
};
use koushi_gpui_client::{
    i18n,
    media::{MediaCache, MediaState, PdfState, TextState, Variant},
    pdf::PdfFailure,
    row::RowEvent,
    store::{Store, StoreEvent},
    timeline_view::TimelineView,
};

struct Frame {
    timeline: Entity<TimelineView>,
    width: Pixels,
}

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(self.width)
            .h(px(600.))
            .flex()
            .child(self.timeline.clone())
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
    media: Entity<MediaCache>,
    store: Entity<Store>,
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
    open_with_media(cx, tag, state, items, |_, _| {})
}

fn open_with_media<'a>(
    cx: &'a mut TestAppContext,
    tag: &str,
    state: AppState,
    items: Vec<TimelineItem>,
    seed_media: impl FnOnce(&mut MediaCache, &mut gpui_kit::Context<MediaCache>),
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
    let media = cx.new(|cx| {
        let mut cache = MediaCache::new(store.clone());
        seed_media(&mut cache, cx);
        cache
    });
    let key = TimelineKey::room(
        AccountKey("@me:example.invalid".into()),
        "!room:example.invalid",
    );
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut subscription = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let timeline =
            cx.new(|cx| TimelineView::new(store.clone(), media.clone(), key.clone(), cx));
        let seen = events.clone();
        subscription = Some(cx.subscribe(&timeline, move |_, _, event: &RowEvent, _| {
            seen.borrow_mut().push(event.clone())
        }));
        let frame = cx.new(|_| Frame {
            timeline,
            width: px(800.),
        });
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
    let room = Room {
        events,
        media,
        store,
        _dir: dir,
    };
    (room, vcx)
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
fn revealing_a_spoiler_keeps_its_sibling_closed(cx: &mut TestAppContext) {
    let item = message(
        1,
        serde_json::json!({
            "body": "first and second",
            "formatted": {
                "plain_text": "first and second",
                "html": "<span data-mx-spoiler>first</span> and <span data-mx-spoiler>second</span>",
                "code_blocks": [],
            },
        }),
    );
    let (_room, vcx) = open(cx, "spoilers", vec![item]);
    assert!(vcx.debug_bounds("spoiler-1-closed").is_some());
    click(vcx, "spoiler-0-closed");
    assert!(vcx.debug_bounds("spoiler-0-open").is_some());
    assert!(vcx.debug_bounds("spoiler-1-closed").is_some());
    assert!(vcx.debug_bounds("spoiler-1-open").is_none());
    click(vcx, "spoiler-1-closed");
    assert!(vcx.debug_bounds("spoiler-0-open").is_some());
    assert!(vcx.debug_bounds("spoiler-1-open").is_some());
    click(vcx, "spoiler-0-open");
    assert!(vcx.debug_bounds("spoiler-0-closed").is_some());
    assert!(vcx.debug_bounds("spoiler-1-open").is_some());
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

#[gpui_kit::test]
fn reaction_people_have_a_row_each_on_hover_and_when_pinned(cx: &mut TestAppContext) {
    let names = ["One", "Two", "Three", "Member, Four"];
    let senders: Vec<_> = names.iter().enumerate().map(|(i, name)| {
        serde_json::json!({ "user_id": format!("@member{i}:example.invalid"), "display_label": name })
    }).collect();
    let (room, vcx) = open(
        cx,
        "reaction-people",
        vec![message(
            1,
            serde_json::json!({
                "reactions": [{ "key": "👍", "count": 4, "reacted_by_me": false, "sender_preview": senders }],
            }),
        )],
    );
    let chip = bounds(vcx, "reaction-other-👍").center();
    vcx.simulate_mouse_move(chip, None, Default::default());
    vcx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let selectors = [
        "reaction-person:One",
        "reaction-person:Two",
        "reaction-person:Three",
        "reaction-person:Member, Four",
    ];
    let rows: Vec<_> = selectors
        .into_iter()
        .filter_map(|selector| vcx.debug_bounds(selector))
        .collect();
    assert_eq!(rows.len(), 4, "hover should render one row per participant");
    assert!(
        rows.windows(2)
            .all(|pair| pair[0].origin.y < pair[1].origin.y)
    );
    // The comma in a name does not split it.
    assert!(vcx.debug_bounds("reaction-person:Member").is_none());
    assert!(vcx.debug_bounds("reaction-person:Four").is_none());
    assert!(vcx.debug_bounds("reaction-people-hover").is_some());
    assert!(vcx.debug_bounds("reaction-people-pinned").is_none());

    // A right click pins the list in place of the hovered one.
    vcx.simulate_mouse_down(chip, MouseButton::Right, Default::default());
    vcx.simulate_mouse_up(chip, MouseButton::Right, Default::default());
    // Past the hover delays, so a list that would come back is seen.
    vcx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("reaction-people-pinned").is_some());
    assert!(
        vcx.debug_bounds("reaction-people-hover").is_none(),
        "only the pinned list is left"
    );
    let pinned: Vec<_> = selectors
        .into_iter()
        .filter_map(|selector| vcx.debug_bounds(selector))
        .collect();
    assert_eq!(pinned.len(), 4, "the pinned list has the same rows");
    assert!(
        pinned
            .windows(2)
            .all(|pair| pair[0].origin.y < pair[1].origin.y)
    );
    // It does not react.
    let reacted = vcx.update(|_, cx| room.store.read(cx).has_watched_action("react"));
    assert!(!reacted, "a right click leaves the reaction as it was");
    assert!(vcx.debug_bounds("reaction-other-👍").is_some());
}

#[gpui_kit::test]
fn reaction_people_hover_stops_at_ten_and_the_pinned_list_has_everyone(cx: &mut TestAppContext) {
    let names = [
        "Reactor 1",
        "Reactor 2",
        "Reactor 3",
        "Reactor 4",
        "Reactor 5",
        "Reactor 6",
        "Reactor 7",
        "Reactor 8",
        "Reactor 9",
        "Reactor 10",
        "Reactor 11",
        "Reactor 12",
    ];
    let senders: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            serde_json::json!({ "user_id": format!("@member{i}:example.invalid"), "display_label": name })
        })
        .collect();
    let (room, vcx) = open(
        cx,
        "reaction-people-cap",
        vec![message(
            1,
            serde_json::json!({
                "reactions": [{ "key": "👍", "count": 12, "reacted_by_me": false, "sender_preview": senders }],
            }),
        )],
    );
    let selectors = [
        "reaction-person:Reactor 1",
        "reaction-person:Reactor 2",
        "reaction-person:Reactor 3",
        "reaction-person:Reactor 4",
        "reaction-person:Reactor 5",
        "reaction-person:Reactor 6",
        "reaction-person:Reactor 7",
        "reaction-person:Reactor 8",
        "reaction-person:Reactor 9",
        "reaction-person:Reactor 10",
        "reaction-person:Reactor 11",
        "reaction-person:Reactor 12",
    ];
    let chip = bounds(vcx, "reaction-other-👍").center();
    vcx.simulate_mouse_move(chip, None, Default::default());
    vcx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("reaction-people-hover").is_some());
    assert!(vcx.debug_bounds("reaction-people-pinned").is_none());
    let hovered: Vec<_> = selectors
        .into_iter()
        .filter_map(|selector| vcx.debug_bounds(selector))
        .collect();
    assert_eq!(hovered.len(), 10, "hover names at most ten people");
    assert!(vcx.debug_bounds("reaction-person:Reactor 11").is_none());
    assert!(vcx.debug_bounds("reaction-person:Reactor 12").is_none());
    assert!(
        hovered
            .windows(2)
            .all(|pair| pair[0].origin.y < pair[1].origin.y),
        "one person per row"
    );

    vcx.simulate_mouse_down(chip, MouseButton::Right, Default::default());
    vcx.simulate_mouse_up(chip, MouseButton::Right, Default::default());
    vcx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("reaction-people-pinned").is_some());
    assert!(vcx.debug_bounds("reaction-people-hover").is_none());
    let pinned: Vec<_> = selectors
        .into_iter()
        .filter_map(|selector| vcx.debug_bounds(selector))
        .collect();
    assert_eq!(pinned.len(), 12, "the pinned list has everyone Core names");
    assert!(
        pinned
            .windows(2)
            .all(|pair| pair[0].origin.y < pair[1].origin.y),
        "one person per row"
    );
    let reacted = vcx.update(|_, cx| room.store.read(cx).has_watched_action("react"));
    assert!(!reacted, "a right click leaves the reaction as it was");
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
    let mut state = AppState::default();
    state.session =
        koushi_gpui_bridge::state::SessionState::Ready(koushi_gpui_bridge::state::SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: "@me:example.invalid".into(),
            device_id: "DEVICE".into(),
            authentication_method: koushi_gpui_bridge::state::SessionAuthenticationMethod::Unknown,
        });
    state.secure_backup_gate = koushi_gpui_bridge::state::SecureBackupGateState::Ready;
    let (_room, vcx) = open_as(cx, "failed", state, vec![failed(1, "recoverable")]);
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

/// #2891: a fresh profile's first timeline frame uses the default Compact
/// density, not the old Default density.
#[gpui_kit::test]
fn a_fresh_profile_opens_the_timeline_in_compact_density(cx: &mut TestAppContext) {
    let item = message(1, serde_json::json!({}));
    let compact = height(cx, "default-compact", true, item.clone(), false);
    let default = height(cx, "default-default", false, item.clone(), false);
    let fresh = {
        let (_room, vcx) = open_as(cx, "default-fresh", AppState::default(), vec![item]);
        f32::from(bounds(vcx, "row").size.height)
    };
    assert_eq!(fresh, compact);
    assert!(fresh < default);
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
    assert_eq!(height(cx, "h-reacted", false, reacted.clone(), true), plain);

    // Compact keeps its tighter spacing (no reserved bottom strip) while still
    // holding its height when sent, read or reacted to.
    let compact_plain = height(
        cx,
        "h-compact",
        true,
        message(1, serde_json::json!({})),
        false,
    );
    assert!(
        compact_plain + 12. <= plain,
        "compact row ({compact_plain}px) must stay clearly shorter than default ({plain}px)"
    );
    assert_eq!(
        height(cx, "h-compact-sending", true, going(), false),
        compact_plain
    );
    assert_eq!(
        height(cx, "h-compact-sent", true, own(event(), "sent"), false),
        compact_plain
    );
    assert_eq!(
        height(
            cx,
            "h-compact-read",
            true,
            message(1, serde_json::json!({})),
            true,
        ),
        compact_plain
    );
    assert_eq!(
        height(cx, "h-compact-reacted", true, reacted.clone(), false),
        compact_plain
    );
    assert_eq!(
        height(cx, "h-compact-reacted-read", true, reacted.clone(), true),
        compact_plain
    );

    // Inline compact status stays above the body and remains clickable.
    let (room, vcx) = open_as(
        cx,
        "h-compact-interactive",
        density_state(true, &[(&event_id(1), 0)]),
        vec![reacted],
    );
    let pill = bounds(vcx, "reaction-own-👍");
    let body = bounds(vcx, "row-body");
    let row = bounds(vcx, "row");
    assert!(
        pill.top() >= row.top() && pill.bottom() <= body.top(),
        "compact reaction pill ({pill:?}) must sit above row-body ({body:?}) inside row ({row:?})"
    );
    click(vcx, "reaction-own-👍");
    assert!(
        vcx.read(|cx| room.store.read(cx).has_watched_action("react")),
        "clicking a compact reaction pill must toggle the reaction"
    );
}

fn density_state(compact: bool, receipts: &[(&str, u64)]) -> AppState {
    let mut state = AppState::default();
    state.settings.values.appearance.density =
        serde_json::from_value(serde_json::json!(if compact {
            "compact"
        } else {
            "default"
        }))
        .unwrap();
    if !receipts.is_empty() {
        let room = state
            .live_signals
            .rooms
            .entry("!room:example.invalid".into())
            .or_default();
        for &(id, overflow) in receipts {
            room.receipts_by_event.insert(
                id.to_owned(),
                serde_json::from_value(serde_json::json!({
                    "readers": [{
                        "user_id": "@reader:example.invalid",
                        "display_name": "Reader",
                        "avatar": null,
                        "timestamp_ms": null,
                    }],
                    "total_count": 1 + overflow,
                    "overflow_count": overflow,
                }))
                .unwrap(),
            );
        }
    }
    state
}

fn density_state_with_pins(compact: bool, receipts: &[(&str, u64)], pinned: &[&str]) -> AppState {
    let mut state = density_state(compact, receipts);
    if !pinned.is_empty() {
        let entry = state
            .room_interactions
            .entry("!room:example.invalid".into())
            .or_default();
        for &id in pinned {
            entry.pinned_events.push(
                serde_json::from_value(serde_json::json!({
                    "event_id": id,
                    "sender": "@alice:example.invalid",
                    "sender_label": "Alice",
                    "body_preview": "Pinned",
                    "redacted": false,
                    "timestamp_ms": 1_700_000_000_000u64,
                }))
                .unwrap(),
            );
        }
    }
    state
}

fn open_live_timeline<'a>(
    cx: &'a mut TestAppContext,
    tag: &str,
    initial: AppState,
    items: Vec<TimelineItem>,
) -> (
    Entity<Store>,
    Entity<TimelineView>,
    futures::channel::mpsc::UnboundedSender<BridgeMsg>,
    TimelineKey,
    &'a mut VisualTestContext,
) {
    open_live_timeline_with_width(cx, tag, px(800.), initial, items)
}

fn open_live_timeline_with_width<'a>(
    cx: &'a mut TestAppContext,
    tag: &str,
    width: Pixels,
    initial: AppState,
    items: Vec<TimelineItem>,
) -> (
    Entity<Store>,
    Entity<TimelineView>,
    futures::channel::mpsc::UnboundedSender<BridgeMsg>,
    TimelineKey,
    &'a mut VisualTestContext,
) {
    let (store, timeline, tx, key, _events, vcx) =
        open_live_timeline_with_width_and_events(cx, tag, width, initial, items);
    (store, timeline, tx, key, vcx)
}

fn open_live_timeline_with_width_and_events<'a>(
    cx: &'a mut TestAppContext,
    tag: &str,
    width: Pixels,
    initial: AppState,
    items: Vec<TimelineItem>,
) -> (
    Entity<Store>,
    Entity<TimelineView>,
    futures::channel::mpsc::UnboundedSender<BridgeMsg>,
    TimelineKey,
    Rc<RefCell<Vec<RowEvent>>>,
    &'a mut VisualTestContext,
) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-rows-{tag}-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let (tx, msgs) = futures::channel::mpsc::unbounded();
    tx.unbounded_send(BridgeMsg::State(Arc::new(initial)))
        .unwrap();
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    cx.run_until_parked();
    let media = cx.new(|_| MediaCache::new(store.clone()));
    let key = TimelineKey::room(
        AccountKey("@me:example.invalid".into()),
        "!room:example.invalid",
    );
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut subscription = None;
    let mut timeline_entity = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let timeline =
            cx.new(|cx| TimelineView::new(store.clone(), media.clone(), key.clone(), cx));
        let seen = events.clone();
        subscription = Some(cx.subscribe(&timeline, move |_, _, event: &RowEvent, _| {
            seen.borrow_mut().push(event.clone());
        }));
        timeline_entity = Some(timeline.clone());
        let frame = cx.new(|_| Frame { timeline, width });
        Root::new(frame, window, cx)
    });
    std::mem::forget(subscription);
    let timeline = timeline_entity.unwrap();
    vcx.update(|window, cx| {
        store.update(cx, |_, cx| {
            cx.emit(StoreEvent::Timeline(TimelineEvent::InitialItems {
                request_id: None,
                cause_request_id: None,
                key: key.clone(),
                actor_generation: 1,
                generation: TimelineGeneration(1),
                items,
            }))
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    vcx.read(|cx| {
        timeline.read(cx).list().scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        });
    });
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    (store, timeline, tx, key, events, vcx)
}

fn item_rects(
    vcx: &mut VisualTestContext,
    timeline: &Entity<TimelineView>,
    count: usize,
) -> Vec<(f32, f32)> {
    vcx.read(|cx| {
        let list = timeline.read(cx).list();
        (0..count)
            .map(|ix| {
                let b = list
                    .bounds_for_item(ix)
                    .unwrap_or_else(|| panic!("row {ix} is not laid out"));
                (f32::from(b.origin.y), f32::from(b.size.height))
            })
            .collect()
    })
}

#[gpui_kit::test]
fn compact_rows_stay_put_when_reactions_and_readers_come_and_go(cx: &mut TestAppContext) {
    let sample_items = || {
        let mut items = vec![
            message(
                1,
                serde_json::json!({
                    "sender": "@alice:example.invalid",
                    "sender_label": "Alice",
                    "body": "First compact message",
                }),
            ),
            // Same sender: grouped continuation row in compact density.
            message(
                2,
                serde_json::json!({
                    "sender": "@alice:example.invalid",
                    "sender_label": "Alice",
                    "body": "Grouped continuation message",
                }),
            ),
            // Different sender below: must never move.
            message(
                3,
                serde_json::json!({
                    "sender": "@bob:example.invalid",
                    "sender_label": "Bob",
                    "body": "Reply from Bob",
                }),
            ),
            // Grouped continuation without a timestamp: edge case for header floor.
            message(
                4,
                serde_json::json!({
                    "sender": "@bob:example.invalid",
                    "sender_label": "Bob",
                    "body": "Timeless continuation",
                    "timestamp_ms": null,
                }),
            ),
        ];
        // Enough rows below to overflow the 600px viewport so the list scrolls
        // off the tail and reports concrete item bounds for every top row.
        for n in 5..=20 {
            items.push(message(
                n,
                serde_json::json!({
                    "sender": if n % 2 == 0 {
                        "@alice:example.invalid"
                    } else {
                        "@bob:example.invalid"
                    },
                    "sender_label": if n % 2 == 0 { "Alice" } else { "Bob" },
                    "body": format!("Follow-up message {n}"),
                }),
            ));
        }
        items
    };
    const CHECKED: usize = 6;

    // Measure default density for spacing comparison.
    let default_rects = {
        let (_store, timeline, _tx, _key, vcx) = open_live_timeline(
            cx,
            "compact-vs-default",
            density_state(false, &[]),
            sample_items(),
        );
        item_rects(vcx, &timeline, CHECKED)
    };

    // Open compact density timeline and capture initial row positions & heights.
    let (store, timeline, tx, key, vcx) = open_live_timeline(
        cx,
        "compact-live-stability",
        density_state(true, &[]),
        sample_items(),
    );
    let baseline = item_rects(vcx, &timeline, CHECKED);
    assert!(
        baseline[1].1 < baseline[0].1,
        "grouped continuation row ({}) should stay shorter than header row ({})",
        baseline[1].1,
        baseline[0].1
    );
    let compact_span = baseline[CHECKED - 1].0 + baseline[CHECKED - 1].1 - baseline[0].0;
    let default_span =
        default_rects[CHECKED - 1].0 + default_rects[CHECKED - 1].1 - default_rects[0].0;
    assert!(
        compact_span + 80. <= default_span,
        "compact {CHECKED}-row span ({compact_span}px) must stay much tighter than default ({default_span}px)"
    );

    let mut batch = 0u64;
    let mut set_items = |vcx: &mut VisualTestContext, updates: Vec<(usize, TimelineItem)>| {
        batch += 1;
        let diffs = updates
            .into_iter()
            .map(|(index, item)| TimelineDiff::Set { index, item })
            .collect();
        vcx.update(|window, cx| {
            store.update(cx, |_, cx| {
                cx.emit(StoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                    key: key.clone(),
                    generation: TimelineGeneration(1),
                    batch_id: TimelineBatchId(batch),
                    diffs,
                }))
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
    };

    let apply_state = |vcx: &mut VisualTestContext, state: AppState| {
        tx.unbounded_send(BridgeMsg::State(Arc::new(state)))
            .unwrap();
        vcx.run_until_parked();
        vcx.update(|window, cx| {
            // Force a fresh measurement of every row so cached heights cannot mask a shift.
            timeline.read(cx).list().remeasure_items(0..CHECKED);
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
    };

    // 1. Add a reaction to row 0 (non-grouped) and many reactions to row 1 (grouped)
    //    and a reaction to row 3 (timeless grouped continuation).
    let row0_reacted = message(
        1,
        serde_json::json!({
            "sender": "@alice:example.invalid",
            "sender_label": "Alice",
            "body": "First compact message",
            "reactions": [{
                "key": "👍", "count": 2, "reacted_by_me": true,
                "my_reaction_event_id": "$r1", "sender_preview": [],
            }],
        }),
    );
    let many_emojis = [
        "🎉", "❤️", "🚀", "🔥", "👀", "👏", "😄", "💯", "✨", "🙌", "🥳", "💡",
    ];
    let many_reactions: Vec<_> = many_emojis
        .iter()
        .map(|emoji| {
            serde_json::json!({
                "key": emoji, "count": 1, "reacted_by_me": false,
                "my_reaction_event_id": null, "sender_preview": [],
            })
        })
        .collect();
    let row1_reacted = message(
        2,
        serde_json::json!({
            "sender": "@alice:example.invalid",
            "sender_label": "Alice",
            "body": "Grouped continuation message",
            "reactions": many_reactions,
        }),
    );
    let row3_reacted = message(
        4,
        serde_json::json!({
            "sender": "@bob:example.invalid",
            "sender_label": "Bob",
            "body": "Timeless continuation",
            "timestamp_ms": null,
            "reactions": [{
                "key": "⭐", "count": 1, "reacted_by_me": false,
                "my_reaction_event_id": null, "sender_preview": [],
            }],
        }),
    );
    set_items(
        vcx,
        vec![(0, row0_reacted), (1, row1_reacted), (3, row3_reacted)],
    );
    for (selector, row_ix) in [
        ("reaction-own-👍", 0),
        ("reaction-other-🎉", 1),
        ("reaction-other-⭐", 3),
    ] {
        let pill = bounds(vcx, selector);
        let (row_y, row_h) = baseline[row_ix];
        assert!(
            f32::from(pill.top()) >= row_y && f32::from(pill.bottom()) <= row_y + row_h,
            "compact reaction pill {selector} ({pill:?}) must stay within row {row_ix} vertical bounds ({row_y}..{})",
            row_y + row_h
        );
    }
    assert_eq!(
        item_rects(vcx, &timeline, CHECKED),
        baseline,
        "adding reactions in compact density must not change row heights or move rows below"
    );

    // 2. Add read receipts (including overflow badge) to rows 0, 1, and 3.
    let e1 = event_id(1);
    let e2 = event_id(2);
    let e4 = event_id(4);
    apply_state(vcx, density_state(true, &[(&e1, 2), (&e2, 0), (&e4, 0)]));
    let has_overflow = vcx.update(|window, _| {
        texts(window)
            .iter()
            .any(|line| line.visible() && line.text() == "+2")
    });
    assert!(
        has_overflow,
        "reader overflow badge should render in compact density"
    );
    assert_eq!(
        item_rects(vcx, &timeline, CHECKED),
        baseline,
        "adding readers in compact density must not change row heights or move rows below"
    );

    // 3. Remove reactions while keeping readers.
    let plain = sample_items();
    set_items(
        vcx,
        vec![
            (0, plain[0].clone()),
            (1, plain[1].clone()),
            (3, plain[3].clone()),
        ],
    );
    assert!(vcx.debug_bounds("reaction-own-👍").is_none());
    assert!(vcx.debug_bounds("reaction-other-🎉").is_none());
    assert!(vcx.debug_bounds("reaction-other-⭐").is_none());
    assert_eq!(
        item_rects(vcx, &timeline, CHECKED),
        baseline,
        "removing reactions in compact density must not change row heights or move rows below"
    );

    // 4. Pin and unpin header, grouped, and timeless grouped rows: height stays put.
    apply_state(
        vcx,
        density_state_with_pins(true, &[(&e1, 2), (&e2, 0), (&e4, 0)], &[&e1, &e2, &e4]),
    );
    assert!(
        vcx.debug_bounds("row-pin").is_some(),
        "pin badge should render in compact density"
    );
    assert_eq!(
        item_rects(vcx, &timeline, CHECKED),
        baseline,
        "pinning messages in compact density must not change row heights or move rows below"
    );

    // 5. Remove pins and readers: every row stays at its exact original position and height.
    apply_state(vcx, density_state(true, &[]));
    assert!(
        vcx.debug_bounds("row-pin").is_none(),
        "pin badge should disappear when unpinned"
    );
    let still_overflow = vcx.update(|window, _| {
        texts(window)
            .iter()
            .any(|line| line.visible() && line.text() == "+2")
    });
    assert!(!still_overflow);
    assert_eq!(
        item_rects(vcx, &timeline, CHECKED),
        baseline,
        "removing pins and readers in compact density must not change row heights or move rows below"
    );
}

fn rects_overlap(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    a.left() < b.right() && b.left() < a.right() && a.top() < b.bottom() && b.top() < a.bottom()
}

fn reaction_list(emojis: &[&str]) -> serde_json::Value {
    serde_json::Value::Array(
        emojis
            .iter()
            .map(|emoji| {
                serde_json::json!({
                    "key": emoji,
                    "count": 1,
                    "reacted_by_me": false,
                    "my_reaction_event_id": null,
                    "sender_preview": [],
                })
            })
            .collect(),
    )
}

#[gpui_kit::test]
fn compact_narrow_pane_keeps_sender_name_overflows_reactions_and_clears_hover_toolbar(
    cx: &mut TestAppContext,
) {
    let pane_width = px(390.);
    let content_right = pane_width - px(20.);
    const EMOJIS: &[(&str, &str)] = &[
        ("👍", "reaction-other-👍"),
        ("🎉", "reaction-other-🎉"),
        ("❤️", "reaction-other-❤️"),
        ("🚀", "reaction-other-🚀"),
        ("🔥", "reaction-other-🔥"),
        ("👀", "reaction-other-👀"),
        ("👏", "reaction-other-👏"),
        ("😄", "reaction-other-😄"),
        ("💯", "reaction-other-💯"),
        ("✨", "reaction-other-✨"),
        ("🙌", "reaction-other-🙌"),
        ("🥳", "reaction-other-🥳"),
    ];
    let emoji_keys =
        |count: usize| -> Vec<&str> { EMOJIS[..count].iter().map(|&(emoji, _)| emoji).collect() };

    // 1. Header row in a 390px pane with sender "Alexandra Smith":
    //    adding 2, 3, or 5 reactions (with a reader) never shrinks the sender's name,
    //    never clips or pushes pills outside the pane, stays on one horizontal line,
    //    and exposes the rest via `+N` where clicking toggles a hidden reaction.
    let today_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let header_msg = |rx: &[&str]| {
        message(
            1,
            serde_json::json!({
                "sender": "@alexandra:example.invalid",
                "sender_label": "Alexandra Smith",
                "body": "Compact narrow pane check",
                "timestamp_ms": today_ms,
                "reactions": reaction_list(rx),
            }),
        )
    };
    let (store, timeline, tx, key, vcx) = open_live_timeline_with_width(
        cx,
        "compact-narrow-header",
        pane_width,
        density_state(true, &[]),
        vec![header_msg(&[])],
    );
    let baseline_name_w = bounds(vcx, "row-sender").size.width;
    let baseline_row_h = bounds(vcx, "row").size.height;

    let mut batch = 0u64;
    let mut update_row0 = |vcx: &mut VisualTestContext, item: TimelineItem, with_reader: bool| {
        let e1 = event_id(1);
        let state = if with_reader {
            density_state(true, &[(&e1, 0)])
        } else {
            density_state(true, &[])
        };
        tx.unbounded_send(BridgeMsg::State(Arc::new(state)))
            .unwrap();
        vcx.run_until_parked();
        batch += 1;
        vcx.update(|window, cx| {
            store.update(cx, |_, cx| {
                cx.emit(StoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                    key: key.clone(),
                    generation: TimelineGeneration(1),
                    batch_id: TimelineBatchId(batch),
                    diffs: vec![TimelineDiff::Set { index: 0, item }],
                }))
            });
            timeline.read(cx).list().remeasure_items(0..1);
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
    };

    for (count, with_reader) in [(2usize, false), (3, true), (5, true)] {
        let keys = emoji_keys(count);
        update_row0(vcx, header_msg(&keys), with_reader);
        assert_eq!(
            bounds(vcx, "row-sender").size.width,
            baseline_name_w,
            "sender name must keep its full width ({baseline_name_w:?}) with {count} reactions"
        );
        assert_eq!(
            bounds(vcx, "row").size.height,
            baseline_row_h,
            "compact header row height must stay stable with {count} reactions"
        );

        let mut inline_items = Vec::new();
        let mut shown = 0usize;
        for &(_, sel) in &EMOJIS[..count] {
            if let Some(b) = vcx.debug_bounds(sel) {
                inline_items.push(b);
                shown += 1;
            }
        }
        let overflow = vcx.debug_bounds("reaction-overflow");
        if shown < count {
            let ov = overflow.unwrap_or_else(|| {
                panic!("expected +N overflow control when {shown} of {count} reactions fit")
            });
            inline_items.push(ov);
        } else {
            assert!(overflow.is_none(), "no +N needed when all {count} fit");
        }
        if with_reader {
            inline_items.push(bounds(vcx, "row-receipts"));
        }

        // Every inline item must stay on one horizontal line, left-to-right, inside the pane.
        assert!(!inline_items.is_empty());
        let first_top = inline_items[0].top();
        for (ix, item_bounds) in inline_items.iter().enumerate() {
            assert!(
                item_bounds.right() <= content_right + px(0.5),
                "inline item {ix} ({item_bounds:?}) must stay inside 390px content right ({content_right:?})"
            );
            assert!(
                (item_bounds.top() - first_top).abs() <= px(1.),
                "compact inline status items must stay on one line: {inline_items:?}"
            );
            if ix > 0 {
                assert!(
                    inline_items[ix - 1].right() <= item_bounds.left() + px(0.5),
                    "inline items must not overlap horizontally: {inline_items:?}"
                );
            }
        }
    }

    // With 5 reactions + reader on a 390px header row, `+N` must exist and open the rest.
    let overflow_bounds = bounds(vcx, "reaction-overflow");
    assert!(
        vcx.debug_bounds("reaction-other-🔥").is_none(),
        "the last reaction should be hidden behind +N until opened"
    );
    vcx.simulate_click(overflow_bounds.center(), Default::default());
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    assert!(
        vcx.debug_bounds("reaction-overflow-popover").is_some(),
        "clicking +N must open the overflow reactions popover"
    );
    let last_pill = bounds(vcx, "reaction-other-🔥");
    vcx.simulate_click(last_pill.center(), Default::default());
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        vcx.read(|cx| store.read(cx).has_watched_action("react")),
        "clicking a hidden reaction inside +N popover must toggle it"
    );

    // 2. Grouped compact row in a 390px pane with 4 reactions + reader:
    //    hovering shows the toolbar clear of the inline reactions and receipts,
    //    and clicking the receipts and reaction pills while hovered works.
    let e2 = event_id(2);
    let four_keys = emoji_keys(4);
    let grouped_items = vec![
        message(
            1,
            serde_json::json!({
                "sender": "@alexandra:example.invalid",
                "sender_label": "Alexandra Smith",
                "body": "Lead message",
                "timestamp_ms": today_ms,
            }),
        ),
        message(
            2,
            serde_json::json!({
                "sender": "@alexandra:example.invalid",
                "sender_label": "Alexandra Smith",
                "body": "Grouped message with reactions and reader",
                "timestamp_ms": today_ms,
                "reactions": reaction_list(&four_keys),
            }),
        ),
    ];
    let (store2, _timeline2, _tx2, _key2, vcx2) = open_live_timeline_with_width(
        cx,
        "compact-narrow-grouped-hover",
        pane_width,
        density_state(true, &[(&e2, 2)]),
        grouped_items,
    );
    let receipts_b = bounds(vcx2, "row-receipts");
    // Hover the grouped row at its receipts.
    vcx2.simulate_mouse_move(receipts_b.center(), None, Default::default());
    vcx2.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let toolbar_b = bounds(vcx2, "row-toolbar");
    assert!(
        toolbar_b.top() >= receipts_b.bottom() && !rects_overlap(toolbar_b, receipts_b),
        "hover toolbar ({toolbar_b:?}) must sit below and not overlap grouped compact receipts ({receipts_b:?})"
    );
    let mut last_visible_pill = None;
    for &(_, sel) in &EMOJIS[..4] {
        if let Some(pill_b) = vcx2.debug_bounds(sel) {
            assert!(
                !rects_overlap(toolbar_b, pill_b),
                "hover toolbar ({toolbar_b:?}) must not overlap reaction pill {sel} ({pill_b:?})"
            );
            last_visible_pill = Some(pill_b);
        }
    }
    if let Some(ov_b) = vcx2.debug_bounds("reaction-overflow") {
        assert!(
            !rects_overlap(toolbar_b, ov_b),
            "hover toolbar ({toolbar_b:?}) must not overlap +N ({ov_b:?})"
        );
    }
    let pill_pt = last_visible_pill
        .expect("at least one reaction pill should fit on the grouped row")
        .center();
    vcx2.simulate_click(pill_pt, Default::default());
    vcx2.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        vcx2.read(|cx| store2.read(cx).has_watched_action("react")),
        "clicking a grouped compact reaction pill while hovered must toggle it"
    );
    vcx2.simulate_click(receipts_b.center(), Default::default());
    vcx2.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    assert!(
        vcx2.debug_bounds("reader-people-pinned").is_some(),
        "clicking grouped compact receipts while hovered must open the readers dialog"
    );

    // 3. 800px pane with 12 reactions on a header row:
    //    fits pills + `+N` inside the row on one line, toolbar stays clear on hover,
    //    and clicking the last visible inline pill while hovered toggles it.
    let twelve_keys = emoji_keys(12);
    let wide_item = message(
        1,
        serde_json::json!({
            "sender": "@alexandra:example.invalid",
            "sender_label": "Alexandra Smith",
            "body": "Older message with twelve reactions",
            "reactions": reaction_list(&twelve_keys),
        }),
    );
    let (store3, _timeline3, _tx3, _key3, vcx3) = open_live_timeline_with_width(
        cx,
        "compact-wide-twelve-reactions",
        px(800.),
        density_state(true, &[]),
        vec![wide_item],
    );
    let mut visible_pills = Vec::new();
    for &(_, sel) in EMOJIS {
        if let Some(pill_b) = vcx3.debug_bounds(sel) {
            visible_pills.push(pill_b);
        }
    }
    assert!(
        !visible_pills.is_empty(),
        "some reactions must show inline at 800px"
    );
    // All visible inline pills sit on one line inside the 800px content area.
    let first_y = visible_pills[0].top();
    for (ix, b) in visible_pills.iter().enumerate() {
        assert!(
            b.right() <= px(780.5),
            "pill {ix} ({b:?}) must fit inside 800px row content"
        );
        assert!(
            (b.top() - first_y).abs() <= px(1.),
            "all visible compact reactions must stay on a single line"
        );
    }
    if visible_pills.len() < EMOJIS.len() {
        let ov_b = bounds(vcx3, "reaction-overflow");
        assert!(ov_b.right() <= px(780.5));
        assert!((ov_b.top() - first_y).abs() <= px(1.));
    }
    let last_visible = *visible_pills.last().unwrap();
    vcx3.simulate_mouse_move(last_visible.center(), None, Default::default());
    vcx3.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let wide_toolbar = bounds(vcx3, "row-toolbar");
    assert!(
        !rects_overlap(wide_toolbar, last_visible),
        "hover toolbar ({wide_toolbar:?}) must not cover the last visible reaction pill ({last_visible:?})"
    );
    vcx3.simulate_click(last_visible.center(), Default::default());
    vcx3.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        vcx3.read(|cx| store3.read(cx).has_watched_action("react")),
        "clicking the last visible pill on a hovered 12-reaction row must toggle it"
    );

    // 4. Pinned messages in a 390px pane: pin collapses to icon-only first so
    //    reactions / `+N` and readers stay inside the pane and clickable.
    let e1 = event_id(1);
    let assert_pinned_inline_fits =
        |vcx: &mut VisualTestContext, count: usize, max_right: Pixels, label: &str| {
            let pin_b = bounds(vcx, "row-pin");
            let mut items = vec![pin_b];
            let mut shown = 0usize;
            for &(_, sel) in &EMOJIS[..count] {
                if let Some(b) = vcx.debug_bounds(sel) {
                    items.push(b);
                    shown += 1;
                }
            }
            let overflow = vcx.debug_bounds("reaction-overflow");
            if shown < count {
                items.push(
                    overflow.unwrap_or_else(|| {
                        panic!("{label}: expected +N when {shown} of {count} fit")
                    }),
                );
            } else {
                assert!(overflow.is_none(), "{label}: unexpected +N when all fit");
            }
            let receipts_b = bounds(vcx, "row-receipts");
            items.push(receipts_b);
            let first_top = items[0].top();
            for (ix, b) in items.iter().enumerate() {
                assert!(
                    b.right() <= max_right + px(0.5),
                    "{label}: inline item {ix} ({b:?}) exceeded right edge ({max_right:?})"
                );
                assert!(
                    (b.top() - first_top).abs() <= px(1.),
                    "{label}: inline items must stay on one line: {items:?}"
                );
                if ix > 0 {
                    assert!(
                        items[ix - 1].right() <= b.left() + px(0.5),
                        "{label}: inline items must not overlap: {items:?}"
                    );
                }
            }
            (pin_b, overflow, receipts_b)
        };

    // 4a. Pinned header row sent today with 1 reaction + reader at 390px.
    {
        let keys = emoji_keys(1);
        let (_s, _t, _tx, _k, vcx_p1) = open_live_timeline_with_width(
            cx,
            "compact-narrow-pinned-1",
            pane_width,
            density_state_with_pins(true, &[(&e1, 0)], &[&e1]),
            vec![header_msg(&keys)],
        );
        assert_eq!(
            bounds(vcx_p1, "row-sender").size.width,
            baseline_name_w,
            "sender name must keep full width on a pinned 390px header row"
        );
        let (pin_b, _ov, receipts_b) =
            assert_pinned_inline_fits(vcx_p1, 1, content_right, "pinned-header-1");
        assert!(
            pin_b.size.width < px(40.),
            "pin badge ({pin_b:?}) should collapse to icon-only on a tight 390px header"
        );
        vcx_p1.simulate_click(receipts_b.center(), Default::default());
        vcx_p1.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        assert!(
            vcx_p1.debug_bounds("reader-people-pinned").is_some(),
            "clicking readers on a pinned 390px header row must open the readers dialog"
        );
    }

    // 4b. Pinned header row sent today with 3 reactions + reader at 390px.
    {
        let keys = emoji_keys(3);
        let (store_p3, _t, _tx, _k, vcx_p3) = open_live_timeline_with_width(
            cx,
            "compact-narrow-pinned-3",
            pane_width,
            density_state_with_pins(true, &[(&e1, 0)], &[&e1]),
            vec![header_msg(&keys)],
        );
        assert_eq!(
            bounds(vcx_p3, "row-sender").size.width,
            baseline_name_w,
            "sender name must keep full width on a pinned 390px header row with 3 reactions"
        );
        let (pin_b, ov_b, receipts_b) =
            assert_pinned_inline_fits(vcx_p3, 3, content_right, "pinned-header-3");
        assert!(pin_b.size.width < px(40.));
        let ov_b = ov_b.expect("3 reactions on a pinned 390px header should overflow into +N");
        vcx_p3.simulate_click(ov_b.center(), Default::default());
        vcx_p3.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        assert!(
            vcx_p3.debug_bounds("reaction-overflow-popover").is_some(),
            "clicking +N on a pinned 390px header row must open the overflow popover"
        );
        let hidden_pill = bounds(vcx_p3, "reaction-other-❤️");
        vcx_p3.simulate_click(hidden_pill.center(), Default::default());
        vcx_p3.update(|window, cx| window.draw(cx).clear(cx));
        assert!(
            vcx_p3.read(|cx| store_p3.read(cx).has_watched_action("react")),
            "clicking a hidden reaction inside +N on a pinned 390px row must toggle it"
        );
        // Click readers on a fresh pinned 3-reaction row so the popover cannot cover it.
        let (_s, _t, _tx, _k, vcx_p3r) = open_live_timeline_with_width(
            cx,
            "compact-narrow-pinned-3-readers",
            pane_width,
            density_state_with_pins(true, &[(&e1, 0)], &[&e1]),
            vec![header_msg(&keys)],
        );
        let (_, _, r_b) =
            assert_pinned_inline_fits(vcx_p3r, 3, content_right, "pinned-header-3-readers");
        assert_eq!(r_b, receipts_b);
        vcx_p3r.simulate_click(r_b.center(), Default::default());
        vcx_p3r.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        assert!(
            vcx_p3r.debug_bounds("reader-people-pinned").is_some(),
            "clicking readers on a pinned 3-reaction 390px row must open the readers dialog"
        );
    }

    // 4c. Older-date header row (+ Edited pill), pinned, 3 reactions + reader at 390px,
    //     plus unpinned older-date header row keeps sender name full width.
    {
        let keys = emoji_keys(1);
        let older_unpinned = message(
            1,
            serde_json::json!({
                "sender": "@alexandra:example.invalid",
                "sender_label": "Alexandra Smith",
                "body": "Historical message",
                "timestamp_ms": 1_700_000_000_000u64,
                "reactions": reaction_list(&keys),
            }),
        );
        let (_s, _t, _tx, _k, vcx_old) = open_live_timeline_with_width(
            cx,
            "compact-narrow-older-unpinned",
            pane_width,
            density_state(true, &[(&e1, 0)]),
            vec![older_unpinned],
        );
        assert_eq!(
            bounds(vcx_old, "row-sender").size.width,
            baseline_name_w,
            "compact clock timestamp must keep sender name full width on older messages"
        );

        let keys3 = emoji_keys(3);
        let older_edited_pinned = message(
            1,
            serde_json::json!({
                "sender": "@alexandra:example.invalid",
                "sender_label": "Alexandra Smith",
                "body": "Historical edited pinned message",
                "timestamp_ms": 1_700_000_000_000u64,
                "is_edited": true,
                "reactions": reaction_list(&keys3),
            }),
        );
        let (_s, _t, _tx, _k, vcx_old_p) = open_live_timeline_with_width(
            cx,
            "compact-narrow-older-edited-pinned",
            pane_width,
            density_state_with_pins(true, &[(&e1, 0)], &[&e1]),
            vec![older_edited_pinned],
        );
        let (pin_b, _ov, receipts_b) =
            assert_pinned_inline_fits(vcx_old_p, 3, content_right, "pinned-older-edited");
        assert!(pin_b.size.width < px(40.));
        vcx_old_p.simulate_click(receipts_b.center(), Default::default());
        vcx_old_p.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        assert!(
            vcx_old_p.debug_bounds("reader-people-pinned").is_some(),
            "clicking readers on a tight edited+pinned 390px row must open the readers dialog"
        );
    }

    // 4d. Grouped row with older date, pinned, 3 reactions + reader at 390px.
    {
        let keys3 = emoji_keys(3);
        let grouped_pinned = vec![
            message(
                1,
                serde_json::json!({
                    "sender": "@alexandra:example.invalid",
                    "sender_label": "Alexandra Smith",
                    "body": "Lead message",
                    "timestamp_ms": 1_700_000_000_000u64,
                }),
            ),
            message(
                2,
                serde_json::json!({
                    "sender": "@alexandra:example.invalid",
                    "sender_label": "Alexandra Smith",
                    "body": "Grouped pinned older message",
                    "timestamp_ms": 1_700_000_060_000u64,
                    "reactions": reaction_list(&keys3),
                }),
            ),
        ];
        let (_s, _t, _tx, _k, vcx_gp) = open_live_timeline_with_width(
            cx,
            "compact-narrow-grouped-pinned",
            pane_width,
            density_state_with_pins(true, &[(&e2, 0)], &[&e2]),
            grouped_pinned,
        );
        let (_pin_b, _ov, receipts_b) =
            assert_pinned_inline_fits(vcx_gp, 3, content_right, "pinned-grouped-older");
        vcx_gp.simulate_click(receipts_b.center(), Default::default());
        vcx_gp.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        assert!(
            vcx_gp.debug_bounds("reader-people-pinned").is_some(),
            "clicking readers on a pinned grouped 390px row must open the readers dialog"
        );
    }

    // 4e. At 800px, a pinned row with 1 reaction and a reader keeps the full pin text.
    {
        let keys = emoji_keys(1);
        let (_s, _t, _tx, _k, vcx_pw) = open_live_timeline_with_width(
            cx,
            "compact-wide-pinned",
            px(800.),
            density_state_with_pins(true, &[(&e1, 0)], &[&e1]),
            vec![header_msg(&keys)],
        );
        let (pin_b, _ov, _receipts_b) =
            assert_pinned_inline_fits(vcx_pw, 1, px(780.), "pinned-wide-800");
        assert!(
            pin_b.size.width > px(60.),
            "800px pinned row should show the full pin badge label, got {pin_b:?}"
        );
    }
}

#[gpui_kit::test]
fn compact_hover_toolbar_clears_quote_and_code_copy_and_does_not_click_through(
    cx: &mut TestAppContext,
) {
    let one_reaction = reaction_list(&["👍"]);

    // 1. Reply-with-quote + one reaction at 390px and 560px:
    //    hover toolbar sits clear of the quote and reaction pill, pressing Reply
    //    or Thread emits ONLY the toolbar event (never Reveal), and the quote
    //    itself stays clickable while hovered.
    for pane_width in [px(390.), px(560.)] {
        let tag = format!("compact-toolbar-quote-{}", f32::from(pane_width) as u32);
        let reply = message(
            2,
            serde_json::json!({
                "sender": "@alexandra:example.invalid",
                "sender_label": "Alexandra Smith",
                "body": "Sounds good!",
                "actions": {
                    "can_copy": true,
                    "can_forward": false,
                    "can_reply": true,
                    "can_pin": false,
                    "can_permalink": false,
                    "can_view_source": false,
                },
                "in_reply_to_event_id": event_id(1),
                "reply_quote": {
                    "event_id": event_id(1),
                    "sender": "@member:example.invalid",
                    "sender_label": "Member",
                    "body_preview": "Original message text that spans the quote box",
                    "state": "ready",
                    "can_open": true,
                },
                "reactions": one_reaction,
            }),
        );
        let follower = message(
            3,
            serde_json::json!({
                "sender": "@member:example.invalid",
                "sender_label": "Member",
                "body": "Row immediately below to verify deferred z-order and occlusion",
            }),
        );
        let (_s, _t, _tx, _k, events, vcx) = open_live_timeline_with_width_and_events(
            cx,
            &tag,
            pane_width,
            density_state(true, &[]),
            vec![reply, follower],
        );
        let quote_b = bounds(vcx, "reply-quote");
        let pill_b = bounds(vcx, "reaction-other-👍");

        vcx.simulate_mouse_move(quote_b.center(), None, Default::default());
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let toolbar_b = bounds(vcx, "row-toolbar");
        assert!(
            !rects_overlap(toolbar_b, quote_b),
            "{tag}: hover toolbar ({toolbar_b:?}) must sit clear of reply-quote ({quote_b:?})"
        );
        assert!(
            !rects_overlap(toolbar_b, pill_b),
            "{tag}: hover toolbar ({toolbar_b:?}) must sit clear of inline reaction ({pill_b:?})"
        );

        // Press Reply: must emit only Reply, never Reveal.
        let reply_btn = bounds(vcx, "toolbar-reply");
        vcx.simulate_click(reply_btn.center(), Default::default());
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        {
            let ev = events.borrow();
            assert!(
                matches!(ev.as_slice(), [RowEvent::Reply(_)]),
                "{tag}: pressing Reply must emit only Reply, got {} events",
                ev.len()
            );
        }
        events.borrow_mut().clear();

        // Press Thread: must emit only OpenThread, never Reveal.
        let thread_btn = bounds(vcx, "toolbar-thread");
        vcx.simulate_click(thread_btn.center(), Default::default());
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        {
            let ev = events.borrow();
            assert!(
                matches!(ev.as_slice(), [RowEvent::OpenThread { .. }]),
                "{tag}: pressing Thread must emit only OpenThread, got {} events",
                ev.len()
            );
        }
        events.borrow_mut().clear();

        // The quote itself remains directly clickable while the row is hovered.
        vcx.simulate_click(quote_b.center(), Default::default());
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        {
            let ev = events.borrow();
            assert!(
                matches!(ev.as_slice(), [RowEvent::Reveal { event_id: e }] if *e == event_id(1)),
                "{tag}: clicking reply-quote must still emit Reveal, got {} events",
                ev.len()
            );
        }
    }

    // 2. Message starting with a code block (both 1-line and multi-line) + one
    //    reaction at 390px: hover toolbar sits clear of code-copy, pressing
    //    Thread emits only OpenThread and does NOT overwrite the clipboard, and
    //    clicking code-copy while hovered still copies the code.
    for (label, html, expected_code) in [
        (
            "single-line",
            "<pre><code>fn demo() {}</code></pre>",
            "fn demo() {}",
        ),
        (
            "multi-line",
            "<pre><code>fn first() {}\nfn second() {}\nfn third() {}</code></pre>",
            "fn first() {}\nfn second() {}\nfn third() {}",
        ),
    ] {
        let code_msg = message(
            1,
            serde_json::json!({
                "sender": "@alexandra:example.invalid",
                "sender_label": "Alexandra Smith",
                "body": expected_code,
                "actions": {
                    "can_copy": true,
                    "can_forward": false,
                    "can_reply": true,
                    "can_pin": false,
                    "can_permalink": false,
                    "can_view_source": false,
                },
                "formatted": {
                    "html": html,
                    "plain_text": expected_code,
                    "code_blocks": [],
                },
                "reactions": one_reaction,
            }),
        );
        let (_s, _t, _tx, _k, events, vcx) = open_live_timeline_with_width_and_events(
            cx,
            &format!("compact-toolbar-code-{label}"),
            px(390.),
            density_state(true, &[]),
            vec![code_msg],
        );
        vcx.update(|_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string("sentinel-clipboard".into()));
        });
        let copy_b = bounds(vcx, "code-copy");
        let pill_b = bounds(vcx, "reaction-other-👍");

        // Hover over the code copy button itself (which hovers the row).
        vcx.simulate_mouse_move(copy_b.center(), None, Default::default());
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let toolbar_b = bounds(vcx, "row-toolbar");
        assert!(
            !rects_overlap(toolbar_b, copy_b),
            "{label}: hover toolbar ({toolbar_b:?}) must not overlap code-copy ({copy_b:?})"
        );
        assert!(
            !rects_overlap(toolbar_b, pill_b),
            "{label}: hover toolbar ({toolbar_b:?}) must not overlap inline reaction ({pill_b:?})"
        );

        let thread_btn = bounds(vcx, "toolbar-thread");
        vcx.simulate_click(thread_btn.center(), Default::default());
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        {
            let ev = events.borrow();
            assert!(
                matches!(ev.as_slice(), [RowEvent::OpenThread { .. }]),
                "{label}: pressing Thread must emit only OpenThread, got {} events",
                ev.len()
            );
        }
        let clip_after_thread = vcx.read(|cx| {
            cx.read_from_clipboard()
                .and_then(|item| item.text().map(|t| t.to_string()))
        });
        assert_eq!(
            clip_after_thread.as_deref(),
            Some("sentinel-clipboard"),
            "{label}: pressing Thread must not overwrite the clipboard via code-copy"
        );

        // Clicking code-copy while hovered still copies the code block.
        vcx.simulate_click(copy_b.center(), Default::default());
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let clip_after_copy = vcx.read(|cx| {
            cx.read_from_clipboard()
                .and_then(|item| item.text().map(|t| t.to_string()))
        });
        assert_eq!(
            clip_after_copy.as_deref().map(str::trim),
            Some(expected_code),
            "{label}: clicking code-copy while row is hovered must copy the code"
        );
    }

    // 3. Compact hover toolbar stays put (0px vertical jump) when the first
    //    reaction and reader arrive while hovered.
    {
        let plain = message(
            1,
            serde_json::json!({
                "sender": "@alexandra:example.invalid",
                "sender_label": "Alexandra Smith",
                "body": "Watch toolbar stability on hover",
            }),
        );
        let reacted = message(
            1,
            serde_json::json!({
                "sender": "@alexandra:example.invalid",
                "sender_label": "Alexandra Smith",
                "body": "Watch toolbar stability on hover",
                "reactions": one_reaction,
            }),
        );
        let (store, timeline, tx, key, _events, vcx) = open_live_timeline_with_width_and_events(
            cx,
            "compact-toolbar-no-jump",
            px(390.),
            density_state(true, &[]),
            vec![plain],
        );
        let body_b = bounds(vcx, "row-body");
        vcx.simulate_mouse_move(body_b.center(), None, Default::default());
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let before = bounds(vcx, "row-toolbar");

        let e1 = event_id(1);
        tx.unbounded_send(BridgeMsg::State(Arc::new(density_state(true, &[(&e1, 0)]))))
            .unwrap();
        vcx.run_until_parked();
        vcx.update(|window, cx| {
            store.update(cx, |_, cx| {
                cx.emit(StoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                    key: key.clone(),
                    generation: TimelineGeneration(1),
                    batch_id: TimelineBatchId(1),
                    diffs: vec![TimelineDiff::Set {
                        index: 0,
                        item: reacted,
                    }],
                }))
            });
            timeline.read(cx).list().remeasure_items(0..1);
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let after = bounds(vcx, "row-toolbar");
        assert!(
            (after.top() - before.top()).abs() <= px(0.5)
                && (after.right() - before.right()).abs() <= px(0.5),
            "compact toolbar must not jump when reactions/readers arrive while hovered: before={before:?} after={after:?}"
        );
    }

    // 4. Compact hover toolbar stays strictly inside its own row (0 px
    //    overhang) so hovering a row above a pinned grouped row at 390 px
    //    never covers the next row's readers or blocks clicking them.
    {
        let e2 = event_id(2);
        let keys3 = reaction_list(&["👍", "🎉", "❤️"]);
        let upper = message(
            1,
            serde_json::json!({
                "sender": "@alexandra:example.invalid",
                "sender_label": "Alexandra Smith",
                "body": "Upper message above a pinned grouped row",
                "actions": {
                    "can_copy": true,
                    "can_forward": false,
                    "can_reply": true,
                    "can_pin": false,
                    "can_permalink": false,
                    "can_view_source": false,
                },
            }),
        );
        let lower_grouped = message(
            2,
            serde_json::json!({
                "sender": "@alexandra:example.invalid",
                "sender_label": "Alexandra Smith",
                "body": "Pinned grouped continuation with readers",
                "reactions": keys3,
            }),
        );
        let mut items = vec![upper, lower_grouped];
        // Enough rows below to overflow the 600 px viewport so the list
        // reports concrete item bounds for rows 0 and 1.
        for n in 3..=16u32 {
            items.push(message(
                n,
                serde_json::json!({
                    "sender": "@member:example.invalid",
                    "sender_label": "Member",
                    "body": format!("Trailing row {n}"),
                }),
            ));
        }
        let (_s, timeline, _tx, _k, events, vcx) = open_live_timeline_with_width_and_events(
            cx,
            "compact-toolbar-clears-next-row-readers",
            px(390.),
            density_state_with_pins(true, &[(&e2, 0)], &[&e2]),
            items,
        );
        let (row0_b, row1_b) = vcx.read(|cx| {
            let list = timeline.read(cx).list();
            // `ListState::bounds_for_item` omits the list's `pt_2()` (8 px) top padding.
            let pad_y = point(px(0.), px(8.));
            (
                list.bounds_for_item(0).expect("row 0 bounds") + pad_y,
                list.bounds_for_item(1).expect("row 1 bounds") + pad_y,
            )
        });
        let receipts_b = bounds(vcx, "row-receipts");
        assert!(
            receipts_b.top() >= row1_b.top() - px(2.) && receipts_b.bottom() <= row1_b.bottom(),
            "receipts ({receipts_b:?}) should belong to row 1 ({row1_b:?})"
        );

        // Hover row 0 so its compact toolbar appears.
        vcx.simulate_mouse_move(row0_b.center(), None, Default::default());
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let toolbar_b = bounds(vcx, "row-toolbar");
        assert!(
            toolbar_b.bottom() <= row0_b.bottom() + px(0.5),
            "compact toolbar ({toolbar_b:?}) must not hang below its row ({row0_b:?})"
        );
        assert!(
            toolbar_b.bottom() <= receipts_b.top(),
            "compact toolbar ({toolbar_b:?}) must sit above next row's readers ({receipts_b:?})"
        );
        assert!(
            !rects_overlap(toolbar_b, receipts_b),
            "compact toolbar ({toolbar_b:?}) must not cover next row's readers ({receipts_b:?})"
        );

        // Moving directly from row 0 onto row 1's readers and clicking must open the readers dialog.
        vcx.simulate_click(receipts_b.center(), Default::default());
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        assert!(
            vcx.debug_bounds("reader-people-pinned").is_some(),
            "clicking next row's readers while upper row was hovered must open the readers dialog"
        );
        assert!(
            events.borrow().is_empty(),
            "clicking next row's readers must not trigger a toolbar action on the upper row"
        );
    }
}

struct FrameWithComposer {
    timeline: Entity<TimelineView>,
    width: Pixels,
    pane_height: Pixels,
    composer_height: Pixels,
    composer_clicks: Rc<Cell<usize>>,
}

impl Render for FrameWithComposer {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let clicks = self.composer_clicks.clone();
        v_flex()
            .w(self.width)
            .h(self.pane_height + self.composer_height)
            .child(
                div()
                    .w_full()
                    .h(self.pane_height)
                    .flex()
                    .child(self.timeline.clone()),
            )
            .child(
                div()
                    .id("composer-standin")
                    .debug_selector(|| "composer-standin".to_owned())
                    .w_full()
                    .h(self.composer_height)
                    .on_mouse_down(MouseButton::Left, move |_, _, _| {
                        clicks.set(clicks.get() + 1);
                    }),
            )
    }
}

#[gpui_kit::test]
fn compact_hover_toolbar_stays_inside_pane_on_bottom_cutoff_rows_and_does_not_steal_composer_clicks(
    cx: &mut TestAppContext,
) {
    let pane_width = px(560.);
    let pane_height = px(600.);
    let composer_height = px(80.);

    // Build a mix of short and tall compact messages so we can scroll both a
    // tall message and a short sliver message across the pane's bottom edge.
    let tall_body = (1..=18)
        .map(|line| format!("Tall message line {line} with enough words to stay tall"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut items = Vec::new();
    for n in 1..=16u32 {
        let body = if n == 4 {
            tall_body.clone()
        } else {
            format!("Compact message number {n}")
        };
        items.push(message(
            n,
            serde_json::json!({
                "sender": if n % 2 == 0 {
                    "@alexandra:example.invalid"
                } else {
                    "@member:example.invalid"
                },
                "sender_label": if n % 2 == 0 { "Alexandra Smith" } else { "Member" },
                "body": body,
                "actions": {
                    "can_copy": true,
                    "can_forward": false,
                    "can_reply": true,
                    "can_pin": false,
                    "can_permalink": false,
                    "can_view_source": false,
                },
            }),
        ));
    }

    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!(
        "koushi-gpui-rows-compact-cutoff-{}",
        std::process::id()
    ));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let (tx, msgs) = futures::channel::mpsc::unbounded();
    tx.unbounded_send(BridgeMsg::State(Arc::new(density_state(true, &[]))))
        .unwrap();
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    cx.run_until_parked();
    let media = cx.new(|_| MediaCache::new(store.clone()));
    let key = TimelineKey::room(
        AccountKey("@me:example.invalid".into()),
        "!room:example.invalid",
    );
    let events = Rc::new(RefCell::new(Vec::new()));
    let composer_clicks = Rc::new(Cell::new(0usize));
    let mut subscription = None;
    let mut timeline_entity = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let timeline =
            cx.new(|cx| TimelineView::new(store.clone(), media.clone(), key.clone(), cx));
        let seen = events.clone();
        subscription = Some(cx.subscribe(&timeline, move |_, _, event: &RowEvent, _| {
            seen.borrow_mut().push(event.clone());
        }));
        timeline_entity = Some(timeline.clone());
        let frame = cx.new(|_| FrameWithComposer {
            timeline,
            width: pane_width,
            pane_height,
            composer_height,
            composer_clicks: composer_clicks.clone(),
        });
        Root::new(frame, window, cx)
    });
    std::mem::forget(subscription);
    let timeline = timeline_entity.unwrap();
    vcx.update(|window, cx| {
        store.update(cx, |_, cx| {
            cx.emit(StoreEvent::Timeline(TimelineEvent::InitialItems {
                request_id: None,
                cause_request_id: None,
                key: key.clone(),
                actor_generation: 1,
                generation: TimelineGeneration(1),
                items,
            }))
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });

    // Test two scroll positions:
    //  1) Tall row (item 3) cut off by the bottom of the 600 px pane.
    //  2) Short row (item 10) cut off near the bottom of the 600 px pane so only
    //     a small sliver is visible above y = 600.
    let composer_b = bounds(vcx, "composer-standin");
    assert_eq!(composer_b.top(), pane_height);

    for (label, scroll_offset, expected_cutoff_ix) in [
        (
            "tall-row-cutoff",
            ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            },
            3usize,
        ),
        (
            "sliver-row-cutoff",
            ListOffset {
                item_ix: 4,
                offset_in_item: px(25.),
            },
            // Resolved dynamically below: any item straddling y = 600.
            usize::MAX,
        ),
    ] {
        vcx.read(|cx| timeline.read(cx).list().scroll_to(scroll_offset));
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });

        let (viewport, cutoff_ix, cutoff_b) = vcx.read(|cx| {
            let list = timeline.read(cx).list();
            let vp = list.viewport_bounds();
            // `ListState::bounds_for_item` omits the list's `pt_2()` (8 px) top padding.
            let pad_y = point(px(0.), px(8.));
            let found = (0..16)
                .filter_map(|ix| list.bounds_for_item(ix).map(|b| (ix, b + pad_y)))
                .find(|&(ix, b)| {
                    (expected_cutoff_ix == usize::MAX || ix == expected_cutoff_ix)
                        && b.top() < vp.bottom()
                        && b.bottom() > vp.bottom() + px(4.)
                })
                .unwrap_or_else(|| {
                    panic!(
                        "{label}: expected a row straddling pane bottom {:?}",
                        vp.bottom()
                    )
                });
            (vp, found.0, found.1)
        });
        assert!(
            cutoff_b.top() < viewport.bottom() && cutoff_b.bottom() > viewport.bottom(),
            "{label}: row {cutoff_ix} ({cutoff_b:?}) must be cut by pane bottom ({viewport:?})"
        );

        // Hover the visible part of the cut-off row.
        let visible_top = cutoff_b.top().max(viewport.top());
        let visible_bottom = cutoff_b.bottom().min(viewport.bottom());
        let hover_pt = point(
            cutoff_b.left() + px(80.),
            (visible_top + visible_bottom) / 2.,
        );
        vcx.simulate_mouse_move(hover_pt, None, Default::default());
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });

        let toolbar_b = bounds(vcx, "row-toolbar");
        assert!(
            toolbar_b.top() >= viewport.top() && toolbar_b.bottom() <= viewport.bottom() + px(0.5),
            "{label}: compact toolbar ({toolbar_b:?}) on cut-off row {cutoff_ix} ({cutoff_b:?}) must stay inside pane ({viewport:?})"
        );
        assert!(
            !rects_overlap(toolbar_b, composer_b),
            "{label}: compact toolbar ({toolbar_b:?}) must not overlap composer stand-in ({composer_b:?})"
        );

        // Clicking a button on the clamped toolbar inside the pane works.
        events.borrow_mut().clear();
        let before_clicks = composer_clicks.get();
        let thread_btn = bounds(vcx, "toolbar-thread");
        vcx.simulate_click(thread_btn.center(), Default::default());
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(
            matches!(events.borrow().as_slice(), [RowEvent::OpenThread { .. }]),
            "{label}: clicking Thread on clamped toolbar must emit OpenThread"
        );
        assert_eq!(
            composer_clicks.get(),
            before_clicks,
            "{label}: clicking clamped toolbar must not hit composer stand-in"
        );

        // Re-hover the visible part of the cut-off row, then move in one step to
        // the composer stand-in below the pane (aligned horizontally with the
        // toolbar) and click: the click must reach the stand-in, never the toolbar.
        events.borrow_mut().clear();
        vcx.simulate_mouse_move(hover_pt, None, Default::default());
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        assert!(vcx.debug_bounds("row-toolbar").is_some());

        for offset_below in [px(8.), px(24.), px(45.)] {
            let before = composer_clicks.get();
            let below_pt = point(toolbar_b.center().x, composer_b.top() + offset_below);
            vcx.simulate_mouse_move(hover_pt, None, Default::default());
            vcx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
            });
            vcx.simulate_click(below_pt, Default::default());
            vcx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
            });
            assert_eq!(
                composer_clicks.get(),
                before + 1,
                "{label}: clicking composer stand-in at {below_pt:?} must reach the stand-in"
            );
            assert!(
                events.borrow().is_empty(),
                "{label}: clicking below the pane at {below_pt:?} must not emit a row event"
            );
        }
    }
}

#[gpui_kit::test]
fn compact_hover_toolbar_never_covers_latest_button_or_unsent_bar(cx: &mut TestAppContext) {
    use koushi_gpui_bridge::protocol::{
        TimelineNavigationSnapshot, TimelinePendingSendTransaction, TimelineReadStateSync,
        TimelineSendFailureReason, TimelineSendState, TimelineUnreadPosition,
    };

    let make_items = || -> Vec<TimelineItem> {
        (1..=40u32)
            .map(|n| {
                let (sender, label) = if n % 2 == 0 {
                    ("@alice:example.invalid", "Alice")
                } else {
                    ("@bob:example.invalid", "Bob")
                };
                message(
                    n,
                    serde_json::json!({
                        "sender": sender,
                        "sender_label": label,
                        "body": format!("Short message {n}"),
                        "actions": {
                            "can_copy": true,
                            "can_forward": false,
                            "can_reply": true,
                            "can_pin": false,
                            "can_permalink": false,
                            "can_view_source": false,
                        },
                    }),
                )
            })
            .collect()
    };

    fn open_pane<'a>(
        cx: &'a mut TestAppContext,
        tag: &str,
        width: Pixels,
        items: Vec<TimelineItem>,
    ) -> (
        Entity<Store>,
        Entity<TimelineView>,
        TimelineKey,
        Rc<RefCell<Vec<RowEvent>>>,
        &'a mut VisualTestContext,
    ) {
        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let dir =
            std::env::temp_dir().join(format!("koushi-gpui-rows-{tag}-{}", std::process::id()));
        let (bridge, rx) = Bridge::start(dir).unwrap();
        drop(rx);
        let (tx, msgs) = futures::channel::mpsc::unbounded();
        tx.unbounded_send(BridgeMsg::State(Arc::new(density_state(true, &[]))))
            .unwrap();
        let store = cx.new(|cx| Store::new(bridge, msgs, cx));
        cx.run_until_parked();
        let media = cx.new(|_| MediaCache::new(store.clone()));
        let key = TimelineKey::room(
            AccountKey("@me:example.invalid".into()),
            "!room:example.invalid",
        );
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut subscription = None;
        let mut timeline_entity = None;
        let (_root, vcx) = cx.add_window_view(|window, cx| {
            let timeline =
                cx.new(|cx| TimelineView::new(store.clone(), media.clone(), key.clone(), cx));
            let seen = events.clone();
            subscription = Some(cx.subscribe(&timeline, move |_, _, event: &RowEvent, _| {
                seen.borrow_mut().push(event.clone());
            }));
            timeline_entity = Some(timeline.clone());
            let frame = cx.new(|_| Frame { timeline, width });
            Root::new(frame, window, cx)
        });
        std::mem::forget(subscription);
        let timeline = timeline_entity.unwrap();
        vcx.update(|window, cx| {
            store.update(cx, |_, cx| {
                cx.emit(StoreEvent::Timeline(TimelineEvent::InitialItems {
                    request_id: None,
                    cause_request_id: None,
                    key: key.clone(),
                    actor_generation: 1,
                    generation: TimelineGeneration(1),
                    items,
                }))
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        (store, timeline, key, events, vcx)
    }

    // 1. Scrolled up across 12 scroll positions (5 px apart) at 560 px and 390 px:
    //    hovering the bottom cut-off row and moving to "Latest" (both one-move
    //    and sliding across the row) must jump to the end and never fire a row event.
    for (tag, pane_width) in [("latest-560", px(560.)), ("latest-390", px(390.))] {
        let (_store, timeline, _key, events, vcx) = open_pane(cx, tag, pane_width, make_items());

        for step in 0..12u32 {
            let scroll_offset = ListOffset {
                item_ix: 8,
                offset_in_item: px(step as f32 * 5.),
            };
            for sliding in [false, true] {
                vcx.read(|cx| timeline.read(cx).list().scroll_to(scroll_offset));
                vcx.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    window.draw(cx).clear(cx);
                });
                assert!(
                    !vcx.read(|cx| timeline.read(cx).list().is_following_tail()),
                    "{tag} step {step}: list must be scrolled up"
                );
                let latest_b = bounds(vcx, "jump-to-latest");

                let (viewport, cutoff_b) = vcx.read(|cx| {
                    let list = timeline.read(cx).list();
                    let vp = list.viewport_bounds();
                    let pad_y = point(px(0.), px(8.));
                    let cutoff = (0..40)
                        .filter_map(|ix| list.bounds_for_item(ix).map(|b| b + pad_y))
                        .find(|b| b.top() < vp.bottom() && b.bottom() > vp.bottom())
                        .or_else(|| {
                            (0..40)
                                .filter_map(|ix| list.bounds_for_item(ix).map(|b| b + pad_y))
                                .rfind(|b| b.top() < vp.bottom() && b.bottom() > vp.top())
                        })
                        .expect("at least one row is visible at the pane bottom");
                    (vp, cutoff)
                });
                let visible_top = cutoff_b.top().max(viewport.top());
                let visible_bottom = cutoff_b.bottom().min(viewport.bottom());
                let hover_pt = point(
                    cutoff_b.left() + px(40.),
                    (visible_top + visible_bottom) / 2.,
                );

                // Hover the cut-off row so its compact toolbar appears.
                vcx.simulate_mouse_move(hover_pt, None, Default::default());
                vcx.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    window.draw(cx).clear(cx);
                });
                let toolbar_b = bounds(vcx, "row-toolbar");
                assert!(
                    !rects_overlap(toolbar_b, latest_b),
                    "{tag} step {step}: compact toolbar ({toolbar_b:?}) must stay clear of Latest ({latest_b:?})"
                );

                // Click at 16 px or 24 px above pane bottom inside "Latest" (matching
                // the lower and middle bands of the button).
                let target_y = if step % 2 == 0 {
                    (viewport.bottom() - px(16.))
                        .clamp(latest_b.top() + px(1.), latest_b.bottom() - px(1.))
                } else {
                    (viewport.bottom() - px(24.))
                        .clamp(latest_b.top() + px(1.), latest_b.bottom() - px(1.))
                };
                let click_pt = point(latest_b.center().x, target_y);
                events.borrow_mut().clear();

                if sliding {
                    for k in 1..=6 {
                        let t = k as f32 / 6.;
                        let pt = point(
                            hover_pt.x + (click_pt.x - hover_pt.x) * t,
                            hover_pt.y + (click_pt.y - hover_pt.y) * t,
                        );
                        vcx.simulate_mouse_move(pt, None, Default::default());
                        vcx.update(|window, cx| window.draw(cx).clear(cx));
                    }
                }
                vcx.simulate_click(click_pt, Default::default());
                vcx.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    window.draw(cx).clear(cx);
                });

                assert!(
                    vcx.read(|cx| timeline.read(cx).list().is_following_tail()),
                    "{tag} step {step} (sliding={sliding}): clicking Latest at {click_pt:?} must jump to bottom"
                );
                assert!(
                    events.borrow().is_empty(),
                    "{tag} step {step} (sliding={sliding}): clicking Latest must not emit a row event"
                );
            }
        }
    }

    // 2. With an unsent message ("Cancel all" in the unsent-messages bar) across
    //    12 scroll positions (5 px apart) at 560 px and 390 px: hovering the
    //    cut-off row and clicking "Cancel all" must send CancelSend and never
    //    emit a row event.
    for (tag, pane_width) in [("unsent-560", px(560.)), ("unsent-390", px(390.))] {
        let (store, timeline, key, events, vcx) = open_pane(cx, tag, pane_width, make_items());
        let nav = TimelineNavigationSnapshot {
            display_window: None,
            pending_send_transactions: vec![TimelinePendingSendTransaction {
                transaction_id: "txn-unsent-1".into(),
                send_state: TimelineSendState::NotSent {
                    reason: TimelineSendFailureReason::Recoverable,
                },
            }],
            read_marker_event_id: None,
            read_marker_display_event_id: None,
            first_unread_event_id: None,
            first_unread_display_event_id: None,
            unread_event_count: 0,
            unread_position: TimelineUnreadPosition::None,
            newer_event_count: 0,
            can_jump_to_bottom: true,
            local_viewed_event_id: None,
            server_confirmed_read_event_id: None,
            read_state_sync: TimelineReadStateSync::NotRequested,
        };
        vcx.update(|window, cx| {
            store.update(cx, |_, cx| {
                cx.emit(StoreEvent::Timeline(TimelineEvent::NavigationUpdated {
                    key: key.clone(),
                    snapshot: Box::new(nav),
                }))
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });

        for step in 0..12u32 {
            let scroll_offset = ListOffset {
                item_ix: 8,
                offset_in_item: px(step as f32 * 5.),
            };
            vcx.read(|cx| timeline.read(cx).list().scroll_to(scroll_offset));
            vcx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
            });
            let unsent_b = bounds(vcx, "unsent-bar");
            let cancel_b = bounds(vcx, "cancel-all");

            // Find the row straddling the top edge of the unsent bar (the lowest
            // hoverable row above the bar), falling back to the bottom cut-off row.
            let (viewport, hover_row_b) = vcx.read(|cx| {
                let list = timeline.read(cx).list();
                let vp = list.viewport_bounds();
                let pad_y = point(px(0.), px(8.));
                let row = (0..40)
                    .filter_map(|ix| list.bounds_for_item(ix).map(|b| b + pad_y))
                    .find(|b| b.top() < unsent_b.top() && b.bottom() > unsent_b.top())
                    .or_else(|| {
                        (0..40)
                            .filter_map(|ix| list.bounds_for_item(ix).map(|b| b + pad_y))
                            .rfind(|b| b.top() < unsent_b.top() && b.bottom() > vp.top())
                    })
                    .expect("a row is visible above the unsent bar");
                (vp, row)
            });
            let visible_top = hover_row_b.top().max(viewport.top());
            let visible_bottom = hover_row_b.bottom().min(unsent_b.top());
            let hover_pt = point(
                hover_row_b.left() + px(40.),
                (visible_top + visible_bottom) / 2.,
            );

            for sliding in [false, true] {
                vcx.simulate_mouse_move(hover_pt, None, Default::default());
                vcx.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    window.draw(cx).clear(cx);
                });
                let toolbar_b = bounds(vcx, "row-toolbar");
                assert!(
                    !rects_overlap(toolbar_b, unsent_b),
                    "{tag} step {step}: compact toolbar ({toolbar_b:?}) must stay clear of unsent-bar ({unsent_b:?})"
                );

                let before_cancels =
                    vcx.read(|cx| store.read(cx).watched_action_count("cancel sending"));
                events.borrow_mut().clear();
                let click_pt = cancel_b.center();
                if sliding {
                    for k in 1..=6 {
                        let t = k as f32 / 6.;
                        let pt = point(
                            hover_pt.x + (click_pt.x - hover_pt.x) * t,
                            hover_pt.y + (click_pt.y - hover_pt.y) * t,
                        );
                        vcx.simulate_mouse_move(pt, None, Default::default());
                        vcx.update(|window, cx| window.draw(cx).clear(cx));
                    }
                }
                vcx.simulate_click(click_pt, Default::default());
                vcx.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    window.draw(cx).clear(cx);
                });

                let after_cancels =
                    vcx.read(|cx| store.read(cx).watched_action_count("cancel sending"));
                assert_eq!(
                    after_cancels,
                    before_cancels + 1,
                    "{tag} step {step} (sliding={sliding}): clicking Cancel all must dispatch CancelSend"
                );
                assert!(
                    events.borrow().is_empty(),
                    "{tag} step {step} (sliding={sliding}): clicking Cancel all must not emit a row event"
                );
            }
        }
    }
}

#[gpui_kit::test]
fn compact_hover_toolbar_clears_poll_end_button_in_narrow_pane(cx: &mut TestAppContext) {
    use koushi_gpui_bridge::state::{
        SecureBackupGateState, SessionAuthenticationMethod, SessionInfo, SessionState,
    };

    let mut state = density_state(true, &[]);
    state.session = SessionState::Ready(SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@me:example.invalid".into(),
        device_id: "DEVICE".into(),
        authentication_method: SessionAuthenticationMethod::Unknown,
    });
    state.secure_backup_gate = SecureBackupGateState::Ready;

    let poll_item = message(
        1,
        serde_json::json!({
            "sender": "@me:example.invalid",
            "sender_label": "Me",
            "body": "Lunch?",
            "actions": {
                "can_copy": true,
                "can_forward": false,
                "can_reply": true,
                "can_pin": false,
                "can_permalink": false,
                "can_view_source": false,
            },
            "poll": {
                "question": "Lunch?",
                "kind": "disclosed",
                "maxSelections": 1,
                "options": [
                    { "id": "a", "text": "Ramen", "voteCount": 2, "votedByMe": true, "isWinner": false },
                    { "id": "b", "text": "Sushi", "voteCount": 1, "votedByMe": false, "isWinner": false },
                ],
                "ownVoteOptionIds": ["a"],
                "totalVotes": 3,
                "resultsVisible": true,
                "isEnded": false,
                "canVote": true,
                "canEnd": true,
            },
        }),
    );

    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!(
        "koushi-gpui-rows-compact-poll-{}",
        std::process::id()
    ));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let (tx, msgs) = futures::channel::mpsc::unbounded();
    tx.unbounded_send(BridgeMsg::State(Arc::new(state)))
        .unwrap();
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
        let timeline =
            cx.new(|cx| TimelineView::new(store.clone(), media.clone(), key.clone(), cx));
        let seen = events.clone();
        subscription = Some(cx.subscribe(&timeline, move |_, _, event: &RowEvent, _| {
            seen.borrow_mut().push(event.clone());
        }));
        let frame = cx.new(|_| Frame {
            timeline,
            width: px(390.),
        });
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
                items: vec![poll_item],
            }))
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });

    let row_b = bounds(vcx, "row");
    let poll_end_b = bounds(vcx, "poll-end");
    let hover_pt = point(row_b.left() + px(40.), row_b.top() + px(24.));
    vcx.simulate_mouse_move(hover_pt, None, Default::default());
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });

    let toolbar_b = bounds(vcx, "row-toolbar");
    assert!(
        !rects_overlap(toolbar_b, poll_end_b),
        "compact hover toolbar ({toolbar_b:?}) must not overlap poll End button ({poll_end_b:?}) in a 390 px pane"
    );

    // Even clicking near the bottom edge of the End button stays clear of the toolbar.
    events.borrow_mut().clear();
    let near_bottom = point(poll_end_b.center().x, poll_end_b.bottom() - px(2.));
    vcx.simulate_click(near_bottom, Default::default());
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        events.borrow().is_empty(),
        "clicking near the bottom of poll End button must not emit a row toolbar event"
    );
}

#[gpui_kit::test]
fn compact_hover_toolbar_on_top_cutoff_row_does_not_click_next_row_readers(
    cx: &mut TestAppContext,
) {
    const EMOJIS: &[&str] = &[
        "👍", "🎉", "❤️", "🚀", "🔥", "👀", "👏", "😄", "💯", "✨", "🙌", "🥳",
    ];
    let cases: &[(&str, Pixels, usize)] = &[
        ("top-cutoff-390-5rx", px(390.), 5),
        ("top-cutoff-390-1rx", px(390.), 1),
        ("top-cutoff-560-5rx", px(560.), 5),
        ("top-cutoff-560-12rx", px(560.), 12),
        ("top-cutoff-800-12rx", px(800.), 12),
    ];

    for &(tag, pane_width, rx_count) in cases {
        let items: Vec<TimelineItem> = (1..=20u32)
            .map(|n| {
                let (sender, label) = if n % 2 == 1 {
                    ("@alexandra:example.invalid", "Alexandra Smith")
                } else {
                    ("@member:example.invalid", "Member")
                };
                message(
                    n,
                    serde_json::json!({
                        "sender": sender,
                        "sender_label": label,
                        "body": format!("Compact top-cutoff message {n}"),
                        "reactions": reaction_list(&EMOJIS[..rx_count]),
                        "actions": {
                            "can_copy": true,
                            "can_forward": false,
                            "can_reply": true,
                            "can_pin": false,
                            "can_permalink": false,
                            "can_view_source": false,
                        },
                    }),
                )
            })
            .collect();
        let ids: Vec<String> = (1..=20u32).map(event_id).collect();
        let readers: Vec<(&str, u64)> = ids.iter().map(|id| (id.as_str(), 0)).collect();
        let (_store, timeline, _tx, _key, events, vcx) = open_live_timeline_with_width_and_events(
            cx,
            tag,
            pane_width,
            density_state(true, &readers),
            items,
        );

        // Scroll item 1 to the top, measure its bottom, then advance so ~10 px
        // of item 1 remains visible at the top of the viewport.
        vcx.read(|cx| {
            timeline.read(cx).list().scroll_to(ListOffset {
                item_ix: 1,
                offset_in_item: px(0.),
            });
        });
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let advance = vcx.read(|cx| {
            let list = timeline.read(cx).list();
            let vp = list.viewport_bounds();
            let pad_y = point(px(0.), px(8.));
            let b1 = list.bounds_for_item(1).expect("row 1 bounds") + pad_y;
            (b1.bottom() - vp.top()) - px(10.)
        });
        vcx.read(|cx| {
            timeline.read(cx).list().scroll_to(ListOffset {
                item_ix: 1,
                offset_in_item: advance,
            });
        });
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });

        let (viewport, row1_b, row2_b) = vcx.read(|cx| {
            let list = timeline.read(cx).list();
            let vp = list.viewport_bounds();
            let pad_y = point(px(0.), px(8.));
            (
                vp,
                list.bounds_for_item(1).expect("row 1 bounds") + pad_y,
                list.bounds_for_item(2).expect("row 2 bounds") + pad_y,
            )
        });
        let visible_h = row1_b.bottom() - viewport.top();
        assert!(
            visible_h >= px(8.) && visible_h <= px(12.),
            "{tag}: expected ~10 px of row 1 visible at top, got {visible_h:?} (row1={row1_b:?}, vp={viewport:?})"
        );

        let hover_pt = point(row1_b.left() + px(40.), viewport.top() + visible_h / 2.);
        vcx.simulate_mouse_move(hover_pt, None, Default::default());
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });

        let toolbar_b = bounds(vcx, "row-toolbar");

        // Click Reply near its lower edge: only Reply for row 1 fires and row 2's
        // readers dialog does not open.
        events.borrow_mut().clear();
        let reply_b = bounds(vcx, "toolbar-reply");
        let reply_click = point(
            reply_b.center().x,
            (reply_b.bottom() - px(2.)).max(viewport.top() + px(1.)),
        );
        vcx.simulate_click(reply_click, Default::default());
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        assert!(
            vcx.debug_bounds("reader-people-pinned").is_none(),
            "{tag}: clicking Reply on top cut-off row must not open row 2's readers dialog"
        );
        assert!(
            matches!(
                events.borrow().as_slice(),
                [RowEvent::Reply(item)]
                    if matches!(&item.id, TimelineItemId::Event { event_id: eid } if *eid == event_id(2))
            ),
            "{tag}: clicking Reply near lower edge must emit only Reply for row 1, got {} events",
            events.borrow().len()
        );

        // Re-hover row 1 and click Thread near its lower edge: only OpenThread for
        // row 1 fires and row 2's readers dialog does not open.
        events.borrow_mut().clear();
        vcx.simulate_mouse_move(hover_pt, None, Default::default());
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let thread_b = bounds(vcx, "toolbar-thread");
        let thread_click = point(
            thread_b.center().x,
            (thread_b.bottom() - px(2.)).max(viewport.top() + px(1.)),
        );
        vcx.simulate_click(thread_click, Default::default());
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        assert!(
            vcx.debug_bounds("reader-people-pinned").is_none(),
            "{tag}: clicking Thread on top cut-off row must not open row 2's readers dialog"
        );
        assert!(
            matches!(
                events.borrow().as_slice(),
                [RowEvent::OpenThread { root_event_id }] if *root_event_id == event_id(2)
            ),
            "{tag}: clicking Thread near lower edge must emit only OpenThread for row 1, got {} events",
            events.borrow().len()
        );

        assert!(
            toolbar_b.bottom() <= row1_b.bottom() + px(0.5),
            "{tag}: compact toolbar ({toolbar_b:?}) on top cut-off row ({row1_b:?}) must not overhang into row 2 ({row2_b:?})"
        );
        assert!(
            toolbar_b.bottom() <= row2_b.top() + px(0.5),
            "{tag}: compact toolbar ({toolbar_b:?}) must not overlap row 2 ({row2_b:?})"
        );
    }
}

const BARE_URL: &str = "https://example.invalid/docs/123";
const TRAILING_PROSE: &str = "See details";

/// Returns a click point centered on `span` inside the rendered `row-body`.
///
/// Finds both the line's vertical center and the span's horizontal bounds directly from
/// the rendered `TextView`'s hit-tested selection layout, without hardcoded pixel offsets
/// or font-size assumptions.
fn rendered_span_point(
    vcx: &mut VisualTestContext,
    body: Bounds<Pixels>,
    span: &str,
) -> Point<Pixels> {
    assert!(!span.is_empty(), "span must be non-empty");
    let before_url = vcx.opened_url();
    let right_edge = body.right() - px(1.);

    let selectable_left = |vcx: &mut VisualTestContext, y: Pixels| -> Option<Pixels> {
        let mut x = body.left() + px(0.5);
        let limit = (body.left() + px(64.)).min(right_edge);
        while x <= limit {
            let pt = point(x, y);
            vcx.simulate_mouse_move(pt, None, Default::default());
            if vcx.update(|window, cx| TextSelection::is_selectable_at(pt, window, cx)) {
                return Some(x);
            }
            x += px(2.);
        }
        None
    };

    let probe_line = |vcx: &mut VisualTestContext, left_edge: Pixels, y: Pixels| -> String {
        let start = point(left_edge, y);
        let end = point(right_edge, y);
        vcx.simulate_mouse_down(start, MouseButton::Left, Default::default());
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        vcx.simulate_mouse_move(end, MouseButton::Left, Default::default());
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let text = vcx.update(TextSelection::selected_text);
        vcx.simulate_mouse_up(end, MouseButton::Left, Default::default());
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            TextSelection::clear(window, cx);
            window.draw(cx).clear(cx);
        });
        text
    };

    let mut matched = Vec::new();
    let mut y = body.top() + px(2.);
    while y <= body.bottom() - px(2.) {
        if let Some(left_edge) = selectable_left(vcx, y) {
            let line = probe_line(vcx, left_edge, y);
            let trimmed = line.trim();
            if !trimmed.is_empty() && !trimmed.contains('\n') && trimmed.contains(span) {
                matched.push((y, left_edge));
            }
        }
        y += px(4.);
    }
    assert!(
        !matched.is_empty(),
        "no rendered line inside {body:?} contained {span:?}"
    );
    let (line_y, left_edge) = matched[matched.len() / 2];

    let anchor = point(left_edge, line_y);
    let full_end = point(right_edge, line_y);
    vcx.simulate_mouse_down(anchor, MouseButton::Left, Default::default());
    vcx.update(|window, cx| window.draw(cx).clear(cx));

    let select_to = |vcx: &mut VisualTestContext, x: Pixels| -> String {
        vcx.simulate_mouse_move(point(x, line_y), MouseButton::Left, Default::default());
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            TextSelection::selected_text(window, cx)
        })
    };

    let full_line = select_to(vcx, right_edge);
    let trimmed_line = full_line.trim_end_matches('\n');
    let start = trimmed_line.find(span).unwrap_or_else(|| {
        panic!("rendered line at y={line_y:?} ({trimmed_line:?}) does not contain {span:?}")
    });
    let first_char_end = start + span.chars().next().unwrap().len_utf8();
    let span_end = start + span.len();

    let find_x = |vcx: &mut VisualTestContext, target_bytes: usize| -> Pixels {
        let mut lo = left_edge;
        let mut hi = right_edge;
        for _ in 0..16 {
            let mid = (lo + hi) / 2.;
            if select_to(vcx, mid).trim_end_matches('\n').len() >= target_bytes {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        hi
    };

    let first_char_x = find_x(vcx, first_char_end);
    let last_char_x = find_x(vcx, span_end);

    // Release while the full line is selected so probing never triggers a link click,
    // then clear selection before the caller performs its real click.
    let _ = select_to(vcx, right_edge);
    vcx.simulate_mouse_up(full_end, MouseButton::Left, Default::default());
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
        TextSelection::clear(window, cx);
        window.draw(cx).clear(cx);
    });
    assert_eq!(
        vcx.opened_url(),
        before_url,
        "probing rendered span bounds must not trigger a link click"
    );

    let center = point((first_char_x + last_char_x) / 2., line_y);
    vcx.simulate_mouse_move(center, None, Default::default());
    assert!(
        vcx.update(|window, cx| TextSelection::is_selectable_at(center, window, cx)),
        "expected {span:?} center {center:?} (span x {first_char_x:?}..{last_char_x:?}) to hit rendered text"
    );
    center
}

#[gpui_kit::test]
fn a_bare_https_url_in_a_thread_reply_opens_only_the_url(cx: &mut TestAppContext) {
    let text = format!("{BARE_URL} {TRAILING_PROSE}");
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
    let prose_pt = rendered_span_point(vcx, body, TRAILING_PROSE);
    let url_pt = rendered_span_point(vcx, body, BARE_URL);

    // Clicking the trailing prose after the URL must not open a link.
    vcx.simulate_click(prose_pt, Default::default());
    assert_eq!(
        vcx.opened_url(),
        None,
        "prose after URL should not be linked"
    );

    // Clicking the URL itself opens exactly the URL without the following prose.
    vcx.simulate_click(url_pt, Default::default());
    assert_eq!(vcx.opened_url().as_deref(), Some(BARE_URL));
}

#[gpui_kit::test]
fn a_bare_https_url_below_a_formatted_blockquote_opens_only_the_url(cx: &mut TestAppContext) {
    let text = format!("{BARE_URL} {TRAILING_PROSE}");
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
    let quote_pt = rendered_span_point(vcx, body, "Quoted text");
    vcx.simulate_click(quote_pt, Default::default());
    assert_eq!(
        vcx.opened_url(),
        None,
        "blockquote text should not open a URL"
    );

    // Clicking the trailing prose on the paragraph line must not open a URL.
    let prose_pt = rendered_span_point(vcx, body, TRAILING_PROSE);
    let url_pt = rendered_span_point(vcx, body, BARE_URL);
    vcx.simulate_click(prose_pt, Default::default());
    assert_eq!(
        vcx.opened_url(),
        None,
        "prose after URL should not be linked"
    );

    // Clicking the bare URL below the blockquote opens exactly the URL.
    vcx.simulate_click(url_pt, Default::default());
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
            "body": format!("> Quoted text\n\nExisting\n{BARE_URL} {TRAILING_PROSE}"),
            "formatted": {
                "html": format!(
                    "<blockquote><p>Quoted text</p></blockquote>\n<p><a href=\"{existing_url}\">Existing</a></p>\n<p>{BARE_URL} {TRAILING_PROSE}</p>"
                ),
                "plain_text": format!("Quoted text\nExisting\n{BARE_URL} {TRAILING_PROSE}"),
                "code_blocks": [],
            },
        }),
    );
    let (_room, vcx) = open(cx, "bare-url-existing-anchor", vec![quoted]);
    let body = bounds(vcx, "row-body");

    // Existing anchor in the middle paragraph opens its explicit href.
    let existing_pt = rendered_span_point(vcx, body, "Existing");
    vcx.simulate_click(existing_pt, Default::default());
    assert_eq!(vcx.opened_url().as_deref(), Some(existing_url));

    // Bare URL in the following paragraph opens exactly the bare URL.
    let bare_pt = rendered_span_point(vcx, body, BARE_URL);
    vcx.simulate_click(bare_pt, Default::default());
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
    let code_pt = rendered_span_point(vcx, body, BARE_URL);
    vcx.simulate_click(code_pt, Default::default());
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
    let anchor_pt = rendered_span_point(vcx, body, "click");
    vcx.simulate_click(anchor_pt, Default::default());
    assert_eq!(vcx.opened_url(), None, "javascript: link must not open");
}

#[gpui_kit::test]
fn a_too_large_image_shows_too_large_without_retry_while_other_failures_offer_retry(
    cx: &mut TestAppContext,
) {
    let image = message(
        1,
        serde_json::json!({
            "body": "huge.png",
            "media": {
                "kind": "Image",
                "filename": "huge.png",
                "source": {
                    "mxc_uri": "mxc://example.invalid/huge",
                    "encrypted": false,
                    "encryption_version": null,
                },
                "mimetype": "image/png",
                "size": 300_000_000u64,
                "width": 800,
                "height": 600,
                "thumbnail": null,
            },
        }),
    );
    let (room, vcx) = open_with_media(
        cx,
        "too-large-image",
        AppState::default(),
        vec![image],
        |media, cx| {
            media.answer(&event_id(1), Variant::Original, MediaState::TooLarge, cx);
        },
    );

    assert_ne!(
        i18n::t("timeline.mediaDownloadTooLarge"),
        i18n::t("timeline.mediaDownloadFailed")
    );
    // TooLarge shows the too-large state and no Retry button.
    assert!(vcx.debug_bounds("picture-too-large").is_some());
    assert!(vcx.debug_bounds("picture-retry").is_none());

    // Calling retry must not clear a TooLarge refusal.
    vcx.update(|window, cx| {
        room.media.update(cx, |media, cx| {
            media.retry(&event_id(1), cx);
        });
        window.draw(cx).clear(cx);
    });
    assert!(vcx.debug_bounds("picture-too-large").is_some());
    assert!(vcx.debug_bounds("picture-retry").is_none());

    // A generic failure still offers Retry.
    vcx.update(|window, cx| {
        room.media.update(cx, |media, cx| {
            media.answer(&event_id(1), Variant::Original, MediaState::Failed, cx);
        });
        window.draw(cx).clear(cx);
    });
    assert!(vcx.debug_bounds("picture-retry").is_some());
    assert!(vcx.debug_bounds("picture-too-large").is_none());
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn a_too_large_audio_attachment_hides_retry_while_failed_shows_retry(cx: &mut TestAppContext) {
    let audio = message(
        1,
        serde_json::json!({
            "body": "recording.ogg",
            "media": {
                "kind": "Audio",
                "filename": "recording.ogg",
                "source": {
                    "mxc_uri": "mxc://example.invalid/audio",
                    "encrypted": false,
                    "encryption_version": null,
                },
                "mimetype": "audio/ogg",
                "size": null,
                "width": null,
                "height": null,
                "thumbnail": null,
            },
        }),
    );
    let (room, vcx) = open_with_media(
        cx,
        "too-large-audio",
        AppState::default(),
        vec![audio],
        |media, cx| {
            media.answer(&event_id(1), Variant::Original, MediaState::TooLarge, cx);
        },
    );

    click(vcx, "audio-play");
    assert!(vcx.debug_bounds("audio-too-large").is_some());
    assert!(vcx.debug_bounds("audio-retry").is_none());

    vcx.update(|window, cx| {
        room.media.update(cx, |media, cx| {
            media.answer(&event_id(1), Variant::Original, MediaState::Failed, cx);
        });
        window.draw(cx).clear(cx);
    });
    assert!(vcx.debug_bounds("audio-retry").is_some());
    assert!(vcx.debug_bounds("audio-too-large").is_none());
}

#[gpui_kit::test]
fn too_large_attachment_preserves_too_large_in_text_and_pdf_previews(cx: &mut TestAppContext) {
    let (room, vcx) = open(cx, "too-large-previews", vec![]);
    vcx.update(|_, cx| {
        room.media.update(cx, |media, cx| {
            media.answer("$text-big", Variant::Original, MediaState::TooLarge, cx);
            media.answer("$pdf-big", Variant::Original, MediaState::TooLarge, cx);
            assert!(matches!(
                media.text_preview("!room:example.invalid", "$text-big", cx),
                TextState::TooLarge
            ));
            assert!(matches!(
                media.pdf_preview("!room:example.invalid", "$pdf-big", cx),
                PdfState::Failed(PdfFailure::TooLarge)
            ));
        });
    });
}

#[gpui_kit::test]
fn pin_action_watches_failure_and_keeps_the_count_unchanged(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    use koushi_gpui_bridge::state::{
        SecureBackupGateState, SessionAuthenticationMethod, SessionInfo, SessionState,
    };

    let mut state = density_state(true, &[]);
    state.session = SessionState::Ready(SessionInfo {
        homeserver: "https://example.invalid".into(),
        user_id: "@me:example.invalid".into(),
        device_id: "DEVICE".into(),
        authentication_method: SessionAuthenticationMethod::Unknown,
    });
    state.secure_backup_gate = SecureBackupGateState::Ready;
    let item = message(
        1,
        serde_json::json!({
            "actions": {
                "can_copy": true,
                "can_forward": false,
                "can_reply": false,
                "can_pin": true,
                "can_permalink": false,
                "can_view_source": false,
            },
        }),
    );
    let (store, _timeline, _tx, _key, _events, vcx) = open_live_timeline_with_width_and_events(
        cx,
        "pin-action-watch",
        px(800.),
        state,
        vec![item],
    );

    let row = bounds(vcx, "row").center();
    vcx.simulate_mouse_move(row, None, Default::default());
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    vcx.update(|window, cx| window.click("$e1:example.invalid:pin", cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(
        vcx.read(|cx| store.read(cx).has_watched_action("pin the message")),
        "clicking Pin must register the action for failure feedback"
    );
    let pinned = vcx.read(|cx| {
        store
            .read(cx)
            .state()
            .room_interactions
            .get("!room:example.invalid")
            .map_or(0, |interactions| interactions.pinned_events.len())
    });
    assert_eq!(
        pinned, 0,
        "a dispatched pin must not raise the count by itself"
    );
}
