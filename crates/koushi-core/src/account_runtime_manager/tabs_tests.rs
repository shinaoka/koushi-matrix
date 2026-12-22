use super::tabs::{account_tabs_snapshot_from_states, aggregate_account_badge_count};
use super::*;

#[test]
fn account_badges_aggregate_saturating_across_tabs() {
    assert_eq!(aggregate_account_badge_count([2, 4, 0]), 6);
    assert_eq!(aggregate_account_badge_count([u64::MAX, 1]), u64::MAX);
}

fn attention_room(room_id: &str, is_dm: bool, unread_count: u64) -> koushi_state::RoomSummary {
    koushi_state::RoomSummary {
        display_name_placeholder: None,
        display_label_placeholder: None,
        room_id: room_id.to_owned(),
        display_name: "Room".to_owned(),
        display_label: "Room".to_owned(),
        original_display_label: "Room".to_owned(),
        avatar: None,
        is_dm,
        dm_user_ids: Vec::new(),
        tags: koushi_state::RoomTags::default(),
        unread_count,
        notification_count: 0,
        highlight_count: 0,
        thread_unread_count: 0,
        thread_highlight_count: 0,
        marked_unread: false,
        recency_stamp: None,
        conversation_activity: None,
        latest_event: None,
        parent_space_ids: Vec::new(),
        dm_space_ids: Vec::new(),
        is_encrypted: false,
        joined_members: 0,
    }
}

fn pending_invite(room_id: &str) -> koushi_state::InvitePreview {
    koushi_state::InvitePreview {
        room_id: room_id.to_owned(),
        display_name: "Invited".to_owned(),
        display_name_placeholder: None,
        avatar: None,
        topic: None,
        inviter_display_name: None,
        inviter_user_id: None,
        is_dm: false,
        is_space: false,
    }
}

/// Only Ready tabs are badged, so a badge fixture must be Ready.
fn ready_app_state() -> koushi_state::AppState {
    koushi_state::AppState {
        session: koushi_state::SessionState::Ready(koushi_state::SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: "@tab:example.invalid".to_owned(),
            device_id: "TAB".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        ..koushi_state::AppState::default()
    }
}

#[test]
fn account_tab_snapshot_projects_the_per_account_policy_from_every_runtime() {
    let descriptor = |id: &str, user_id: &str| AccountTabDescriptor {
        id: AccountTabId::from_string(id.to_owned()),
        account_key: Some(AccountKey(user_id.to_owned())),
        homeserver: Some("https://example.invalid".to_owned()),
    };
    let mut alice = ready_app_state();
    alice.native_attention.summary.badge_count = 2;
    // Raw unread content with zero notification/highlight counters (#1219).
    alice
        .rooms
        .push(attention_room("!alice-dm:example.invalid", true, 1));
    let mut bob = ready_app_state();
    bob.native_attention.summary.badge_count = 4;
    bob.invites
        .push(pending_invite("!bob-invite:example.invalid"));
    bob.invites
        .push(pending_invite("!bob-invite-2:example.invalid"));

    let snapshot = account_tabs_snapshot_from_states(
        "account:@bob:example.invalid".to_owned(),
        [
            (
                descriptor("account:@alice:example.invalid", "@alice:example.invalid"),
                alice.clone(),
            ),
            (
                descriptor("account:@bob:example.invalid", "@bob:example.invalid"),
                bob.clone(),
            ),
        ],
    );

    assert_eq!(snapshot.selected_tab_id, "account:@bob:example.invalid");
    assert_eq!(snapshot.badge_count, 6);
    // The tab's red number is the same conversation count as Home; invites
    // retain a separate count even for a background account.
    assert_eq!(
        snapshot.tabs[0].unread_count,
        koushi_state::compose_sidebar_for_state(&alice)
            .account_home
            .unread_count
    );
    assert_eq!(snapshot.tabs[0].unread_count, 1);
    assert_eq!(
        snapshot.tabs[1].unread_count,
        koushi_state::compose_sidebar_for_state(&bob)
            .account_home
            .unread_count
    );
    assert_eq!(snapshot.tabs[1].unread_count, 0);
    assert_eq!(
        serde_json::to_value(&snapshot.tabs[1]).unwrap()["inviteCount"],
        2
    );
    // Background tab attention never leaks into the selected tab.
    assert_ne!(snapshot.tabs[0].unread_count, snapshot.tabs[1].unread_count);
}

#[test]
fn an_agent_account_tab_adds_nothing_to_the_badge_and_asks_to_be_hidden() {
    let descriptor = |id: &str, user_id: &str| AccountTabDescriptor {
        id: AccountTabId::from_string(id.to_owned()),
        account_key: Some(AccountKey(user_id.to_owned())),
        homeserver: Some("https://example.invalid".to_owned()),
    };
    let mut owner = ready_app_state();
    owner.native_attention.summary.badge_count = 2;
    // The agent account has unread conversations; its projection is silenced by
    // the reducer, so the badge it publishes is zero while its unread state stays.
    let mut agent = ready_app_state();
    agent
        .settings
        .values
        .agent_accounts
        .apply(&koushi_state::AgentAccountPatch {
            user_id: "@tab:example.invalid".to_owned(),
            role: Some(koushi_state::AgentAccountRole { hide_tab: true }),
        });
    agent
        .rooms
        .push(attention_room("!agent-room:example.invalid", true, 3));

    let snapshot = account_tabs_snapshot_from_states(
        "account:@owner:example.invalid".to_owned(),
        [
            (
                descriptor("account:@owner:example.invalid", "@owner:example.invalid"),
                owner,
            ),
            (
                descriptor("account:@agent:example.invalid", "@agent:example.invalid"),
                agent,
            ),
        ],
    );

    assert_eq!(snapshot.badge_count, 2);
    let owner_tab = serde_json::to_value(&snapshot.tabs[0]).unwrap();
    assert_eq!(owner_tab["showsCounts"], true);
    assert_eq!(owner_tab["hidden"], false);
    let agent_tab = serde_json::to_value(&snapshot.tabs[1]).unwrap();
    assert_eq!(agent_tab["showsCounts"], false);
    assert_eq!(agent_tab["hidden"], true);
    // Its unread state is still in the data.
    assert_eq!(agent_tab["unreadCount"], 3);

    // A hidden agent tab that needs the owner (here: locked) stays visible, so
    // its warning is not hidden with it.
    let mut locked = ready_app_state();
    locked
        .settings
        .values
        .agent_accounts
        .apply(&koushi_state::AgentAccountPatch {
            user_id: "@tab:example.invalid".to_owned(),
            role: Some(koushi_state::AgentAccountRole { hide_tab: true }),
        });
    let info = match &locked.session {
        koushi_state::SessionState::Ready(info) => info.clone(),
        other => panic!("ready_app_state is not Ready: {other:?}"),
    };
    locked.session = koushi_state::SessionState::Locked(info);
    let snapshot = account_tabs_snapshot_from_states(
        "account:@owner:example.invalid".to_owned(),
        [(
            descriptor("account:@locked:example.invalid", "@locked:example.invalid"),
            locked,
        )],
    );
    let locked_tab = serde_json::to_value(&snapshot.tabs[0]).unwrap();
    assert_eq!(locked_tab["status"], "error");
    assert_eq!(locked_tab["hidden"], false);
    assert_eq!(locked_tab["showsCounts"], false);
}

#[test]
fn account_tab_snapshot_carries_the_own_avatar_before_its_thumbnail_is_ready() {
    use koushi_state::{AvatarImage, AvatarThumbnailState};

    let descriptor = |id: &str, user_id: &str| AccountTabDescriptor {
        id: AccountTabId::from_string(id.to_owned()),
        account_key: Some(AccountKey(user_id.to_owned())),
        homeserver: Some("https://example.invalid".to_owned()),
    };
    let mxc = |name: &str| format!("mxc://example.invalid/{name}");
    // A background tab has no timeline to demand a thumbnail through, so the tab
    // strip needs the resource itself, not only the fetched result (#2059).
    let mut background = ready_app_state();
    background.profile.own.avatar = Some(AvatarImage {
        mxc_uri: mxc("background"),
        thumbnail: AvatarThumbnailState::NotRequested,
    });
    let mut selected = ready_app_state();
    selected.profile.own.avatar = Some(AvatarImage {
        mxc_uri: mxc("selected"),
        thumbnail: AvatarThumbnailState::Ready {
            source_ref: "asset://localhost/selected.png".to_owned(),
            width: Some(64),
            height: Some(64),
            mime_type: Some("image/png".to_owned()),
        },
    });
    let without_avatar = ready_app_state();

    let snapshot = account_tabs_snapshot_from_states(
        "account:@selected:example.invalid".to_owned(),
        [
            (
                descriptor(
                    "account:@background:example.invalid",
                    "@background:example.invalid",
                ),
                background,
            ),
            (
                descriptor(
                    "account:@selected:example.invalid",
                    "@selected:example.invalid",
                ),
                selected,
            ),
            (
                descriptor("account:@plain:example.invalid", "@plain:example.invalid"),
                without_avatar,
            ),
        ],
    );

    let json: Vec<serde_json::Value> = snapshot
        .tabs
        .iter()
        .map(|tab| serde_json::to_value(tab).unwrap())
        .collect();
    assert_eq!(json[0]["avatarMxcUri"], mxc("background"));
    assert_eq!(json[0]["avatarSourceRef"], serde_json::Value::Null);
    assert_eq!(json[1]["avatarMxcUri"], mxc("selected"));
    assert_eq!(json[1]["avatarSourceRef"], "asset://localhost/selected.png");
    assert_eq!(json[2]["avatarMxcUri"], serde_json::Value::Null);
    assert_eq!(json[2]["avatarSourceRef"], serde_json::Value::Null);
}

#[test]
fn account_tab_snapshot_projects_device_id_and_display_name() {
    let descriptor = AccountTabDescriptor {
        id: AccountTabId::from_string("account:@agent:example.invalid".to_owned()),
        account_key: Some(AccountKey("@agent:example.invalid".to_owned())),
        homeserver: Some("https://example.invalid".to_owned()),
    };
    let mut agent = ready_app_state();
    agent.current_session_status = koushi_state::CurrentSessionStatusState::Ready {
        request_id: 1,
        details: koushi_state::CurrentSessionStatusDetails::new(
            Some("swarm:host-a:agent".to_owned()),
            "TAB".to_owned(),
            koushi_state::SessionAuthenticationMethod::Password,
            koushi_state::CurrentSessionSyncState::Running,
            koushi_state::CurrentDeviceTrustState::Verified,
            true,
            koushi_state::OwnIdentityVerification::Verified,
            koushi_state::CurrentSessionBackupState::Ready,
            100,
        ),
    };

    let snapshot = account_tabs_snapshot_from_states(
        "account:@agent:example.invalid".to_owned(),
        [(descriptor, agent)],
    );
    let json = serde_json::to_value(&snapshot.tabs[0]).expect("serialize AccountTabSummary");
    assert_eq!(json["deviceId"], "TAB");
    assert_eq!(json["deviceDisplayName"], "swarm:host-a:agent");
}
