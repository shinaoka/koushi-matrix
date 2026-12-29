//! Managing rooms and spaces: the directory pane, the space members panel and
//! the pure rules around them, in windows of a few widths.

extern crate gpui_kit as gpui;

use std::sync::Arc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, Window, component::Root, div, px,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    state::{AppState, DirectoryQueryState, RoomJoinRule, SpaceMemberEntry, SpaceMembersState},
};
use koushi_gpui_client::{
    explore::{Explore, Target, parse_target},
    panels::{Panel, room_info::RoomInfoPanel, space_info},
    room_manage::can_report,
    space_members::{SpaceMembers, busy, failure_id, matching},
    store::Store,
};

const LONG: &str = "A room name that is far too long for the narrow pane it has to be shown in";

struct Pane<V: 'static + Render>(Entity<V>, f32);

impl<V: 'static + Render> Render for Pane<V> {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(self.1)).h(px(600.)).child(self.0.clone())
    }
}

struct Blank;

impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn store(state: AppState, cx: &mut TestAppContext) -> Entity<Store> {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!(
        "koushi-gpui-rooms-{}-{}",
        std::process::id(),
        rand_suffix()
    ));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
    cx.new(|cx| Store::new(bridge, msgs, cx))
}

fn rand_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

fn settle(cx: &mut gpui_kit::VisualTestContext) {
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }
}

fn directory(rooms: usize) -> AppState {
    let mut state = AppState::default();
    let rooms: Vec<_> = (0..rooms)
        .map(|i| {
            serde_json::json!({
                "room_id": format!("!room{i}:example.invalid"),
                "canonical_alias": format!("#room{i}:example.invalid"),
                "room_type": if i == 1 { serde_json::json!("m.space") } else { serde_json::Value::Null },
                "name": LONG,
                "topic": LONG,
                "avatar_url": null,
                "joined_members": 3 + i,
                "world_readable": true,
                "guest_can_join": true,
            })
        })
        .collect();
    state.directory.query = serde_json::from_value::<DirectoryQueryState>(serde_json::json!({
        "kind": "results",
        "request_id": 1,
        "query": {"term": null, "server_name": null, "limit": 20, "since": null},
        "rooms": rooms,
        "next_batch": "more",
    }))
    .unwrap();
    state
}

#[gpui::test]
fn directory_results_stay_inside_a_narrow_pane(cx: &mut TestAppContext) {
    let store = store(directory(3), cx);
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| Explore::new(store.clone(), false, window, cx));
        let pane = cx.new(|_| Pane(view, 420.));
        Root::new(pane, window, cx)
    });
    settle(cx);
    let bounds = |cx: &mut gpui_kit::VisualTestContext, id: &'static str| {
        cx.update(|window, _| window.find(id).bounds())
    };
    for id in [
        "directory-!room0:example.invalid",
        "directory-!room1:example.invalid",
        "directory-join-!room0:example.invalid",
        "directory-more",
        "directory-search",
        "directory-preview",
    ] {
        let found = bounds(cx, id);
        assert!(found.right() <= px(420.), "{id} passes the pane: {found:?}");
    }
    assert!(bounds(cx, "directory-!room0:example.invalid").size.width >= px(300.));
}

#[gpui::test]
fn the_directory_shows_nothing_but_what_core_gave(cx: &mut TestAppContext) {
    let store = store(AppState::default(), cx);
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| Explore::new(store.clone(), true, window, cx));
        let pane = cx.new(|_| Pane(view, 800.));
        Root::new(pane, window, cx)
    });
    settle(cx);
    let rows = cx.update(|window, _| window.find_all("directory-!room0:example.invalid").len());
    assert_eq!(rows, 0);
    // The forms are there.
    cx.update(|window, _| {
        window.find("directory-search");
        window.find("directory-preview");
    });
}

#[gpui::test]
fn space_members_rows_fill_the_panel(cx: &mut TestAppContext) {
    let mut state = AppState::default();
    state.space_members = serde_json::from_value::<SpaceMembersState>(serde_json::json!({
        "selected_space_id": "!space:example.invalid",
        "generation": 1,
        "space_joined": [member("@a:example.invalid", "joined"), member("@b:example.invalid", "joined")],
        "space_invited": [member("@c:example.invalid", "invited")],
        "child_room_only": [member("@d:example.invalid", "child")],
        "child_room_count": 1,
        "complete_child_room_count": 1,
        "incomplete_child_room_count": 0,
        "can_edit_roles": false,
        "operation": {"kind": "idle"},
    }))
    .unwrap();
    let store = store(state, cx);
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            SpaceMembers::new(
                store.clone(),
                "!space:example.invalid".into(),
                false,
                window,
                cx,
            )
        });
        let pane = cx.new(|_| Pane(view, 360.));
        Root::new(pane, window, cx)
    });
    settle(cx);
    for user in [
        "@a:example.invalid",
        "@c:example.invalid",
        "@d:example.invalid",
    ] {
        let found = cx.update(|window, _| {
            window
                .find(gpui_kit::SharedString::from(format!("space-member-{user}")))
                .bounds()
        });
        assert!(
            found.right() <= px(360.),
            "{user} passes the panel: {found:?}"
        );
        assert!(found.size.width >= px(300.), "{user} is short: {found:?}");
    }
    // A child-room-only person can be invited, an invited one cancelled.
    cx.update(|window, _| {
        window.find("invite-@d:example.invalid");
        window.find("cancel-@c:example.invalid");
    });
}

fn member(user: &str, kind: &str) -> serde_json::Value {
    serde_json::json!({
        "user_id": user,
        "display_name": null,
        "display_label": format!("{LONG} {user}"),
        "original_display_label": "",
        "avatar_url": null,
        "power_level": 0,
        "role": "user",
        "membership": match kind { "joined" => "space_joined", "invited" => "space_invited", _ => "child_room_only" },
        "child_room_ids": [],
        "invite_pending": false,
        "role_options": [],
    })
}

#[test]
fn addresses_and_links_name_what_to_preview() {
    assert!(matches!(
        parse_target("#a:example.org"),
        Target::Room { .. }
    ));
    assert_eq!(parse_target("@a:example.org"), Target::User);
    assert_eq!(parse_target("nonsense"), Target::Unrecognised);
}

#[test]
fn a_report_needs_a_reason() {
    assert!(!can_report("   "));
    assert!(can_report(" spam "));
}

#[test]
fn search_space_members_matches_either_width() {
    let member = |user_id: &str, label: &str| -> SpaceMemberEntry {
        serde_json::from_value(serde_json::json!({
            "user_id": user_id,
            "display_name": null,
            "display_label": label,
            "original_display_label": label,
            "avatar_url": null,
            "power_level": 0,
            "role": "user",
            "membership": "space_joined",
            "child_room_ids": [],
            "invite_pending": false,
            "role_options": [],
        }))
        .unwrap()
    };
    let full = [member("@full:example.invalid", "ＡＢＣ ナカムラ")];
    let half = [member("@half:example.invalid", "ABC ナカムラ")];
    assert_eq!(matching(&full, "abc").len(), 1);
    assert_eq!(matching(&half, "ａｂｃ").len(), 1);
    assert_eq!(matching(&full, "ﾅｶﾑﾗ").len(), 1);
}

#[test]
fn space_member_search_matches_label_and_id() {
    let state: SpaceMembersState = serde_json::from_value(serde_json::json!({
        "selected_space_id": "!s:example.invalid", "generation": 1,
        "space_joined": [member("@anna:example.invalid", "joined"), member("@bob:example.invalid", "joined")],
        "space_invited": [], "child_room_only": [],
        "child_room_count": 0, "complete_child_room_count": 0, "incomplete_child_room_count": 0,
        "can_edit_roles": false, "operation": {"kind": "idle"},
    }))
    .unwrap();
    assert_eq!(matching(&state.space_joined, "").len(), 2);
    assert_eq!(matching(&state.space_joined, " ANNA ").len(), 1);
    assert_eq!(matching(&state.space_joined, "zzz").len(), 0);
    assert!(!busy(&state));
    assert_eq!(failure_id(&state), None);
}

#[test]
fn a_failed_invite_and_a_failed_load_say_different_things() {
    let mut state = SpaceMembersState::default();
    state.operation = serde_json::from_value(serde_json::json!({
        "kind": "failed", "request_id": 1, "space_id": "!s:x", "user_id": "@a:x",
        "generation": 1, "failureKind": "forbidden",
    }))
    .unwrap();
    assert_eq!(failure_id(&state), Some("spaceMembers.inviteFailed"));
    state.operation = serde_json::from_value(serde_json::json!({
        "kind": "failed", "request_id": 1, "space_id": "!s:x", "user_id": null,
        "generation": 1, "failureKind": "network",
    }))
    .unwrap();
    assert_eq!(failure_id(&state), Some("spaceMembers.loadFailed"));
}

const SPACE: &str = "!space:example.invalid";

fn space_state(can_edit: bool) -> AppState {
    let mut state = AppState::default();
    state.spaces = serde_json::from_value(serde_json::json!([{
        "space_id": SPACE, "display_name": LONG, "child_room_ids": [],
    }]))
    .unwrap();
    state.space_children = serde_json::from_value(serde_json::json!({
        "selected_space_id": SPACE,
        "generation": 1,
        "children": [{
            "room_id": "!out:example.invalid", "display_name": LONG,
            "membership": "not_joined", "can_join": true, "is_space": false,
            "joined_members": 3, "suggested": false,
        }],
        "can_edit_suggested": can_edit,
    }))
    .unwrap();
    state
}

#[gpui::test]
fn a_space_id_opens_the_space_panel_and_a_room_id_does_not(cx: &mut TestAppContext) {
    let store = store(space_state(true), cx);
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let blank = cx.new(|_| Blank);
        let pane = cx.new(|_| Pane(blank, 360.));
        Root::new(pane, window, cx)
    });
    let (space, room) = cx.update(|window, cx| {
        let space = Panel::RoomInfo {
            room_id: SPACE.into(),
        }
        .build(store.clone(), window, cx);
        let room = Panel::RoomInfo {
            room_id: "!room:example.invalid".into(),
        }
        .build(store.clone(), window, cx);
        (space.entity_type(), room.entity_type())
    });
    assert_eq!(space, std::any::TypeId::of::<space_info::SpaceInfoPanel>());
    assert_ne!(room, std::any::TypeId::of::<space_info::SpaceInfoPanel>());
    let state = store.read_with(cx, |store, _| store.state().clone());
    let title = |id: &str| Panel::RoomInfo { room_id: id.into() }.title_in(&state);
    assert_ne!(title(SPACE), title("!room:example.invalid"));
}

#[gpui::test]
fn the_suggested_toggle_shows_only_where_core_allows_it(cx: &mut TestAppContext) {
    for (can_edit, shown) in [(true, true), (false, false)] {
        let store = store(space_state(can_edit), cx);
        let (_root, cx) = cx.add_window_view(|window, cx| {
            let view = cx
                .new(|cx| space_info::SpaceInfoPanel::new(store.clone(), SPACE.into(), window, cx));
            let pane = cx.new(|_| Pane(view, 360.));
            Root::new(pane, window, cx)
        });
        settle(cx);
        let found = cx.update(|window, _| {
            window
                .find_all(gpui_kit::SharedString::from("suggest-!out:example.invalid"))
                .len()
        });
        assert_eq!(found > 0, shown, "can_edit {can_edit}");
        let join = cx.update(|window, _| {
            window
                .find_all(gpui_kit::SharedString::from(
                    "space-join-!out:example.invalid",
                ))
                .len()
        });
        assert!(join > 0, "Core says it can be joined");
    }
}

#[gpui::test]
fn the_suggested_toggle_sends_cores_command(cx: &mut TestAppContext) {
    let store = store(space_state(true), cx);
    let mut matched = false;
    store.read_with(cx, |store, _| {
        store.bridge().send(|id| {
            let command = space_info::suggested_command(id, SPACE.into(), "!c:x".into(), true);
            matched = matches!(
                command,
                koushi_gpui_bridge::protocol::CoreCommand::Room(
                    koushi_gpui_bridge::protocol::RoomCommand::SetSpaceChildSuggested {
                        suggested: true,
                        ..
                    }
                )
            );
            command
        });
    });
    assert!(matched);
}

#[test]
fn a_local_change_is_saved_only_when_core_holds_it() {
    use space_info::{Status, local_status};
    assert_eq!(local_status(false, "old", "new"), Status::Saving);
    assert_eq!(local_status(false, " new ", "new"), Status::Saved);
    assert_eq!(local_status(true, "old", "new"), Status::Failed);
}

fn request(sequence: u64) -> koushi_gpui_bridge::protocol::RequestId {
    koushi_gpui_bridge::protocol::RequestId {
        connection_id: koushi_gpui_bridge::protocol::RuntimeConnectionId(1),
        sequence,
    }
}

#[test]
fn a_person_is_looked_for_first_and_a_room_made_only_after_the_answer() {
    use koushi_gpui_bridge::protocol::{
        CoreCommand, CoreEvent, CoreFailure, DirectMessageMissingPolicy, RoomCommand, RoomEvent,
    };
    use koushi_gpui_client::{
        direct_message::{Lookup, create_command, lookup_command, outcome},
        store::StoreEvent,
    };
    let policy = |command: CoreCommand| match command {
        CoreCommand::Room(RoomCommand::StartDirectMessage {
            missing, user_id, ..
        }) => {
            assert_eq!(user_id, "@member1:example.invalid");
            missing
        }
        other => panic!("{other:?}"),
    };
    let user = "@member1:example.invalid";
    assert_eq!(
        policy(lookup_command(request(1), user)),
        DirectMessageMissingPolicy::Report
    );
    assert_eq!(
        policy(create_command(request(2), user)),
        DirectMessageMissingPolicy::Create
    );
    let room = |event: RoomEvent| StoreEvent::Core(CoreEvent::Room(event));
    let missing = room(RoomEvent::DirectMessageMissing {
        request_id: request(1),
    });
    assert_eq!(outcome(request(1), &missing), Lookup::Missing);
    // Another press's answer neither asks nor ends this one.
    assert_eq!(outcome(request(5), &missing), Lookup::Other);
    let started = room(RoomEvent::DirectMessageStarted {
        request_id: request(1),
        room_id: "!dm:example.invalid".into(),
    });
    assert_eq!(outcome(request(1), &started), Lookup::Done);
    let failed = StoreEvent::Failed {
        request_id: request(1),
        failure: CoreFailure::SessionRequired,
    };
    assert_eq!(outcome(request(1), &failed), Lookup::Done);
}

#[test]
fn leaving_a_space_leaves_the_chosen_rooms_in_cores_order() {
    use koushi_gpui_bridge::state::SpaceLeaveCandidate;
    use koushi_gpui_client::spaces::{LeaveChoice, rooms_to_leave};
    let candidates: Vec<SpaceLeaveCandidate> = ["!a", "!b", "!c"]
        .iter()
        .map(|id| {
            serde_json::from_value(serde_json::json!({
                "room_id": format!("{id}:example.invalid"),
                "display_name": "Room",
                "avatar": null,
                "in_other_space": false,
            }))
            .unwrap()
        })
        .collect();
    let ticked = ["!c:example.invalid", "!a:example.invalid"]
        .map(String::from)
        .into_iter()
        .collect();
    let ids = |choice| rooms_to_leave(choice, &candidates, &ticked);
    assert!(ids(LeaveChoice::SpaceOnly).is_empty());
    assert_eq!(ids(LeaveChoice::All).len(), 3);
    assert_eq!(
        ids(LeaveChoice::Selected),
        ["!a:example.invalid", "!c:example.invalid"]
    );
}

const ROOM: &str = "!room:example.invalid";

/// A room whose join rule is restricted to `SPACE`, as Core reports it.
fn restricted_room(draft: Option<(Option<RoomJoinRule>, Vec<&str>)>) -> AppState {
    use koushi_gpui_bridge::state::{
        RestrictedConditions, RoomAccessCondition, RoomAccessDraft, RoomAccessDraftScope,
        RoomAllowTarget, RoomAllowTargetKind,
    };
    let mut state = space_state(true);
    let mut settings: koushi_gpui_bridge::state::RoomSettingsSnapshot =
        serde_json::from_value(serde_json::json!({
            "room_id": ROOM,
            "name": "Room",
            "topic": "Topic",
            "avatar_url": null,
            "join_rule": "restricted",
            "history_visibility": "shared",
            "permissions": {
                "can_edit_settings": true, "can_change_join_rule": true,
                "can_change_topic": true, "can_edit_roles": false, "can_invite": false,
                "can_kick": false, "can_ban": false, "can_unban": false,
            },
            "members": [],
        }))
        .unwrap();
    settings.access = RoomAccessCondition {
        join_rule: Some(RoomJoinRule::Restricted),
        restricted: Some(RestrictedConditions::MembershipOnly),
        allow_targets: vec![RoomAllowTarget {
            kind: RoomAllowTargetKind::Space,
            room_id: SPACE.into(),
        }],
    };
    state.room_management.selected_room_id = Some(ROOM.into());
    state.room_management.settings = Some(settings);
    if let Some((rule, targets)) = draft {
        let mut draft = RoomAccessDraft::new(RoomAccessDraftScope::Room {
            room_id: ROOM.into(),
        });
        draft.rule = rule;
        draft.allow_targets = targets.into_iter().map(String::from).collect();
        draft.touched = true;
        state.room_management.draft = Some(draft);
    }
    state
}

/// Whether the panel shows the first space's tick, Save and Cancel of the join rule.
fn join_rule_controls(state: AppState, cx: &mut TestAppContext) -> (bool, bool, bool) {
    let store = store(state, cx);
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| RoomInfoPanel::new(store.clone(), ROOM.into(), window, cx));
        let pane = cx.new(|_| Pane(view, 420.));
        Root::new(pane, window, cx)
    });
    settle(cx);
    cx.update(|window, _| {
        (
            !window.find_all(("allow-space", 0usize)).is_empty(),
            !window
                .find_all(gpui_kit::SharedString::from("save-join-rule"))
                .is_empty(),
            !window
                .find_all(gpui_kit::SharedString::from("cancel-join-rule"))
                .is_empty(),
        )
    })
}

#[gpui::test]
fn a_restricted_room_is_shown_restricted_with_its_spaces(cx: &mut TestAppContext) {
    let (space, save, cancel) = join_rule_controls(restricted_room(None), cx);
    assert!(
        space,
        "the joined space is offered, ticked as the room has it"
    );
    assert!(!save && !cancel, "nothing to save yet");
}

#[gpui::test]
fn the_join_rule_is_saved_only_when_it_differs(cx: &mut TestAppContext) {
    // The same rule and space chosen again is no change.
    let same = restricted_room(Some((Some(RoomJoinRule::Restricted), vec![SPACE])));
    let (_, save, _) = join_rule_controls(same, cx);
    assert!(!save);
    // Another rule is a change; so is a restricted rule without its space.
    let other = restricted_room(Some((Some(RoomJoinRule::Invite), vec![])));
    let (_, save, cancel) = join_rule_controls(other, cx);
    assert!(save && cancel);
}

/// Who can read is never changed by the choice alone.
#[gpui::test]
fn who_can_read_waits_for_save(cx: &mut TestAppContext) {
    use koushi_gpui_bridge::state::RoomHistoryVisibility;
    let shown = |history, cx: &mut TestAppContext| {
        let mut state = restricted_room(Some((Some(RoomJoinRule::Restricted), vec![SPACE])));
        state.room_management.draft.as_mut().unwrap().history = history;
        let store = store(state, cx);
        let (_root, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| RoomInfoPanel::new(store.clone(), ROOM.into(), window, cx));
            let pane = cx.new(|_| Pane(view, 420.));
            Root::new(pane, window, cx)
        });
        settle(cx);
        cx.update(|window, _| {
            !window
                .find_all(gpui_kit::SharedString::from("save-history"))
                .is_empty()
        })
    };
    assert!(!shown(None, cx));
    assert!(!shown(Some(RoomHistoryVisibility::Shared), cx));
    assert!(shown(Some(RoomHistoryVisibility::WorldReadable), cx));
}

#[test]
fn saving_is_off_for_a_policy_that_cannot_be_sent() {
    use koushi_gpui_bridge::state::RoomAccessPolicy;
    use koushi_gpui_client::panels::room_info::access_save;
    let confirmed = RoomAccessPolicy::new(RoomJoinRule::Restricted, vec![SPACE.into()]);
    assert_eq!(access_save(&confirmed, &confirmed, false), None);
    let empty = RoomAccessPolicy::new(RoomJoinRule::Restricted, vec![]);
    assert_eq!(access_save(&empty, &confirmed, false), Some(false));
    let invite = RoomAccessPolicy::new(RoomJoinRule::Invite, vec![]);
    assert_eq!(access_save(&invite, &confirmed, false), Some(true));
    assert_eq!(access_save(&invite, &confirmed, true), Some(false));
}

struct TallPane<V: 'static + Render>(Entity<V>);

impl<V: 'static + Render> Render for TallPane<V> {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(480.)).h(px(4000.)).child(self.0.clone())
    }
}

fn room_info_texts(state: AppState, cx: &mut TestAppContext) -> Vec<String> {
    use gpui_kit::{base::test_support::texts, size};
    let store = store(state, cx);
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| RoomInfoPanel::new(store.clone(), ROOM.into(), window, cx));
        let pane = cx.new(|_| TallPane(view));
        Root::new(pane, window, cx)
    });
    cx.simulate_resize(size(px(480.), px(4000.)));
    settle(cx);
    cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    })
}

fn has_id(shown: &[String], id: &str) -> bool {
    let expected = koushi_gpui_client::i18n::t(id);
    shown.iter().any(|s| s == expected.as_ref())
}

#[gpui::test]
fn room_info_renders_type_static_room_settings_and_return_to_invite(cx: &mut TestAppContext) {
    use gpui_kit::{base::test_support::texts, size};
    use koushi_gpui_bridge::state::RoomSummary;
    use koushi_gpui_client::i18n::t;

    let room_summary = |is_dm: bool| -> RoomSummary {
        serde_json::from_value(serde_json::json!({
            "room_id": ROOM,
            "display_name": "Synthetic Room",
            "display_label": "Synthetic Room",
            "is_dm": is_dm,
            "unread_count": 0,
            "notification_count": 0,
            "highlight_count": 0,
            "parent_space_ids": [],
        }))
        .unwrap()
    };

    // Regular room with an active invite workflow for this room.
    let mut state = restricted_room(None);
    state.rooms.push(room_summary(false));
    state.invite_workflow.query.room_id = Some(ROOM.into());
    let store = store(state, cx);
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| RoomInfoPanel::new(store.clone(), ROOM.into(), window, cx));
        let pane = cx.new(|_| TallPane(view));
        Root::new(pane, window, cx)
    });
    vcx.simulate_resize(size(px(480.), px(4000.)));
    settle(vcx);
    let shown: Vec<String> = vcx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    });
    for id in [
        "room.type",
        "search.scopeRoom",
        "room.roomSettings",
        "room.timeline",
        "room.subscribed",
        "room.searchIndex",
        "room.exactVerifiedResults",
        "room.dmList",
        "room.roomScoped",
        "room.returnToInvite",
    ] {
        assert!(has_id(&shown, id), "missing {id} in {shown:?}");
    }
    assert!(vcx.update(|window, _| window.try_find("return-to-invite").is_some()));
    // Clicking Return to invite re-opens the invite dialog.
    vcx.update(|window, cx| window.click("return-to-invite", cx));
    settle(vcx);
    assert!(vcx.update(|window, _| window.try_find("invite-send").is_some()));

    // Direct message without an active invite workflow.
    let mut dm_state = restricted_room(None);
    dm_state.rooms.push(room_summary(true));
    let dm_store = store_with_tag(dm_state, "dm", cx);
    let (_dm_root, dm_vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| RoomInfoPanel::new(dm_store.clone(), ROOM.into(), window, cx));
        let pane = cx.new(|_| TallPane(view));
        Root::new(pane, window, cx)
    });
    dm_vcx.simulate_resize(size(px(480.), px(4000.)));
    settle(dm_vcx);
    let dm_shown: Vec<String> = dm_vcx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    });
    for id in [
        "room.type",
        "room.directMessage",
        "room.roomSettings",
        "room.dmList",
        "room.globalDmList",
    ] {
        assert!(has_id(&dm_shown, id), "missing {id} in {dm_shown:?}");
    }
    assert!(
        !dm_shown
            .iter()
            .any(|line| line == t("room.roomScoped").as_ref()),
        "DM should show globalDmList, not roomScoped: {dm_shown:?}"
    );
    assert!(dm_vcx.update(|window, _| window.try_find("return-to-invite").is_none()));
}

fn store_with_tag(state: AppState, tag: &str, cx: &mut TestAppContext) -> Entity<Store> {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!(
        "koushi-gpui-rooms-{tag}-{}-{}",
        std::process::id(),
        rand_suffix()
    ));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
    cx.new(|cx| Store::new(bridge, msgs, cx))
}

#[gpui::test]
fn invites_view_renders_room_type_for_dm_room_and_space(cx: &mut TestAppContext) {
    use gpui_kit::base::test_support::texts;
    use koushi_gpui_bridge::state::InvitePreview;
    use koushi_gpui_client::invites_view::InvitesView;

    let invite = |room_id: &str, name: &str, is_dm: bool, is_space: bool| -> InvitePreview {
        serde_json::from_value(serde_json::json!({
            "room_id": room_id,
            "display_name": name,
            "topic": null,
            "inviter_display_name": "Member 1",
            "inviter_user_id": "@member1:example.invalid",
            "is_dm": is_dm,
            "is_space": is_space,
        }))
        .unwrap()
    };
    let mut state = AppState::default();
    state.invites = vec![
        invite("!dm:example.invalid", "DM Invite", true, false),
        invite("!space:example.invalid", "Space Invite", false, true),
        invite("!room:example.invalid", "Room Invite", false, false),
    ];
    let store = store_with_tag(state, "invites", cx);
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| InvitesView::new(store.clone(), cx));
        let pane = cx.new(|_| Pane(view, 560.));
        Root::new(pane, window, cx)
    });
    settle(vcx);
    let shown: Vec<String> = vcx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    });
    for id in [
        "room.type",
        "room.directMessage",
        "search.scopeSpace",
        "search.scopeRoom",
    ] {
        assert!(has_id(&shown, id), "missing {id} in {shown:?}");
    }
}

#[gpui::test]
fn room_info_renders_access_outcome_choices_warnings_and_share_link(cx: &mut TestAppContext) {
    use gpui_kit::{base::test_support::texts, size};
    use koushi_gpui_bridge::state::{
        InviteHistoryPolicy, InviteHistoryReadiness, RoomDirectoryVisibility,
        RoomHistoryVisibility, RoomSummary,
    };
    let mut state = restricted_room(Some((Some(RoomJoinRule::Invite), vec![])));
    state.rooms = vec![
        serde_json::from_value::<RoomSummary>(serde_json::json!({
            "room_id": ROOM,
            "display_name": "Room",
            "display_label": "Room",
            "is_dm": false,
            "is_encrypted": true,
            "unread_count": 0,
            "notification_count": 0,
            "highlight_count": 0,
            "parent_space_ids": [SPACE],
            "recency_stamp": 1_700_000_000_000u64,
        }))
        .unwrap(),
    ]
    .into();
    state.room_management.directory = RoomDirectoryVisibility::Public;
    let settings = state.room_management.settings.as_mut().unwrap();
    settings.share_link = Some("https://matrix.to/#/!room:example.invalid".into());
    state.room_management.draft.as_mut().unwrap().history =
        Some(RoomHistoryVisibility::WorldReadable);
    state.invite_workflow.query.room_id = Some(ROOM.into());
    state.invite_workflow.history_policy = Some(InviteHistoryPolicy {
        current_visibility: RoomHistoryVisibility::Shared,
        encrypted: true,
        can_edit: true,
        readiness: InviteHistoryReadiness::RecoveryRequired,
    });

    let store = store(state, cx);
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| RoomInfoPanel::new(store.clone(), ROOM.into(), window, cx));
        let pane = cx.new(|_| TallPane(view));
        Root::new(pane, window, cx)
    });
    cx.simulate_resize(size(px(480.), px(4000.)));
    settle(cx);

    let shown: Vec<String> = cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    });
    for id in [
        "room.shareUrl",
        "room.statusHistorySharedDescription",
        "room.accessAndHistoryHint",
        "room.accessChoicePublicSummary",
        "room.accessChoiceInviteSummary",
        "room.accessChoiceKnockSummary",
        "room.accessChoiceSpaceMembersSummary",
        "room.historySharedDescription",
        "room.historyInvitedDescription",
        "room.historyJoinedDescription",
        "room.historyWorldReadableDescription",
        "room.historyWorldReadableWarning",
        "room.historyRecoveryRequired",
        "room.accessDetailsLabel",
        "room.accessDetailsUnsaved",
        "room.accessOutcomeDirectoryPublic",
        "room.historySharedEncryptedHint",
    ] {
        assert!(has_id(&shown, id), "missing {id} in {shown:?}");
    }
    assert!(
        !has_id(&shown, "room.shareLinkCopied"),
        "not copied before click"
    );

    cx.update(|window, cx| window.click("copy-share-link", cx));
    settle(cx);
    let after_copy: Vec<String> = cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    });
    assert!(
        has_id(&after_copy, "room.shareLinkCopied"),
        "copied confirmation missing: {after_copy:?}"
    );
    let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(
        clipboard.as_deref(),
        Some("https://matrix.to/#/!room:example.invalid")
    );
}

#[gpui::test]
fn room_info_renders_confirmed_outcome_and_specific_save_errors(cx: &mut TestAppContext) {
    use koushi_gpui_bridge::state::{
        OperationFailureKind, RoomDirectoryVisibility, RoomHistoryVisibility,
        RoomManagementOperationKind, RoomManagementOperationState,
    };
    for (failure_kind, expected_error_id, directory, expected_dir_id, history, expected_hist_id) in [
        (
            OperationFailureKind::Forbidden,
            "room.settingForbidden",
            RoomDirectoryVisibility::Private,
            "room.accessOutcomeDirectoryPrivate",
            RoomHistoryVisibility::Joined,
            "room.statusHistoryLimitedDescription",
        ),
        (
            OperationFailureKind::PolicyNotVerified,
            "room.settingPolicyNotVerified",
            RoomDirectoryVisibility::Loading,
            "room.accessOutcomeDirectoryLoading",
            RoomHistoryVisibility::WorldReadable,
            "room.statusHistoryWorldReadableDescription",
        ),
        (
            OperationFailureKind::UnsupportedPolicyCondition,
            "room.settingUnsupportedPolicyCondition",
            RoomDirectoryVisibility::Failed,
            "room.accessOutcomeDirectoryFailed",
            RoomHistoryVisibility::Invited,
            "room.statusHistoryLimitedDescription",
        ),
    ] {
        let mut state = restricted_room(None);
        state.room_management.directory = directory;
        state
            .room_management
            .settings
            .as_mut()
            .unwrap()
            .history_visibility = history;
        state.room_management.operation = RoomManagementOperationState::Failed {
            request_id: 7,
            room_id: ROOM.into(),
            operation: RoomManagementOperationKind::Settings,
            kind: failure_kind,
        };
        let shown = room_info_texts(state, cx);
        for id in [
            "room.accessDetailsLabel",
            "room.accessDetailsConfirmed",
            expected_error_id,
            expected_dir_id,
            expected_hist_id,
        ] {
            assert!(has_id(&shown, id), "missing {id} in {shown:?}");
        }
    }
}

struct Swappable(Option<Entity<RoomInfoPanel>>);

impl Render for Swappable {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut root = div().w(px(480.)).h(px(600.));
        if let Some(panel) = &self.0 {
            root = root.child(panel.clone());
        }
        root
    }
}

#[gpui::test]
fn room_info_release_hook_closes_active_invite_workflow(cx: &mut TestAppContext) {
    let mut state = restricted_room(None);
    state.invite_workflow.query.room_id = Some(ROOM.into());
    let store = store_with_tag(state, "release-hook", cx);
    let mut host = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| RoomInfoPanel::new(store.clone(), ROOM.into(), window, cx));
        let swappable = cx.new(|_| Swappable(Some(view)));
        host = Some(swappable.clone());
        Root::new(swappable, window, cx)
    });
    settle(vcx);
    store.update(vcx, |store, _| store.clear_dispatched_commands());

    // Dropping the standalone RoomInfoPanel triggers its on_release hook and closes the invite workflow.
    host.unwrap().update(vcx, |swappable, cx| {
        swappable.0 = None;
        cx.notify();
    });
    settle(vcx);

    let cmds = store.read_with(vcx, |store, _| store.dispatched_commands().to_vec());
    assert!(
        cmds.contains(&koushi_gpui_client::store::DispatchedCommand::CloseInviteWorkflow),
        "dropping RoomInfoPanel without returning must dispatch CloseInviteWorkflow: {cmds:?}"
    );
}
