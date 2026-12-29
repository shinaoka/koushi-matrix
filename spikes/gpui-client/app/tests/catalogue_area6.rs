//! Headless tests guarding Area 6 of the GPUI message-catalogue audit (#2664):
//! room creation (`AliasInUse`, address help link, post-create Space-link
//! failure modal), Add existing room per-row failure reasons, Space description
//! show more/less, Space members invite-search inline failure, and sidebar
//! unread-breakdown / manual-unread / provisional & failed room-list banners.

extern crate gpui_kit as gpui;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, VisualTestContext, Window, base::test_support::texts, component::Root, div, px,
    size,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    protocol::{CoreEvent, CoreFailure, RequestId, RoomEvent, RoomFailureKind},
    state::{
        AppState, OperationFailureKind, RoomListItem, RoomListReadiness, RoomListSource,
        RoomSummary, SpaceChildLinkOutcome, SpaceChildLinkResult, SpaceSummary,
        compose_sidebar_for_state,
    },
};
use koushi_gpui_client::{
    i18n::{self, t, tf, tf_in},
    room_dialogs::{
        AddressConflict, CreateRoomDialog, address_conflict_text, created_link_failed_text,
        open_create_room, open_created_link_failed,
    },
    sidebar::{Sidebar, description_needs_toggle, list_status_text, unread_breakdown_text},
    space_members::SpaceMembers,
    spaces::{AddExisting, add_room_failure_text},
    store::Store,
};

static LOCALE_LOCK: Mutex<()> = Mutex::new(());

const SPACE_ID: &str = "!space:example.invalid";
const SPACE_NAME: &str = "Synthetic Space";
const ROOM_ID: &str = "!room:example.invalid";
const ROOM_NAME: &str = "Synthetic Room";

struct Blank;

impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(720.)).h(px(720.))
    }
}

struct Frame<V: Render + 'static>(Entity<V>, f32, f32);

impl<V: Render + 'static> Render for Frame<V> {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(self.1)).h(px(self.2)).child(self.0.clone())
    }
}

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }
}

fn painted(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    })
}

fn contains_text(shown: &[String], expected: &str) -> bool {
    shown.iter().any(|line| line.contains(expected))
}

fn start_bridge(tag: &str) -> (Bridge, futures::channel::mpsc::UnboundedReceiver<BridgeMsg>) {
    let dir = std::env::temp_dir().join(format!("koushi-gpui-area6-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    Bridge::start(dir).unwrap()
}

fn drain_bridge_requests(
    rx: &mut futures::channel::mpsc::UnboundedReceiver<BridgeMsg>,
    timeout: Duration,
) -> Vec<RequestId> {
    let deadline = std::time::Instant::now() + timeout;
    let mut ids = Vec::new();
    loop {
        while let Ok(msg) = rx.try_recv() {
            match msg {
                BridgeMsg::Failed { request_id, .. }
                | BridgeMsg::Event(CoreEvent::IntentLifecycle { request_id, .. }) => {
                    ids.push(request_id);
                }
                _ => {}
            }
        }
        if !ids.is_empty() || std::time::Instant::now() >= deadline {
            return ids;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn sample_space(topic: Option<&str>) -> SpaceSummary {
    serde_json::from_value(serde_json::json!({
        "space_id": SPACE_ID,
        "display_name": SPACE_NAME,
        "topic": topic,
        "child_room_ids": [],
    }))
    .unwrap()
}

fn sample_room(
    id: &str,
    name: &str,
    unread_count: u64,
    marked_unread: bool,
    parent_spaces: &[&str],
) -> RoomSummary {
    serde_json::from_value(serde_json::json!({
        "room_id": id,
        "display_name": name,
        "display_label": name,
        "is_dm": false,
        "unread_count": unread_count,
        "notification_count": unread_count,
        "highlight_count": 0,
        "marked_unread": marked_unread,
        "parent_space_ids": parent_spaces,
        "recency_stamp": 1_700_000_000_000u64,
    }))
    .unwrap()
}

#[test]
fn all_twenty_area6_ids_have_real_translations_in_all_five_languages() {
    let _guard = LOCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let ids: &[(&str, &[(&str, &str)])] = &[
        ("dialog.inviteSearchFailed", &[]),
        ("dialog.roomAddressAbout", &[]),
        (
            "dialog.roomAddressInUse",
            &[
                ("fullAddress", "#project:example.invalid"),
                ("server", "example.invalid"),
                ("roomName", "Project"),
            ],
        ),
        (
            "dialog.roomAddressInUseUnnamed",
            &[
                ("fullAddress", "#project:example.invalid"),
                ("server", "example.invalid"),
            ],
        ),
        (
            "room.lowPriorityMutedUnreadBreakdown",
            &[("main", "2"), ("threads", "1")],
        ),
        (
            "room.lowPriorityUnreadBreakdown",
            &[("main", "2"), ("threads", "1")],
        ),
        ("room.manuallyMarkedUnread", &[]),
        (
            "room.mutedUnreadBreakdown",
            &[("main", "2"), ("threads", "1")],
        ),
        ("room.unreadBreakdown", &[("main", "2"), ("threads", "1")]),
        ("roomList.failed", &[]),
        ("roomList.provisionalCached", &[]),
        ("space.descriptionShowLess", &[]),
        ("space.descriptionShowMore", &[]),
        (
            "spaceAddRooms.createdLinkFailed",
            &[
                ("roomName", "Project"),
                ("spaceName", "Workspace"),
                ("reason", "Network error"),
            ],
        ),
        (
            "spaceAddRooms.createdLinkFailedForbidden",
            &[("roomName", "Project"), ("spaceName", "Workspace")],
        ),
        (
            "spaceAddRooms.createdLinkFailedForbiddenUnnamed",
            &[("spaceName", "Workspace")],
        ),
        ("spaceAddRooms.createdLinkFailedTitle", &[]),
        (
            "spaceAddRooms.createdLinkFailedUnnamed",
            &[("spaceName", "Workspace"), ("reason", "Network error")],
        ),
        ("spaceAddRooms.failed", &[("reason", "Network error")]),
        ("spaceAddRooms.failedForbidden", &[]),
    ];
    assert_eq!(ids.len(), 20);
    for (id, args) in ids {
        let en = tf_in("en", id, args);
        assert!(
            !en.trim().is_empty() && en.as_ref() != *id,
            "en missing {id}"
        );
        for locale in ["ja", "ko", "zh-Hans", "zh-Hant"] {
            let localized = tf_in(locale, id, args);
            assert!(
                !localized.trim().is_empty() && localized.as_ref() != *id,
                "{locale} missing {id}"
            );
            assert_ne!(
                localized.as_ref(),
                en.as_ref(),
                "{locale} fell back to English for {id}"
            );
            assert!(
                !localized.contains('{') && !localized.contains('}'),
                "{locale} uninterpolated placeholder in {id}: {localized}"
            );
        }
    }
}

#[test]
fn unread_breakdown_list_status_and_conflict_helpers_cover_all_variants() {
    let _guard = LOCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = i18n::set_locale(&Default::default());

    let make_item = |low_priority: bool, is_muted: bool| -> RoomListItem {
        serde_json::from_value(serde_json::json!({
            "room_id": ROOM_ID,
            "display_name": ROOM_NAME,
            "avatar": null,
            "tags": {
                "low_priority": if low_priority { Some(serde_json::json!({ "order": "0.5" })) } else { None },
            },
            "unread_count": 5,
            "highlight_count": 0,
            "display_count": 5,
            "main_unread_count": 3,
            "thread_unread_count": 2,
            "is_muted": is_muted,
        }))
        .unwrap()
    };

    assert_eq!(
        unread_breakdown_text(&make_item(false, false)),
        tf("room.unreadBreakdown", &[("main", "3"), ("threads", "2")])
    );
    assert_eq!(
        unread_breakdown_text(&make_item(false, true)),
        tf(
            "room.mutedUnreadBreakdown",
            &[("main", "3"), ("threads", "2")]
        )
    );
    assert_eq!(
        unread_breakdown_text(&make_item(true, false)),
        tf(
            "room.lowPriorityUnreadBreakdown",
            &[("main", "3"), ("threads", "2")]
        )
    );
    assert_eq!(
        unread_breakdown_text(&make_item(true, true)),
        tf(
            "room.lowPriorityMutedUnreadBreakdown",
            &[("main", "3"), ("threads", "2")]
        )
    );

    let named = AddressConflict {
        localpart: "project".into(),
        full_address: "#project:example.invalid".into(),
        server: "example.invalid".into(),
        room_name: "Project".into(),
    };
    assert_eq!(
        address_conflict_text(&named),
        tf(
            "dialog.roomAddressInUse",
            &[
                ("fullAddress", "#project:example.invalid"),
                ("server", "example.invalid"),
                ("roomName", "Project"),
            ],
        )
    );
    let unnamed = AddressConflict {
        room_name: "   ".into(),
        ..named
    };
    assert_eq!(
        address_conflict_text(&unnamed),
        tf(
            "dialog.roomAddressInUseUnnamed",
            &[
                ("fullAddress", "#project:example.invalid"),
                ("server", "example.invalid"),
            ],
        )
    );

    let net = t("directory.failureNetwork");
    assert_eq!(
        add_room_failure_text(OperationFailureKind::Forbidden),
        t("spaceAddRooms.failedForbidden")
    );
    assert_eq!(
        add_room_failure_text(OperationFailureKind::Network),
        tf("spaceAddRooms.failed", &[("reason", net.as_ref())])
    );

    assert_eq!(
        created_link_failed_text(ROOM_NAME, SPACE_NAME, OperationFailureKind::Forbidden),
        tf(
            "spaceAddRooms.createdLinkFailedForbidden",
            &[("roomName", ROOM_NAME), ("spaceName", SPACE_NAME)],
        )
    );
    assert_eq!(
        created_link_failed_text("", SPACE_NAME, OperationFailureKind::Forbidden),
        tf(
            "spaceAddRooms.createdLinkFailedForbiddenUnnamed",
            &[("spaceName", SPACE_NAME)],
        )
    );
    assert_eq!(
        created_link_failed_text(ROOM_NAME, SPACE_NAME, OperationFailureKind::Network),
        tf(
            "spaceAddRooms.createdLinkFailed",
            &[
                ("roomName", ROOM_NAME),
                ("spaceName", SPACE_NAME),
                ("reason", net.as_ref()),
            ],
        )
    );
    assert_eq!(
        created_link_failed_text(" ", SPACE_NAME, OperationFailureKind::Network),
        tf(
            "spaceAddRooms.createdLinkFailedUnnamed",
            &[("spaceName", SPACE_NAME), ("reason", net.as_ref())],
        )
    );

    let mut state = AppState::default();
    let model = compose_sidebar_for_state(&state);
    assert_eq!(
        list_status_text(&state, &model),
        Some(t("roomList.loading"))
    );

    state.room_list.readiness = RoomListReadiness::Failed {
        source: RoomListSource::Live,
        generation: 1,
        kind: koushi_gpui_bridge::state::RoomListFailureKind::Connectivity,
    };
    let model = compose_sidebar_for_state(&state);
    assert_eq!(list_status_text(&state, &model), Some(t("roomList.failed")));

    state.rooms = vec![sample_room(ROOM_ID, ROOM_NAME, 1, false, &[])].into();
    let model = compose_sidebar_for_state(&state);
    assert_eq!(
        list_status_text(&state, &model),
        Some(gpui_kit::SharedString::from(format!(
            "{} {}",
            t("roomList.provisionalCached"),
            t("roomList.failed")
        )))
    );

    state.room_list.readiness = RoomListReadiness::Loading {
        source: RoomListSource::Cache,
        generation: 1,
    };
    let model = compose_sidebar_for_state(&state);
    assert_eq!(
        list_status_text(&state, &model),
        Some(t("roomList.provisionalCached"))
    );

    assert!(!description_needs_toggle("Short space note."));
    assert!(description_needs_toggle("Line 1\nLine 2\nLine 3\nLine 4"));
}

#[gpui::test]
fn add_existing_rooms_dialog_renders_per_row_failure_reasons(cx: &mut TestAppContext) {
    let _guard = LOCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = i18n::set_locale(&Default::default());
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();

    let mut state = AppState::default();
    state.spaces = vec![sample_space(None)];
    state.navigation.active_space_id = Some(SPACE_ID.into());
    let room_a = "!a:example.invalid";
    let room_b = "!b:example.invalid";
    state.rooms = vec![
        sample_room(room_a, "Alpha Room", 0, false, &[]),
        sample_room(room_b, "Beta Room", 0, false, &[]),
    ]
    .into();
    state.space_child_links.entries = vec![
        SpaceChildLinkResult {
            request_id: 1,
            space_id: SPACE_ID.into(),
            child_room_id: room_a.into(),
            outcome: SpaceChildLinkOutcome::Failed {
                reason: OperationFailureKind::Forbidden,
            },
        },
        SpaceChildLinkResult {
            request_id: 2,
            space_id: SPACE_ID.into(),
            child_room_id: room_b.into(),
            outcome: SpaceChildLinkOutcome::Failed {
                reason: OperationFailureKind::Network,
            },
        },
    ];

    let (bridge, rx) = start_bridge("add-existing");
    drop(rx);
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| AddExisting::new(store.clone(), SPACE_ID.into(), window, cx));
        let frame = cx.new(|_| Frame(view, 460., 460.));
        Root::new(frame, window, cx)
    });
    vcx.simulate_resize(size(px(460.), px(460.)));
    settle(vcx);

    let shown = painted(vcx);
    let forbidden = t("spaceAddRooms.failedForbidden");
    let net_reason = t("directory.failureNetwork");
    let network = tf("spaceAddRooms.failed", &[("reason", net_reason.as_ref())]);
    assert!(
        contains_text(&shown, forbidden.as_ref()),
        "missing {forbidden:?} in {shown:?}"
    );
    assert!(
        contains_text(&shown, network.as_ref()),
        "missing {network:?} in {shown:?}"
    );
}

#[gpui::test]
fn create_room_dialog_renders_about_link_and_post_create_link_failure_modal(
    cx: &mut TestAppContext,
) {
    let _guard = LOCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = i18n::set_locale(&Default::default());
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();

    let mut state = AppState::default();
    state.spaces = vec![sample_space(None)];
    state.navigation.active_space_id = Some(SPACE_ID.into());
    // Open with Public default so the address section is visible immediately.
    let (bridge, mut bridge_rx) = start_bridge("create-room");
    let (tx, msgs) = futures::channel::mpsc::unbounded();
    tx.unbounded_send(BridgeMsg::State(Arc::new(state.clone())))
        .unwrap();
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let blank = cx.new(|_| Blank);
        Root::new(blank, window, cx)
    });
    vcx.simulate_resize(size(px(720.), px(720.)));
    settle(vcx);

    // 1. Open CreateRoomDialog inside a Space, submit a private room, then
    // settle RoomCreated with a recorded SpaceChildLinkOutcome::Failed entry.
    vcx.update(|window, cx| open_create_room(store.clone(), window, cx));
    settle(vcx);
    // Drain initial draft open command.
    let _ = drain_bridge_requests(&mut bridge_rx, Duration::from_millis(200));

    vcx.update(|window, cx| window.click("create", cx));
    settle(vcx);
    let create_req = drain_bridge_requests(&mut bridge_rx, Duration::from_millis(500))
        .into_iter()
        .last()
        .expect("CreateRoom request id");

    let mut failed_state = state.clone();
    failed_state
        .space_child_links
        .entries
        .push(SpaceChildLinkResult {
            request_id: create_req.sequence,
            space_id: SPACE_ID.into(),
            child_room_id: ROOM_ID.into(),
            outcome: SpaceChildLinkOutcome::Failed {
                reason: OperationFailureKind::Network,
            },
        });
    tx.unbounded_send(BridgeMsg::State(Arc::new(failed_state)))
        .unwrap();
    tx.unbounded_send(BridgeMsg::Event(CoreEvent::Room(RoomEvent::RoomCreated {
        request_id: create_req,
        room_id: ROOM_ID.into(),
    })))
    .unwrap();
    settle(vcx);

    let shown = painted(vcx);
    let title = t("spaceAddRooms.createdLinkFailedTitle");
    let net_reason = t("directory.failureNetwork");
    let body = tf(
        "spaceAddRooms.createdLinkFailedUnnamed",
        &[("spaceName", SPACE_NAME), ("reason", net_reason.as_ref())],
    );
    assert!(
        contains_text(&shown, title.as_ref()),
        "missing modal title {title:?} in {shown:?}"
    );
    assert!(
        contains_text(&shown, body.as_ref()),
        "missing modal body {body:?} in {shown:?}"
    );
    // Clicking "Add existing room" closes the failure modal and opens AddExisting.
    vcx.update(|window, cx| window.click("created-link-failed-add-existing", cx));
    settle(vcx);
    assert!(
        vcx.update(|window, _| window.try_find("created-link-failed-done").is_none()),
        "post-create failure modal should close after clicking Add existing room"
    );
    vcx.update(koushi_gpui_client::ui::close_dialog);
    settle(vcx);

    // 2. Verify all remaining modal body variants paint via open_created_link_failed.
    for (room_name, reason) in [
        (ROOM_NAME, OperationFailureKind::Network),
        (ROOM_NAME, OperationFailureKind::Forbidden),
        ("", OperationFailureKind::Forbidden),
    ] {
        let expected = created_link_failed_text(room_name, SPACE_NAME, reason);
        vcx.update(|window, cx| {
            open_created_link_failed(
                store.clone(),
                SPACE_ID.into(),
                SPACE_NAME.into(),
                room_name.into(),
                reason,
                window,
                cx,
            )
        });
        settle(vcx);
        let shown = painted(vcx);
        assert!(
            contains_text(&shown, expected.as_ref()),
            "missing {expected:?} in {shown:?}"
        );
        vcx.update(|window, cx| window.click("created-link-failed-done", cx));
        settle(vcx);
    }

    // 3. Verify CreateRoomDialog shows dialog.roomAddressAbout when editing a
    // public room address (a public Space defaults the dialog to Public).
    let mut public_state = AppState::default();
    let mut public_space = sample_space(None);
    public_space.join_rule = Some(koushi_gpui_bridge::state::RoomJoinRule::Public);
    public_state.spaces = vec![public_space];
    public_state.navigation.active_space_id = Some(SPACE_ID.into());
    tx.unbounded_send(BridgeMsg::State(Arc::new(public_state)))
        .unwrap();
    settle(vcx);

    let (_root2, vcx2) = cx.add_window_view(|window, cx| {
        let dialog = cx.new(|cx| CreateRoomDialog::new(store.clone(), window, cx));
        let frame = cx.new(|_| Frame(dialog, 520., 760.));
        Root::new(frame, window, cx)
    });
    vcx2.simulate_resize(size(px(520.), px(760.)));
    settle(vcx2);
    vcx2.update(|window, cx| window.click("create-address-change", cx));
    settle(vcx2);
    let shown = painted(vcx2);
    let about = t("dialog.roomAddressAbout");
    assert!(
        contains_text(&shown, about.as_ref()),
        "missing {about:?} in {shown:?}"
    );
}

#[gpui::test]
fn space_members_renders_invite_search_failed_inline(cx: &mut TestAppContext) {
    let _guard = LOCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = i18n::set_locale(&Default::default());
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();

    let mut state = AppState::default();
    state.spaces = vec![sample_space(None)];
    state.space_members.selected_space_id = Some(SPACE_ID.into());

    let (bridge, mut bridge_rx) = start_bridge("space-members-search-fail");
    let (tx, msgs) = futures::channel::mpsc::unbounded();
    tx.unbounded_send(BridgeMsg::State(Arc::new(state)))
        .unwrap();
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| SpaceMembers::new(store.clone(), SPACE_ID.into(), true, window, cx));
        let frame = cx.new(|_| Frame(view, 400., 560.));
        Root::new(frame, window, cx)
    });
    vcx.simulate_resize(size(px(400.), px(560.)));
    settle(vcx);
    let _ = drain_bridge_requests(&mut bridge_rx, Duration::from_millis(200));

    vcx.simulate_input("alice");
    vcx.executor().advance_clock(Duration::from_millis(300));
    settle(vcx);

    let reqs = drain_bridge_requests(&mut bridge_rx, Duration::from_millis(500));
    let search_req = reqs
        .into_iter()
        .last()
        .expect("SearchInviteTargets request id");
    tx.unbounded_send(BridgeMsg::Failed {
        request_id: search_req,
        failure: CoreFailure::RoomOperationFailed {
            kind: RoomFailureKind::Network,
        },
    })
    .unwrap();
    settle(vcx);

    let shown = painted(vcx);
    let expected = t("dialog.inviteSearchFailed");
    assert!(
        contains_text(&shown, expected.as_ref()),
        "missing {expected:?} in {shown:?}"
    );
}

#[gpui::test]
fn sidebar_renders_space_description_toggle_banners_and_manual_unread(cx: &mut TestAppContext) {
    let _guard = LOCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = i18n::set_locale(&Default::default());
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();

    let long_topic = "Line one of the synthetic space description.\nLine two gives more context.\nLine three explains room norms.\nLine four overflows the clamp so the toggle shows.";
    let mut state = AppState::default();
    let mut space = sample_space(Some(long_topic));
    space.child_room_ids = vec![ROOM_ID.into(), "!manual:example.invalid".into()];
    state.spaces = vec![space];
    state.navigation.active_space_id = Some(SPACE_ID.into());
    state.rooms = vec![
        sample_room(ROOM_ID, ROOM_NAME, 3, false, &[SPACE_ID]),
        sample_room(
            "!manual:example.invalid",
            "Manual Unread",
            0,
            true,
            &[SPACE_ID],
        ),
    ]
    .into();
    state.room_list.readiness = RoomListReadiness::Loading {
        source: RoomListSource::Cache,
        generation: 1,
    };

    let (bridge, rx) = start_bridge("sidebar-area6");
    drop(rx);
    let (tx, msgs) = futures::channel::mpsc::unbounded();
    tx.unbounded_send(BridgeMsg::State(Arc::new(state.clone())))
        .unwrap();
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let sidebar = cx.new(|cx| Sidebar::new(store.clone(), window, cx));
        let frame = cx.new(|_| Frame(sidebar, 300., 760.));
        Root::new(frame, window, cx)
    });
    vcx.simulate_resize(size(px(300.), px(760.)));
    settle(vcx);

    let shown = painted(vcx);
    let show_more = t("space.descriptionShowMore");
    let show_less = t("space.descriptionShowLess");
    let provisional = t("roomList.provisionalCached");
    assert!(
        contains_text(&shown, show_more.as_ref()),
        "missing {show_more:?} in {shown:?}"
    );
    assert!(
        contains_text(&shown, provisional.as_ref()),
        "missing {provisional:?} in {shown:?}"
    );

    // Toggle Show more -> Show less -> Show more.
    vcx.update(|window, cx| window.click("space-description-toggle", cx));
    settle(vcx);
    let expanded = painted(vcx);
    assert!(
        contains_text(&expanded, show_less.as_ref()),
        "missing {show_less:?} in {expanded:?}"
    );

    vcx.update(|window, cx| window.click("space-description-toggle", cx));
    settle(vcx);
    let collapsed = painted(vcx);
    assert!(
        contains_text(&collapsed, show_more.as_ref()),
        "missing {show_more:?} after collapsing in {collapsed:?}"
    );

    // Short Space description omits the toggle.
    let mut short_desc_state = state.clone();
    short_desc_state.spaces[0].topic = Some("Short summary.".into());
    tx.unbounded_send(BridgeMsg::State(Arc::new(short_desc_state)))
        .unwrap();
    settle(vcx);
    assert!(
        vcx.update(|window, _| window.try_find("space-description-toggle").is_none()),
        "short description should not render a toggle"
    );

    // Restore long description for the remaining sidebar assertions.
    tx.unbounded_send(BridgeMsg::State(Arc::new(state.clone())))
        .unwrap();
    settle(vcx);

    // Verify unread badge and manual-unread dot + accessible label exist.
    let manual_unread = t("room.manuallyMarkedUnread");
    let has_manual_label = vcx.update(|window, _| {
        let row = window.find("room-rooms-!manual:example.invalid");
        row.label()
            .is_some_and(|label| label.contains(manual_unread.as_ref()))
    });
    assert!(has_manual_label, "manual unread label missing on row");

    // Failed empty room list shows roomList.failed.
    let mut failed_empty = AppState::default();
    failed_empty.room_list.readiness = RoomListReadiness::Failed {
        source: RoomListSource::Live,
        generation: 2,
        kind: koushi_gpui_bridge::state::RoomListFailureKind::Connectivity,
    };
    tx.unbounded_send(BridgeMsg::State(Arc::new(failed_empty)))
        .unwrap();
    settle(vcx);
    let shown_failed = painted(vcx);
    let failed_text = t("roomList.failed");
    assert!(
        contains_text(&shown_failed, failed_text.as_ref()),
        "missing {failed_text:?} in {shown_failed:?}"
    );
}
