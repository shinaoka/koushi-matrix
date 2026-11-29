//! The owner's per-room wake policy for an agent account (#2133).

use koushi_state::{
    AgentAccountPatch, AgentAccountRole, AgentRoomWakePatch, AppSettingsValues, RoomWakePolicy,
    SettingsPatch, SettingsPatchScope, SettingsValues,
};

const AGENT: &str = "@agent:example.invalid";
const ROOM: &str = "!room:example.invalid";

fn mark_agent(values: &mut SettingsValues) {
    values.apply_patch(SettingsPatch {
        scope: Some(SettingsPatchScope::App),
        agent_account: Some(AgentAccountPatch {
            user_id: AGENT.to_owned(),
            role: Some(AgentAccountRole::default()),
        }),
        ..SettingsPatch::default()
    });
}

fn wake(policy: RoomWakePolicy) -> SettingsPatch {
    SettingsPatch {
        scope: Some(SettingsPatchScope::App),
        agent_room_wake: Some(AgentRoomWakePatch {
            user_id: AGENT.to_owned(),
            room_id: ROOM.to_owned(),
            policy,
        }),
        ..SettingsPatch::default()
    }
}

#[test]
fn an_unset_room_is_mentions() {
    let mut values = SettingsValues::default();
    mark_agent(&mut values);
    assert_eq!(
        values.agent_accounts.wake_policy_for(AGENT, ROOM),
        RoomWakePolicy::Mentions
    );
}

#[test]
fn a_patch_sets_none_and_all_and_the_default_leaves_no_entry() {
    let mut values = SettingsValues::default();
    mark_agent(&mut values);
    for policy in [RoomWakePolicy::None, RoomWakePolicy::All] {
        values.apply_patch(wake(policy));
        assert_eq!(values.agent_accounts.wake_policy_for(AGENT, ROOM), policy);
    }
    values.apply_patch(wake(RoomWakePolicy::Mentions));
    assert!(values.agent_accounts.room_wake.is_empty());
}

#[test]
fn the_policy_survives_the_app_projection() {
    let mut app = SettingsValues::default().app_settings();
    let mut values = SettingsValues::default();
    mark_agent(&mut values);
    app.agent_accounts = values.agent_accounts.clone();
    app.apply_patch(&wake(RoomWakePolicy::None));
    let mut restored = SettingsValues::default();
    restored.apply_app_settings(&app);
    assert_eq!(
        restored.agent_accounts.wake_policy_for(AGENT, ROOM),
        RoomWakePolicy::None
    );
}

#[test]
fn an_account_without_the_agent_role_takes_no_policy() {
    let mut values = SettingsValues::default();
    values.apply_patch(wake(RoomWakePolicy::None));
    assert!(values.agent_accounts.room_wake.is_empty());
}

#[test]
fn clearing_the_role_drops_the_overrides() {
    let mut values = SettingsValues::default();
    mark_agent(&mut values);
    values.apply_patch(wake(RoomWakePolicy::All));
    values.apply_patch(SettingsPatch {
        scope: Some(SettingsPatchScope::App),
        agent_account: Some(AgentAccountPatch {
            user_id: AGENT.to_owned(),
            role: None,
        }),
        ..SettingsPatch::default()
    });
    assert!(values.agent_accounts.room_wake.is_empty());
}

#[test]
fn older_settings_files_and_the_wire_form() {
    let older: AppSettingsValues = serde_json::from_str("{}").expect("older");
    assert!(older.agent_accounts.room_wake.is_empty());
    assert_eq!(
        serde_json::to_string(&RoomWakePolicy::Mentions).expect("json"),
        "\"mentions\""
    );
    // The default is not written, so an unchanged file stays byte-identical.
    let json = serde_json::to_value(&older.agent_accounts).expect("json");
    assert!(json.get("room_wake").is_none());
}
