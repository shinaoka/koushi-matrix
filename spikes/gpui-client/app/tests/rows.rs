//! What a message row shows and what its parts ask for.

extern crate gpui_kit as gpui;

use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};

use gpui_kit::{
    AppContext as _, Bounds, Context, Entity, IntoElement, KeyDownEvent, KeyUpEvent, Keystroke,
    ListOffset, MouseButton, ParentElement as _, Pixels, Point, Render, Styled as _,
    TestAppContext, VisualTestContext, Window,
    base::{TextSelection, test_support::texts},
    component::Root,
    div, point, px,
    test::TestWindowExt as _,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    protocol::{
        AccountKey, TimelineBatchId, TimelineDiff, TimelineEvent, TimelineGeneration, TimelineItem,
        TimelineItemId, TimelineKey, TimelineNavigationSnapshot, TimelinePendingSendTransaction,
        TimelineReadStateSync, TimelineSendState, TimelineUnreadPosition,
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
    // Two reactions exceed the compact corner slot, so one summary opens the
    // full list where own and other states are shown on each pill.
    assert!(vcx.debug_bounds("reaction-summary").is_some());
    assert!(vcx.debug_bounds("reaction-own-👍").is_none());
    click(vcx, "reaction-summary");
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    assert!(vcx.debug_bounds("reaction-list-popover").is_some());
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

    let mut state = AppState::default();
    state.settings.values.appearance.density = koushi_gpui_bridge::state::DisplayDensity::Compact;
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
    let (room, vcx) = open_as(cx, "pin-action-watch", state, vec![item]);
    let store = room.store;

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

// ---------------------------------------------------------------------------
// #2890: compact timeline corner status
// ---------------------------------------------------------------------------

struct SizedFrame {
    timeline: Entity<TimelineView>,
    width: Pixels,
    height: Pixels,
}

impl Render for SizedFrame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(self.width)
            .h(self.height)
            .flex()
            .child(self.timeline.clone())
    }
}

fn density_state_named_readers(density: &str, receipts: &[(&str, &str, u64)]) -> AppState {
    let mut state = AppState::default();
    state.settings.values.appearance.density =
        serde_json::from_value(serde_json::json!(density)).unwrap();
    if !receipts.is_empty() {
        let room = state
            .live_signals
            .rooms
            .entry("!room:example.invalid".into())
            .or_default();
        for &(id, name, overflow) in receipts {
            let user_id = format!("@{}:example.invalid", name.to_lowercase().replace(' ', "-"));
            room.receipts_by_event.insert(
                id.to_owned(),
                serde_json::from_value(serde_json::json!({
                    "readers": [{
                        "user_id": user_id,
                        "display_name": name,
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

fn density_state_named(density: &str, receipts: &[(&str, u64)]) -> AppState {
    let named: Vec<(&str, &str, u64)> = receipts
        .iter()
        .map(|&(id, overflow)| (id, "Reader", overflow))
        .collect();
    density_state_named_readers(density, &named)
}

fn density_state(compact: bool, receipts: &[(&str, u64)]) -> AppState {
    density_state_named(if compact { "compact" } else { "default" }, receipts)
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

fn open_live_timeline_sized<'a>(
    cx: &'a mut TestAppContext,
    tag: &str,
    width: Pixels,
    height: Pixels,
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
            seen.borrow_mut().push(event.clone())
        }));
        timeline_entity = Some(timeline.clone());
        let frame = cx.new(|_| SizedFrame {
            timeline,
            width,
            height,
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

fn feed_state(
    vcx: &mut VisualTestContext,
    timeline: &Entity<TimelineView>,
    tx: &futures::channel::mpsc::UnboundedSender<BridgeMsg>,
    state: AppState,
    remeasure: usize,
) {
    tx.unbounded_send(BridgeMsg::State(Arc::new(state)))
        .unwrap();
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        if remeasure > 0 {
            timeline.read(cx).list().remeasure_items(0..remeasure);
        }
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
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

fn rects_overlap(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    a.left() < b.right() && b.left() < a.right() && a.top() < b.bottom() && b.top() < a.bottom()
}

fn draw_twice(vcx: &mut VisualTestContext) {
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
}

fn clear_commands(store: &Entity<Store>, vcx: &mut VisualTestContext) {
    vcx.update(|_, cx| {
        store.update(cx, |store, _| store.clear_dispatched_commands());
    });
}

fn sent_reaction(
    store: &Entity<Store>,
    vcx: &mut VisualTestContext,
    event: &str,
    emoji: &str,
) -> bool {
    let commands = vcx.read(|cx| store.read(cx).dispatched_commands().to_vec());
    commands.iter().any(|command| {
        matches!(
            command,
            koushi_gpui_client::store::DispatchedCommand::Reaction {
                event_id,
                key,
                removing: false,
            } if event_id == event && key == emoji
        )
    })
}

fn element_bounds(vcx: &mut VisualTestContext, id: String) -> Bounds<Pixels> {
    vcx.update(|window, _| window.find(id).bounds())
}

fn press_enter(vcx: &mut VisualTestContext) {
    let keystroke = Keystroke::parse("enter").unwrap();
    vcx.simulate_event(KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    vcx.simulate_event(KeyUpEvent { keystroke });
    draw_twice(vcx);
}

fn close_dialog(vcx: &mut VisualTestContext) {
    vcx.update(koushi_gpui_client::ui::close_dialog);
    draw_twice(vcx);
}

#[gpui_kit::test]
fn compact_corner_status_stays_stable_across_reaction_and_receipt_changes(cx: &mut TestAppContext) {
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
            message(
                2,
                serde_json::json!({
                    "sender": "@alice:example.invalid",
                    "sender_label": "Alice",
                    "body": "Second compact continuation",
                }),
            ),
            message(
                3,
                serde_json::json!({
                    "sender": "@alice:example.invalid",
                    "sender_label": "Alice",
                    "body": "Third compact continuation",
                }),
            ),
            message(
                4,
                serde_json::json!({
                    "sender": "@bob:example.invalid",
                    "sender_label": "Bob",
                    "body": "Reply from Bob",
                }),
            ),
        ];
        for n in 5..=22 {
            items.push(message(
                n,
                serde_json::json!({
                    "sender": if n.is_multiple_of(2) {
                        "@alice:example.invalid"
                    } else {
                        "@bob:example.invalid"
                    },
                    "sender_label": if n.is_multiple_of(2) { "Alice" } else { "Bob" },
                    "body": format!("Follow-up message {n}"),
                }),
            ));
        }
        items
    };
    const CHECKED: usize = 6;

    let (_store, timeline, tx, _key, _events, vcx) = open_live_timeline_sized(
        cx,
        "compact-corners-stability",
        px(800.),
        px(600.),
        density_state(true, &[]),
        sample_items(),
    );
    let baseline = item_rects(vcx, &timeline, CHECKED);
    let anchor = vcx.read(|cx| {
        let top = timeline.read(cx).list().logical_scroll_top();
        (top.item_ix, f32::from(top.offset_in_item))
    });
    let check_anchor = |vcx: &mut VisualTestContext, label: &str| {
        let now = vcx.read(|cx| {
            let top = timeline.read(cx).list().logical_scroll_top();
            (top.item_ix, f32::from(top.offset_in_item))
        });
        assert_eq!(now, anchor, "{label}: scroll anchor must stay put");
    };
    assert!(
        baseline[1].1 < baseline[0].1,
        "grouped continuation row ({}) stays shorter than its group head ({})",
        baseline[1].1,
        baseline[0].1
    );

    let mut batch = 0u64;
    let mut set_items = |vcx: &mut VisualTestContext, updates: Vec<(usize, TimelineItem)>| {
        batch += 1;
        let diffs = updates
            .into_iter()
            .map(|(index, item)| TimelineDiff::Set { index, item })
            .collect();
        vcx.update(|window, cx| {
            _store.update(cx, |_, cx| {
                cx.emit(StoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                    key: _key.clone(),
                    generation: TimelineGeneration(1),
                    batch_id: TimelineBatchId(batch),
                    diffs,
                }))
            });
            timeline.read(cx).list().remeasure_items(0..CHECKED);
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
    };
    let apply_state = |vcx: &mut VisualTestContext, state: AppState| {
        feed_state(vcx, &timeline, &tx, state, CHECKED);
    };
    let plain = sample_items();
    let with_reactions = |emojis: &[&str]| -> Vec<(usize, TimelineItem)> {
        let make = |ix: usize, n: u32, sender: &str, label: &str, body: &str, keys: &[&str]| {
            (
                ix,
                message(
                    n,
                    serde_json::json!({
                        "sender": sender,
                        "sender_label": label,
                        "body": body,
                        "reactions": reaction_list(keys),
                    }),
                ),
            )
        };
        vec![
            make(
                0,
                1,
                "@alice:example.invalid",
                "Alice",
                "First compact message",
                emojis,
            ),
            make(
                1,
                2,
                "@alice:example.invalid",
                "Alice",
                "Second compact continuation",
                emojis,
            ),
            make(
                2,
                3,
                "@alice:example.invalid",
                "Alice",
                "Third compact continuation",
                emojis,
            ),
        ]
    };

    // 0 -> 1 reaction on the short head and both continuations.
    set_items(vcx, with_reactions(&["👍"]));
    assert_eq!(
        item_rects(vcx, &timeline, CHECKED),
        baseline,
        "one reaction on head and continuations must not move rows"
    );
    assert!(vcx.debug_bounds("reaction-other-👍").is_some());

    // 1 -> many reactions: overflow into one summary, still no movement.
    let many = [
        "👍", "🎉", "❤️", "🚀", "🔥", "👀", "👏", "😄", "💯", "✨", "🙌", "🥳",
    ];
    set_items(vcx, with_reactions(&many));
    assert_eq!(
        item_rects(vcx, &timeline, CHECKED),
        baseline,
        "many reactions on head and continuations must not move rows"
    );
    assert!(vcx.debug_bounds("reaction-summary").is_some());
    check_anchor(vcx, "many reactions");

    // many -> 0 reactions.
    set_items(
        vcx,
        vec![
            (0, plain[0].clone()),
            (1, plain[1].clone()),
            (2, plain[2].clone()),
        ],
    );
    assert!(vcx.debug_bounds("reaction-summary").is_none());
    assert_eq!(
        item_rects(vcx, &timeline, CHECKED),
        baseline,
        "removing reactions must not move rows"
    );

    // 0 -> 1 receipt, 1 -> many receipts (including server overflow), many -> 0.
    let e1 = event_id(1);
    let e2 = event_id(2);
    let e3 = event_id(3);
    apply_state(vcx, density_state(true, &[(&e1, 0), (&e2, 0), (&e3, 0)]));
    assert_eq!(
        item_rects(vcx, &timeline, CHECKED),
        baseline,
        "one reader per row must not move rows"
    );
    assert!(vcx.debug_bounds("row-receipts").is_some());
    apply_state(vcx, density_state(true, &[(&e1, 5), (&e2, 3), (&e3, 2)]));
    let has_overflow = vcx.update(|window, _| {
        texts(window)
            .iter()
            .any(|line| line.visible() && line.text() == "+5")
    });
    assert!(has_overflow, "reader overflow counts server overflow too");
    assert_eq!(
        item_rects(vcx, &timeline, CHECKED),
        baseline,
        "many readers with overflow must not move rows"
    );
    check_anchor(vcx, "many readers");
    apply_state(vcx, density_state(true, &[]));
    assert_eq!(
        item_rects(vcx, &timeline, CHECKED),
        baseline,
        "removing readers must not move rows"
    );
    assert!(vcx.debug_bounds("row-receipts").is_none());

    // Reactions and receipts together, then both removed: still identical.
    set_items(vcx, with_reactions(&["👍", "🎉"]));
    apply_state(vcx, density_state(true, &[(&e1, 2), (&e2, 1), (&e3, 0)]));
    assert_eq!(
        item_rects(vcx, &timeline, CHECKED),
        baseline,
        "reactions and readers together must not move rows"
    );
    set_items(
        vcx,
        vec![
            (0, plain[0].clone()),
            (1, plain[1].clone()),
            (2, plain[2].clone()),
        ],
    );
    apply_state(vcx, density_state(true, &[]));
    assert_eq!(
        item_rects(vcx, &timeline, CHECKED),
        baseline,
        "returning to no reactions and no readers restores the exact layout"
    );
    check_anchor(vcx, "after removing all status");
}

#[gpui_kit::test]
fn compact_corner_controls_hit_their_own_events(cx: &mut TestAppContext) {
    let one = |emoji: &str, count: u32, reactor: &str| {
        serde_json::json!([{
            "key": emoji,
            "count": count,
            "reacted_by_me": false,
            "my_reaction_event_id": null,
            "sender_preview": [{
                "user_id": format!("@reactor-{}:example.invalid", count),
                "display_label": reactor,
            }],
        }])
    };
    let e1 = event_id(1);
    let e2 = event_id(2);
    let e3 = event_id(3);
    let items = vec![
        message(
            1,
            serde_json::json!({
                "sender": "@alice:example.invalid",
                "sender_label": "Alice",
                "body": "Short group head",
                "reactions": one("👍", 1, "Head Reactor"),
            }),
        ),
        message(
            2,
            serde_json::json!({
                "sender": "@alice:example.invalid",
                "sender_label": "Alice",
                "body": "First continuation",
                "reactions": one("🎉", 2, "Second Reactor"),
            }),
        ),
        message(
            3,
            serde_json::json!({
                "sender": "@alice:example.invalid",
                "sender_label": "Alice",
                "body": "Second continuation",
                "reactions": one("❤️", 3, "Third Reactor"),
            }),
        ),
    ];
    let state = density_state_named_readers(
        "compact",
        &[
            (&e1, "Reader One", 0),
            (&e2, "Reader Two", 0),
            (&e3, "Reader Three", 0),
        ],
    );
    let (store, _timeline, _tx, _key, _events, vcx) =
        open_live_timeline_sized(cx, "hit-three-rows", px(800.), px(600.), state, items);
    let rows: Vec<Bounds<Pixels>> = (1..=3).map(|n| element_bounds(vcx, event_id(n))).collect();
    for row in &rows {
        assert!(
            row.left() >= px(0.) && row.right() <= px(800.),
            "row stays inside the pane: {row:?}"
        );
    }

    // Short group head: avatar occupies the lower left, so the reaction and
    // reader controls share the reserved right slot.
    let head_summary_id = format!("{}:reaction-summary", event_id(1));
    let head_summary = element_bounds(vcx, head_summary_id.clone());
    assert!(
        head_summary.left() >= rows[0].right() - px(48.)
            && head_summary.right() <= rows[0].right() - px(4.),
        "short head reaction stays in the 48 px right budget: {head_summary:?}"
    );
    let head_receipt = element_bounds(vcx, format!("{}:receipts", event_id(1)));
    assert!(
        !rects_overlap(head_summary, head_receipt),
        "short head controls do not overlap: {head_summary:?}, {head_receipt:?}"
    );
    clear_commands(&store, vcx);
    vcx.update(|window, cx| window.click(head_summary_id, cx));
    draw_twice(vcx);
    assert!(vcx.debug_bounds("reaction-list-popover").is_some());
    let head_pill = bounds(vcx, "reaction-other-👍").center();
    vcx.simulate_click(head_pill, Default::default());
    draw_twice(vcx);
    assert!(
        sent_reaction(&store, vcx, &e1, "👍"),
        "short head reaction toggles its own event"
    );
    assert!(!sent_reaction(&store, vcx, &e2, "🎉"));
    vcx.update(|window, cx| window.press("escape", cx));
    draw_twice(vcx);
    clear_commands(&store, vcx);

    // Continuations: reaction in the left gutter, reader in the right slot.
    for (ix, (emoji, reactor, reader, receipt_id)) in [
        ("🎉", "Second Reactor", "Reader Two", e2.clone()),
        ("❤️", "Third Reactor", "Reader Three", e3.clone()),
    ]
    .into_iter()
    .enumerate()
    {
        let row = rows[ix + 1];
        let pill_selector = if emoji == "🎉" {
            "reaction-other-🎉"
        } else {
            "reaction-other-❤️"
        };
        let pill = bounds(vcx, pill_selector);
        assert!(
            pill.left() >= row.left() + px(3.)
                && pill.right() <= row.left() + px(60.)
                && pill.top() >= row.top()
                && pill.bottom() <= row.bottom(),
            "{emoji} reaction sits in the left gutter of its row: {pill:?} in {row:?}"
        );
        let receipt = element_bounds(vcx, format!("{}:receipts", event_id(ix as u32 + 2)));
        assert!(
            receipt.right() <= row.right() - px(3.)
                && receipt.left() >= row.right() - px(48.)
                && receipt.top() >= row.top()
                && receipt.bottom() <= row.bottom(),
            "reader control sits in the right slot of its row: {receipt:?} in {row:?}"
        );
        assert!(
            !rects_overlap(pill, receipt),
            "{emoji} reaction and reader do not overlap"
        );

        clear_commands(&store, vcx);
        vcx.simulate_click(pill.center(), Default::default());
        draw_twice(vcx);
        let event = event_id(ix as u32 + 2);
        assert!(
            sent_reaction(&store, vcx, &event, emoji),
            "clicking {emoji} toggles its own event {event}"
        );
        for (other_ix, other_emoji) in ["🎉", "❤️"].into_iter().enumerate() {
            let other_event = event_id(other_ix as u32 + 2);
            if other_event != event {
                assert!(
                    !sent_reaction(&store, vcx, &other_event, other_emoji),
                    "clicking {emoji} must not toggle {other_emoji}"
                );
            }
        }

        // Right-click opens the reactor list for this row's reaction.
        let at = pill.center();
        vcx.simulate_mouse_down(at, MouseButton::Right, Default::default());
        vcx.simulate_mouse_up(at, MouseButton::Right, Default::default());
        draw_twice(vcx);
        assert!(vcx.debug_bounds("reaction-people-pinned").is_some());
        let names: Vec<String> = vcx.update(|window, _| {
            texts(window)
                .into_iter()
                .filter(|line| line.visible())
                .map(|line| line.text().to_owned())
                .collect()
        });
        assert!(
            names.iter().any(|line| line.contains(reactor)),
            "right-click on {emoji} shows {reactor}, got {names:?}"
        );
        for other in ["Head Reactor", "Second Reactor", "Third Reactor"] {
            if other != reactor {
                assert!(
                    !names.iter().any(|line| line.contains(other)),
                    "right-click on {emoji} must not show {other}"
                );
            }
        }
        close_dialog(vcx);

        // Clicking the reader slot opens the list for this row's own reader.
        let receipt_center = receipt.center();
        vcx.simulate_click(receipt_center, Default::default());
        draw_twice(vcx);
        assert!(vcx.debug_bounds("reader-people-pinned").is_some());
        let names: Vec<String> = vcx.update(|window, _| {
            texts(window)
                .into_iter()
                .filter(|line| line.visible())
                .map(|line| line.text().to_owned())
                .collect()
        });
        assert!(
            names.iter().any(|line| line.contains(reader)),
            "reader slot for {receipt_id} shows {reader}, got {names:?}"
        );
        for other in ["Reader One", "Reader Two", "Reader Three"] {
            if other != reader {
                assert!(
                    !names.iter().any(|line| line.contains(other)),
                    "reader slot for {receipt_id} must not show {other}"
                );
            }
        }
        close_dialog(vcx);
    }

    // Tall group head: the avatar ends above the body bottom, so the reaction
    // uses the left gutter below it. A two-digit count stays directly
    // actionable and reuses part of the outer left inset.
    {
        let (_store, _timeline, _tx, _key, _events, vcx) = open_live_timeline_sized(
            cx,
            "hit-tall-head-two-digit",
            px(800.),
            px(600.),
            density_state(true, &[]),
            vec![message(
                1,
                serde_json::json!({
                    "sender": "@alice:example.invalid",
                    "sender_label": "Alice",
                    "body": "A tall group head message whose text wraps over several lines so the avatar ends well above the bottom of the message body. ".repeat(3),
                    "reactions": one("👍", 10, "Ten Reactors"),
                }),
            )],
        );
        assert!(
            vcx.debug_bounds("reaction-summary").is_none(),
            "a two-digit single reaction stays directly actionable"
        );
        let pill = bounds(vcx, "reaction-other-👍");
        let avatar = bounds(vcx, "row-avatar");
        let body = bounds(vcx, "row-body");
        let row = bounds(vcx, "row");
        assert!(
            pill.left() >= row.left() + px(3.) && pill.right() <= body.left() - px(3.),
            "two-digit pill fits the left budget with a gap to the body: {pill:?}, body {body:?}"
        );
        assert!(
            !rects_overlap(pill, avatar),
            "gutter reaction must not cover the avatar: {pill:?}, avatar {avatar:?}"
        );
        assert!(
            pill.top() >= avatar.bottom(),
            "gutter reaction sits below the avatar"
        );
    }
}

#[gpui_kit::test]
fn compact_reaction_overflow_custom_emoji_large_counts_and_keyboard(cx: &mut TestAppContext) {
    let reactions = serde_json::json!([
        { "key": "mxc://example.invalid/custom", "count": 1234,
          "reacted_by_me": false, "my_reaction_event_id": null, "sender_preview": [] },
        { "key": "👍", "count": 250, "reacted_by_me": false,
          "my_reaction_event_id": null, "sender_preview": [] },
        { "key": "🎉", "count": 2, "reacted_by_me": true,
          "my_reaction_event_id": "$r", "sender_preview": [] },
    ]);
    let (store, _timeline, _tx, _key, _events, vcx) = open_live_timeline_sized(
        cx,
        "compact-overflow-custom-large",
        px(800.),
        px(600.),
        density_state(true, &[]),
        vec![message(
            1,
            serde_json::json!({
                "sender": "@alice:example.invalid",
                "sender_label": "Alice",
                "body": "Reactions overflow",
                "reactions": reactions,
            }),
        )],
    );
    assert!(vcx.debug_bounds("reaction-summary").is_some());
    assert!(
        vcx.update(|window, _| texts(window)
            .iter()
            .any(|line| line.visible() && line.text() == "99+")),
        "large summary total is capped but visible"
    );
    click(vcx, "reaction-summary");
    draw_twice(vcx);
    assert!(vcx.debug_bounds("reaction-list-popover").is_some());
    assert!(vcx.debug_bounds("reaction-other-custom").is_some());
    assert!(vcx.debug_bounds("reaction-own-🎉").is_some());
    assert!(vcx.debug_bounds("reaction-other-👍").is_some());
    assert!(
        vcx.update(|window, _| texts(window)
            .iter()
            .any(|line| line.visible() && line.text() == "1234")),
        "full list shows the real large count"
    );
    let custom = bounds(vcx, "reaction-other-custom").center();
    vcx.simulate_click(custom, Default::default());
    draw_twice(vcx);
    assert!(
        vcx.read(|cx| store.read(cx).has_watched_action("react")),
        "clicking a custom emoji reaction in the full list toggles it"
    );

    // A single visible pill that fits stays directly actionable, and responds
    // to keyboard activation as a focused button without any mouse movement.
    let (store2, _timeline2, _tx2, _key2, _events2, vcx2) = open_live_timeline_sized(
        cx,
        "compact-single-pill-keyboard",
        px(800.),
        px(600.),
        density_state(true, &[]),
        vec![message(
            1,
            serde_json::json!({
                "sender": "@alice:example.invalid",
                "sender_label": "Alice",
                "body": "Single reaction",
                "reactions": [{
                    "key": "👍", "count": 1, "reacted_by_me": false,
                    "my_reaction_event_id": null, "sender_preview": [],
                }],
            }),
        )],
    );
    assert!(vcx2.debug_bounds("reaction-other-👍").is_some());
    assert!(vcx2.debug_bounds("reaction-summary").is_none());
    clear_commands(&store2, vcx2);
    let mut activated = false;
    for _ in 0..12 {
        vcx2.update(|window, cx| window.focus_next(cx));
        draw_twice(vcx2);
        press_enter(vcx2);
        if sent_reaction(&store2, vcx2, &event_id(1), "👍") {
            activated = true;
            break;
        }
    }
    assert!(
        activated,
        "keyboard activation of the reaction button toggles it"
    );

    // The compact reaction summary opens its full list from the keyboard.
    let (_store3, _timeline3, _tx3, _key3, _events3, vcx3) = open_live_timeline_sized(
        cx,
        "compact-summary-keyboard",
        px(800.),
        px(600.),
        density_state(true, &[]),
        vec![message(
            1,
            serde_json::json!({
                "sender": "@alice:example.invalid",
                "sender_label": "Alice",
                "body": "Summary keyboard",
                "reactions": reaction_list(&["👍", "🎉"]),
            }),
        )],
    );
    assert!(vcx3.debug_bounds("reaction-summary").is_some());
    let mut summary_opened = false;
    for _ in 0..12 {
        vcx3.update(|window, cx| window.focus_next(cx));
        draw_twice(vcx3);
        press_enter(vcx3);
        if vcx3.debug_bounds("reaction-list-popover").is_some() {
            summary_opened = true;
            break;
        }
    }
    assert!(
        summary_opened,
        "keyboard activation opens the reaction summary list"
    );

    // The reader control opens the reader list from the keyboard.
    let (_store4, _timeline4, _tx4, _key4, _events4, vcx4) = open_live_timeline_sized(
        cx,
        "compact-receipts-keyboard",
        px(800.),
        px(600.),
        density_state_named_readers("compact", &[(&event_id(1), "Keyboard Reader", 0)]),
        vec![message(
            1,
            serde_json::json!({
                "sender": "@alice:example.invalid",
                "sender_label": "Alice",
                "body": "Receipt keyboard",
            }),
        )],
    );
    assert!(vcx4.debug_bounds("row-receipts").is_some());
    let mut readers_opened = false;
    for _ in 0..12 {
        vcx4.update(|window, cx| window.focus_next(cx));
        draw_twice(vcx4);
        press_enter(vcx4);
        if vcx4.debug_bounds("reader-people-pinned").is_some() {
            readers_opened = true;
            break;
        }
    }
    assert!(readers_opened, "keyboard activation opens the reader list");
    assert!(
        vcx4.update(|window, _| {
            texts(window)
                .iter()
                .any(|line| line.visible() && line.text().contains("Keyboard Reader"))
        }),
        "the keyboard-opened reader list names the reader"
    );

    // The single details button (when only one target fits) opens from the
    // keyboard too.
    let (_store5, _timeline5, _tx5, _key5, _events5, vcx5) = open_live_timeline_sized(
        cx,
        "compact-details-keyboard",
        px(390.),
        px(600.),
        density_state(true, &[(&event_id(1), 3)]),
        vec![message(
            1,
            serde_json::json!({
                "sender": "@alice:example.invalid",
                "sender_label": "Alice",
                "body": "Details keyboard",
                "reactions": [
                    {
                        "key": "👍", "count": 1234, "reacted_by_me": false,
                        "my_reaction_event_id": null, "sender_preview": [],
                    },
                    {
                        "key": "🎉", "count": 2, "reacted_by_me": false,
                        "my_reaction_event_id": null, "sender_preview": [],
                    },
                ],
            }),
        )],
    );
    assert!(vcx5.debug_bounds("corner-details").is_some());
    let mut details_opened = false;
    for _ in 0..12 {
        vcx5.update(|window, cx| window.focus_next(cx));
        draw_twice(vcx5);
        press_enter(vcx5);
        if vcx5.debug_bounds("corner-details-popover").is_some() {
            details_opened = true;
            break;
        }
    }
    assert!(
        details_opened,
        "keyboard activation opens the corner details popover"
    );
}

#[gpui_kit::test]
fn compact_narrow_pane_uses_right_slot_and_details_when_needed(cx: &mut TestAppContext) {
    let e2 = event_id(2);
    let continuation = || {
        vec![
            message(
                1,
                serde_json::json!({
                    "sender": "@alice:example.invalid",
                    "sender_label": "Alice",
                    "body": "Head message",
                }),
            ),
            message(
                2,
                serde_json::json!({
                    "sender": "@alice:example.invalid",
                    "sender_label": "Alice",
                    "body": "Continuation on a narrow pane",
                    "reactions": [{
                        "key": "👍", "count": 1, "reacted_by_me": false,
                        "my_reaction_event_id": null, "sender_preview": [],
                    }],
                }),
            ),
        ]
    };
    let (store, _timeline, _tx, _key, _events, vcx) = open_live_timeline_sized(
        cx,
        "compact-narrow-both",
        px(390.),
        px(600.),
        density_state_named_readers("compact", &[(&e2, "Narrow Reader", 0)]),
        continuation(),
    );
    let row = element_bounds(vcx, event_id(2));
    let receipts = element_bounds(vcx, format!("{}:receipts", event_id(2)));
    let reaction = vcx
        .debug_bounds("reaction-summary")
        .or_else(|| vcx.debug_bounds("reaction-other-👍"))
        .or_else(|| vcx.debug_bounds("corner-details"))
        .expect("reaction control in the narrow right slot");
    for (name, control) in [("reader", receipts), ("reaction", reaction)] {
        assert!(
            control.left() >= row.left() && control.right() <= row.right(),
            "{name} control ({control:?}) lies in its continuation row ({row:?})"
        );
        assert!(
            control.top() >= row.top() && control.bottom() <= row.bottom(),
            "{name} control ({control:?}) lies vertically in its continuation row ({row:?})"
        );
        assert!(
            control.right() <= row.right() - px(3.) && control.left() >= row.right() - px(48.),
            "{name} control ({control:?}) uses the 48 px right budget from the row edge"
        );
    }
    assert!(!rects_overlap(receipts, reaction));
    vcx.simulate_click(receipts.center(), Default::default());
    draw_twice(vcx);
    assert!(vcx.debug_bounds("reader-people-pinned").is_some());
    assert!(
        vcx.update(|window, _| {
            texts(window)
                .iter()
                .any(|line| line.visible() && line.text().contains("Narrow Reader"))
        }),
        "the narrow continuation reader list names its own reader"
    );
    close_dialog(vcx);
    clear_commands(&store, vcx);
    vcx.simulate_click(reaction.center(), Default::default());
    draw_twice(vcx);
    if vcx.debug_bounds("reaction-list-popover").is_some() {
        let pill = bounds(vcx, "reaction-other-👍").center();
        vcx.simulate_click(pill, Default::default());
        draw_twice(vcx);
    }
    assert!(
        sent_reaction(&store, vcx, &e2, "👍"),
        "the narrow continuation reaction toggles its own event"
    );

    // With a large count and reader overflow the two compact controls no
    // longer fit side by side; one details button exposes both lists.
    let (store2, _timeline2, _tx2, _key2, _events2, vcx2) = open_live_timeline_sized(
        cx,
        "compact-narrow-details",
        px(390.),
        px(600.),
        density_state(true, &[(&event_id(1), 3)]),
        vec![message(
            1,
            serde_json::json!({
                "sender": "@alice:example.invalid",
                "sender_label": "Alice",
                "body": "Narrow details",
                "reactions": [
                    {
                        "key": "👍", "count": 1234, "reacted_by_me": false,
                        "my_reaction_event_id": null, "sender_preview": [],
                    },
                    {
                        "key": "🎉", "count": 2, "reacted_by_me": false,
                        "my_reaction_event_id": null, "sender_preview": [],
                    },
                ],
            }),
        )],
    );
    let details = bounds(vcx2, "corner-details");
    assert!(
        details.right() <= px(390. - 3.) && details.left() >= px(390. - 48.),
        "single details button fits the reserved right slot: {details:?}"
    );
    click(vcx2, "corner-details");
    draw_twice(vcx2);
    vcx2.executor().advance_clock(Duration::from_millis(300));
    draw_twice(vcx2);
    assert!(vcx2.debug_bounds("corner-details-popover").is_some());
    assert!(vcx2.debug_bounds("reaction-other-👍").is_some());
    assert!(vcx2.debug_bounds("reaction-other-🎉").is_some());
    assert!(
        vcx2.update(|window, _| {
            texts(window)
                .iter()
                .any(|line| line.visible() && line.text() == "Reader")
        }),
        "details popover exposes the reader list too"
    );
    clear_commands(&store2, vcx2);
    let pill = bounds(vcx2, "reaction-other-👍");
    vcx2.simulate_click(pill.center(), Default::default());
    draw_twice(vcx2);
    assert!(sent_reaction(&store2, vcx2, &event_id(1), "👍"));

    // An arbitrarily wide reaction key cannot overflow the narrow slot; it
    // falls back to the fixed-width details button.
    let (_store3, _timeline3, _tx3, _key3, _events3, vcx3) = open_live_timeline_sized(
        cx,
        "compact-narrow-wide-key",
        px(390.),
        px(600.),
        density_state(true, &[(&event_id(1), 3)]),
        vec![message(
            1,
            serde_json::json!({
                "sender": "@alice:example.invalid",
                "sender_label": "Alice",
                "body": "Wide key",
                "reactions": [{
                    "key": "🫶🏽🫶🏽🫶🏽🫶🏽🫶🏽", "count": 99, "reacted_by_me": false,
                    "my_reaction_event_id": null, "sender_preview": [],
                }],
            }),
        )],
    );
    let details = bounds(vcx3, "corner-details");
    assert!(
        details.left() >= px(390. - 48.) && details.right() <= px(390. - 3.),
        "wide key falls back to the fixed-width details button in the slot: {details:?}"
    );

    // A huge reader count is capped so the reader control stays in the slot.
    let (_store4, _timeline4, _tx4, _key4, _events4, vcx4) = open_live_timeline_sized(
        cx,
        "compact-wide-huge-readers",
        px(800.),
        px(600.),
        density_state(true, &[(&event_id(1), 5000)]),
        vec![message(
            1,
            serde_json::json!({
                "sender": "@alice:example.invalid",
                "sender_label": "Alice",
                "body": "Huge reader count",
            }),
        )],
    );
    let receipts = bounds(vcx4, "row-receipts");
    assert!(
        receipts.left() >= px(800. - 48.) && receipts.right() <= px(800. - 3.),
        "huge reader control stays inside the 48 px right budget: {receipts:?}"
    );
    assert!(
        vcx4.update(|window, _| {
            texts(window)
                .iter()
                .any(|line| line.visible() && line.text() == "99+")
        }),
        "huge reader overflow count is capped"
    );
}

#[gpui_kit::test]
fn compact_corner_status_keeps_content_kinds_readable_and_stable(cx: &mut TestAppContext) {
    let code = message(
        1,
        serde_json::json!({
            "body": "fn main() {}",
            "formatted": {
                "html": "<pre><code class=\"language-rust\">fn main() { println!(\"hi\"); }</code></pre>",
                "plain_text": "fn main() {}",
                "code_blocks": [],
            },
        }),
    );
    let poll = message(
        1,
        serde_json::json!({
            "body": "Which?",
            "poll": {
                "question": "Which?",
                "kind": "disclosed",
                "maxSelections": 1,
                "options": [
                    { "id": "a", "text": "Alpha", "voteCount": 1, "votedByMe": false, "isWinner": true },
                    { "id": "b", "text": "Beta", "voteCount": 0, "votedByMe": false, "isWinner": false },
                ],
                "ownVoteOptionIds": [],
                "totalVotes": 1,
                "resultsVisible": true,
                "isEnded": false,
                "canVote": true,
                "canEnd": false,
            },
        }),
    );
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
    let link = message(
        1,
        serde_json::json!({
            "body": "https://example.invalid/page",
            "link_previews": [{
                "url": "https://example.invalid/page",
                "title": "A link card",
                "description": "Card body text",
                "state": "ready",
            }],
        }),
    );
    let wrapped = message(
        1,
        serde_json::json!({
            "body": "This is a long wrapped message that should keep the same line breaks and height when reactions and readers arrive in the compact corner slots. ".repeat(4),
        }),
    );
    let threaded = message(
        1,
        serde_json::json!({
            "body": "Thread root",
            "thread_summary": {
                "reply_count": 2,
                "latest_event_id": null,
                "latest_sender": null,
                "latest_sender_label": null,
                "latest_body_preview": "Latest reply",
                "latest_timestamp_ms": 1_700_000_100_000u64,
            },
        }),
    );
    let pinned = message(1, serde_json::json!({ "body": "Pinned message" }));
    let mut poll_state = density_state(true, &[]);
    poll_state.session =
        koushi_gpui_bridge::state::SessionState::Ready(koushi_gpui_bridge::state::SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: "@me:example.invalid".into(),
            device_id: "DEVICE".into(),
            authentication_method: koushi_gpui_bridge::state::SessionAuthenticationMethod::Unknown,
        });
    poll_state.secure_backup_gate = koushi_gpui_bridge::state::SecureBackupGateState::Ready;
    let cases: Vec<(&str, TimelineItem, AppState)> = vec![
        ("wrapped", wrapped, density_state(true, &[])),
        ("code", code, density_state(true, &[])),
        ("poll", poll, poll_state),
        ("image", image, density_state(true, &[])),
        ("link", link, density_state(true, &[])),
        ("thread", threaded, density_state(true, &[])),
        (
            "pinned",
            pinned,
            density_state_with_pins(true, &[], &[&event_id(1)]),
        ),
    ];
    for (name, item, base_state) in cases {
        for (width_name, width) in [("wide", px(800.)), ("narrow", px(390.))] {
            let tag = format!("compact-kind-{name}-{width_name}");
            let (store, timeline, tx, _key, _events, vcx) = open_live_timeline_sized(
                cx,
                &tag,
                width,
                px(600.),
                base_state.clone(),
                vec![item.clone()],
            );
            let baseline = bounds(vcx, "row");
            let body_before = bounds(vcx, "row-body");
            let reacted = message(
                1,
                serde_json::json!({
                    "id": TimelineItemId::Event { event_id: event_id(1) },
                    "sender": "@member:example.invalid",
                    "sender_label": "Member",
                    "body": item.body,
                    "formatted": item.formatted,
                    "media": item.media,
                    "poll": item.poll,
                    "link_previews": item.link_previews,
                    "thread_summary": item.thread_summary,
                    "timestamp_ms": 1_700_000_060_000u64,
                    "in_reply_to_event_id": null,
                    "can_react": true,
                    "reactions": reaction_list(&["👍", "🎉", "❤️"]),
                }),
            );
            let mut batch = 0u64;
            batch += 1;
            vcx.update(|window, cx| {
                store.update(cx, |_, cx| {
                    cx.emit(StoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                        key: _key.clone(),
                        generation: TimelineGeneration(1),
                        batch_id: TimelineBatchId(batch),
                        diffs: vec![TimelineDiff::Set {
                            index: 0,
                            item: reacted,
                        }],
                    }))
                });
                window.draw(cx).clear(cx);
            });
            let mut state = base_state.clone();
            let room = state
                .live_signals
                .rooms
                .entry("!room:example.invalid".into())
                .or_default();
            room.receipts_by_event.insert(
                event_id(1),
                serde_json::from_value(serde_json::json!({
                    "readers": [{
                        "user_id": "@reader:example.invalid",
                        "display_name": "Reader",
                        "avatar": null,
                        "timestamp_ms": null,
                    }],
                    "total_count": 1,
                    "overflow_count": 0,
                }))
                .unwrap(),
            );
            feed_state(vcx, &timeline, &tx, state, 1);
            assert_eq!(
                bounds(vcx, "row"),
                baseline,
                "{tag}: reactions and readers must not change row bounds"
            );
            assert_eq!(
                bounds(vcx, "row-body"),
                body_before,
                "{tag}: reactions and readers must not change body wrapping bounds"
            );
            let row = vcx.debug_bounds("row").unwrap();
            if name == "pinned" {
                let pin = vcx
                    .debug_bounds("row-pin")
                    .expect("pin state stays visible");
                assert!(
                    pin.left() >= row.left()
                        && pin.right() <= row.right()
                        && pin.top() >= row.top()
                        && pin.bottom() <= row.bottom(),
                    "{tag}: pin badge ({pin:?}) stays inside the row"
                );
            }
            for selector in ["row-receipts", "reaction-summary", "reaction-other-👍"] {
                if let Some(b) = vcx.debug_bounds(selector) {
                    assert!(
                        b.left() >= row.left()
                            && b.right() <= row.right()
                            && b.top() >= row.top()
                            && b.bottom() <= row.bottom(),
                        "{tag}: {selector} ({b:?}) must stay inside the row ({row:?})"
                    );
                }
            }
            assert!(
                body_before.right() <= row.right() - px(48.) + px(1.),
                "{tag}: body keeps the 48px total right budget from the row edge"
            );
            if name == "thread" {
                let summary = bounds(vcx, "thread-summary");
                let receipts = bounds(vcx, "row-receipts");
                let reaction = vcx
                    .debug_bounds("reaction-summary")
                    .or_else(|| vcx.debug_bounds("reaction-other-👍"))
                    .expect("thread root reaction control");
                assert!(
                    receipts.bottom() <= summary.top(),
                    "{tag}: readers ({receipts:?}) sit above the thread summary ({summary:?})"
                );
                assert!(
                    reaction.bottom() <= summary.top(),
                    "{tag}: reaction ({reaction:?}) sits above the thread summary ({summary:?})"
                );
            }
            if name == "poll" {
                assert!(vcx.debug_bounds("poll-end").is_none());
                // Poll option remains clickable through the row body.
                vcx.update(|window, cx| {
                    window.click("$e1:example.invalid:poll:a", cx);
                });
                assert!(
                    vcx.read(|cx| store.read(cx).has_watched_action("vote")),
                    "{tag}: poll option click still reaches Core"
                );
            }
        }
    }
}

#[gpui_kit::test]
fn compact_hover_toolbar_stays_upper_right_and_clears_lower_corners(cx: &mut TestAppContext) {
    let e1 = event_id(1);
    let item = message(
        1,
        serde_json::json!({
            "sender": "@alice:example.invalid",
            "sender_label": "Alice",
            "body": "Hover me",
            "actions": {
                "can_copy": true,
                "can_forward": false,
                "can_reply": true,
                "can_pin": false,
                "can_permalink": false,
                "can_view_source": false,
            },
            "reactions": [{
                "key": "👍", "count": 1, "reacted_by_me": false,
                "my_reaction_event_id": null, "sender_preview": [],
            }],
        }),
    );
    let (store, _timeline, _tx, _key, events, vcx) = open_live_timeline_sized(
        cx,
        "compact-toolbar-corners",
        px(800.),
        px(600.),
        density_state(true, &[(&e1, 0)]),
        vec![item],
    );
    let row = vcx.debug_bounds("row").unwrap();
    vcx.simulate_mouse_move(row.center(), None, Default::default());
    draw_twice(vcx);
    let toolbar = bounds(vcx, "row-toolbar");
    assert!(
        toolbar.top() >= row.top() && toolbar.right() <= row.right(),
        "compact hover toolbar stays inside the row's upper right: {toolbar:?} in {row:?}"
    );
    let receipts = bounds(vcx, "row-receipts");
    let reaction = vcx
        .debug_bounds("reaction-summary")
        .or_else(|| vcx.debug_bounds("reaction-other-👍"))
        .or_else(|| vcx.debug_bounds("corner-details"))
        .expect("reaction control drawn");
    assert!(
        !rects_overlap(toolbar, reaction) && !rects_overlap(toolbar, receipts),
        "toolbar ({toolbar:?}) must not cover lower corners ({reaction:?}, {receipts:?})"
    );
    // The upper-right action still works while the row is hovered.
    vcx.update(|window, cx| window.click("$e1:example.invalid:reply", cx));
    draw_twice(vcx);
    assert!(
        matches!(events.borrow().as_slice(), [RowEvent::Reply(_)]),
        "toolbar Reply emits its own event"
    );
    // Moving to the toolbar keeps it open (the hover fix restored from #2806).
    vcx.simulate_mouse_move(toolbar.center(), None, Default::default());
    draw_twice(vcx);
    assert!(
        vcx.debug_bounds("row-toolbar").is_some(),
        "toolbar remains available while the pointer is on it"
    );
    // Lower corners remain clickable while the row is hovered.
    if let Some(summary) = vcx.debug_bounds("reaction-summary") {
        vcx.simulate_click(summary.center(), Default::default());
        draw_twice(vcx);
    } else if let Some(details) = vcx.debug_bounds("corner-details") {
        vcx.simulate_click(details.center(), Default::default());
        draw_twice(vcx);
    }
    let pill = bounds(vcx, "reaction-other-👍");
    vcx.simulate_click(pill.center(), Default::default());
    draw_twice(vcx);
    assert!(vcx.read(|cx| store.read(cx).has_watched_action("react")));
    vcx.simulate_click(receipts.center(), Default::default());
    draw_twice(vcx);
    assert!(vcx.debug_bounds("reader-people-pinned").is_some());
}

#[gpui_kit::test]
fn compact_corners_work_on_partial_rows_and_under_latest_and_unsent_overlays(
    cx: &mut TestAppContext,
) {
    const EMOJIS: [&str; 13] = [
        "👍", "🎉", "❤️", "🚀", "🔥", "👀", "👏", "😄", "💯", "✨", "🙌", "🥳", "😀",
    ];
    const SELECTORS: [&str; 13] = [
        "reaction-other-👍",
        "reaction-other-🎉",
        "reaction-other-❤️",
        "reaction-other-🚀",
        "reaction-other-🔥",
        "reaction-other-👀",
        "reaction-other-👏",
        "reaction-other-😄",
        "reaction-other-💯",
        "reaction-other-✨",
        "reaction-other-🙌",
        "reaction-other-🥳",
        "reaction-other-😀",
    ];
    let items: Vec<TimelineItem> = (0..40usize)
        .map(|ix| {
            let n = ix as u32 + 1;
            let mut extra = serde_json::json!({
                "sender": if n.is_multiple_of(2) { "@alice:example.invalid" } else { "@bob:example.invalid" },
                "sender_label": if n.is_multiple_of(2) { "Alice" } else { "Bob" },
                "body": format!("Row {n} with enough text to wrap across a narrow pane when needed"),
            });
            if (2..=14).contains(&ix) {
                extra.as_object_mut().unwrap().insert(
                    "reactions".into(),
                    reaction_list(&[EMOJIS[ix - 2]]),
                );
            }
            message(n, extra)
        })
        .collect();
    let (store, timeline, _tx, key, _events, vcx) = open_live_timeline_sized(
        cx,
        "compact-partial-overlays",
        px(560.),
        px(600.),
        density_state(true, &[(&event_id(3), 1)]),
        items,
    );
    // A row cut off by the top edge keeps its lower corners usable.
    vcx.read(|cx| {
        timeline.read(cx).list().scroll_to(ListOffset {
            item_ix: 2,
            offset_in_item: px(18.),
        });
    });
    draw_twice(vcx);
    let row2 = vcx
        .read(|cx| timeline.read(cx).list().bounds_for_item(2))
        .expect("row 2 is laid out");
    assert!(
        row2.top() < px(0.) && row2.bottom() > px(0.),
        "row 2 is partially visible at the top edge: {row2:?}"
    );
    let pill = bounds(vcx, "reaction-other-👍");
    assert!(
        pill.top() >= px(0.) && pill.bottom() <= px(600.),
        "top partial row's corner control is visible: {pill:?}"
    );
    vcx.simulate_mouse_move(pill.center(), None, Default::default());
    draw_twice(vcx);
    assert!(vcx.debug_bounds("row-toolbar").is_some());
    vcx.simulate_click(pill.center(), Default::default());
    draw_twice(vcx);
    assert!(vcx.read(|cx| store.read(cx).has_watched_action("react")));

    // A row cut off by the bottom edge still exposes its upper-right hover
    // controls without intercepting the adjacent row's lower corners.
    let (ix, b) = (3..=14)
        .find_map(|ix| {
            let b = vcx
                .read(|cx| timeline.read(cx).list().bounds_for_item(ix))
                .expect("row is laid out");
            (b.top() < px(600.) && b.bottom() > px(600.)).then_some((ix, b))
        })
        .expect("a row is partially visible at the bottom edge");
    let at = point(b.left() + px(240.), b.top() + px(6.));
    vcx.simulate_mouse_move(at, None, Default::default());
    draw_twice(vcx);
    let toolbar = vcx
        .debug_bounds("row-toolbar")
        .expect("bottom partial row shows its hover toolbar");
    assert!(
        toolbar.top() >= px(0.)
            && toolbar.top() < px(600.)
            && toolbar.left() >= px(0.)
            && toolbar.right() <= px(560.),
        "bottom partial row's hover toolbar stays usable: {toolbar:?} in {b:?}"
    );
    // The reaction control selector for this partially visible row exists and
    // stays inside the viewport horizontally.
    let control = bounds(vcx, SELECTORS[ix - 2]);
    assert!(
        control.left() >= px(0.) && control.right() <= px(560.),
        "bottom partial row's corner control stays inside the pane: {control:?}"
    );
    // The adjacent row above keeps its lower corner clickable while the
    // partial row is hovered.
    let adjacent = bounds(vcx, SELECTORS[ix - 3]);
    assert!(
        adjacent.bottom() <= px(600.) && !rects_overlap(toolbar, adjacent),
        "partial row's toolbar ({toolbar:?}) clears the adjacent row's corner ({adjacent:?})"
    );
    clear_commands(&store, vcx);
    vcx.simulate_click(adjacent.center(), Default::default());
    draw_twice(vcx);
    let adjacent_event = event_id(ix as u32);
    let adjacent_emoji = EMOJIS[ix - 3];
    assert!(
        sent_reaction(&store, vcx, &adjacent_event, adjacent_emoji),
        "adjacent row {adjacent_event} stays clickable under the partial row hover: {}",
        adjacent_emoji
    );

    // Navigation overlays: Latest button and the unsent-messages bar.
    vcx.update(|window, cx| {
        store.update(cx, |_, cx| {
            cx.emit(StoreEvent::Timeline(TimelineEvent::NavigationUpdated {
                key: key.clone(),
                snapshot: Box::new(TimelineNavigationSnapshot {
                    display_window: None,
                    pending_send_transactions: vec![TimelinePendingSendTransaction {
                        transaction_id: "txn-unsent".into(),
                        send_state: TimelineSendState::NotSent {
                            reason: koushi_gpui_bridge::protocol::TimelineSendFailureReason::Recoverable,
                        },
                    }],
                    read_marker_event_id: None,
                    read_marker_display_event_id: None,
                    first_unread_event_id: None,
                    first_unread_display_event_id: None,
                    unread_event_count: 0,
                    unread_position: TimelineUnreadPosition::None,
                    newer_event_count: 3,
                    can_jump_to_bottom: true,
                    local_viewed_event_id: None,
                    server_confirmed_read_event_id: None,
                    read_state_sync: TimelineReadStateSync::NotRequested,
                }),
            }))
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    assert!(vcx.debug_bounds("jump-to-latest").is_some());
    assert!(vcx.debug_bounds("unsent-bar").is_some());
    let latest = bounds(vcx, "jump-to-latest");
    let unsent = bounds(vcx, "unsent-bar");
    assert!(!rects_overlap(latest, unsent));
    // Latest remains clickable even with rows hovered beneath it.
    click(vcx, "jump-to-latest");
    draw_twice(vcx);
    // The unsent bar's cancel button remains clickable.
    vcx.update(|window, cx| window.click("unsent-cancel-all", cx));
    draw_twice(vcx);
    assert!(vcx.debug_bounds("unsent-bar").is_some());
}

#[gpui_kit::test]
fn compact_corner_placement_is_scoped_to_compact_density(cx: &mut TestAppContext) {
    let reactions = serde_json::json!([{
        "key": "👍", "count": 1, "reacted_by_me": false,
        "my_reaction_event_id": null, "sender_preview": [],
    }]);
    let items = || {
        vec![message(
            1,
            serde_json::json!({
                "sender": "@alice:example.invalid",
                "sender_label": "Alice",
                "body": "Placement check",
                "reactions": reactions,
            }),
        )]
    };
    let e1 = event_id(1);

    // Compact: corners, no status strip under the body.
    let (_store, _timeline, _tx, _key, _events, vcx) = open_live_timeline_sized(
        cx,
        "placement-compact",
        px(800.),
        px(600.),
        density_state(true, &[(&e1, 0)]),
        items(),
    );
    assert!(vcx.debug_bounds("row-strip").is_none());
    let row = bounds(vcx, "row");
    let body = bounds(vcx, "row-body");
    let reaction = vcx
        .debug_bounds("reaction-summary")
        .or_else(|| vcx.debug_bounds("reaction-other-👍"))
        .expect("compact reaction control");
    let receipts = bounds(vcx, "row-receipts");
    assert!(reaction.top() > body.top());
    assert!(
        receipts.right() <= row.right() - px(3.),
        "compact readers use the 48 px budget from the row edge: {receipts:?}"
    );
    assert!(receipts.bottom() <= row.bottom());
    assert!(reaction.left() > px(700.));

    // Default and Comfortable densities keep the reserved status strip below
    // the body.
    for density in ["default", "comfortable"] {
        let tag = format!("placement-{density}");
        let (_store, _timeline, _tx, _key, _events, vcx) = open_live_timeline_sized(
            cx,
            &tag,
            px(800.),
            px(600.),
            density_state_named(density, &[(&e1, 0)]),
            items(),
        );
        let row = bounds(vcx, "row");
        let strip = bounds(vcx, "row-strip");
        let body = bounds(vcx, "row-body");
        let reaction = bounds(vcx, "reaction-other-👍");
        let receipts = bounds(vcx, "row-receipts");
        assert!(
            strip.top() >= body.bottom(),
            "{density}: strip starts below the body"
        );
        assert!(
            strip.bottom() <= row.bottom(),
            "{density}: strip stays inside the row"
        );
        assert!(
            reaction.top() >= strip.top() && reaction.bottom() <= strip.bottom(),
            "{density}: reaction stays in the strip"
        );
        assert!(
            receipts.top() >= strip.top() && receipts.bottom() <= strip.bottom(),
            "{density}: receipts stay in the strip"
        );
    }
}
