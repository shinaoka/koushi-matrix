//! The owner's per-account list of senders that may wake an agent (D8).

use koushi_state::{
    AgentAccountPatch, AgentAccountRole, AgentWakeSendersPatch, AppSettingsValues, SettingsPatch,
    SettingsPatchScope, SettingsValues,
};

const AGENT: &str = "@agent:example.invalid";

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

fn senders(list: Option<&[&str]>) -> SettingsPatch {
    SettingsPatch {
        scope: Some(SettingsPatchScope::App),
        agent_wake_senders: Some(AgentWakeSendersPatch {
            user_id: AGENT.to_owned(),
            senders: list.map(|list| list.iter().map(|id| (*id).to_owned()).collect()),
        }),
        ..SettingsPatch::default()
    }
}

#[test]
fn no_list_is_not_an_empty_list() {
    let mut values = SettingsValues::default();
    mark_agent(&mut values);
    assert_eq!(values.agent_accounts.wake_senders_for(AGENT), None);
    values.apply_patch(senders(Some(&[])));
    assert_eq!(values.agent_accounts.wake_senders_for(AGENT), Some(&[][..]));
    values.apply_patch(senders(None));
    assert_eq!(values.agent_accounts.wake_senders_for(AGENT), None);
}

#[test]
fn a_list_takes_the_canonical_form_of_the_global_one() {
    let mut values = SettingsValues::default();
    mark_agent(&mut values);
    values.apply_patch(senders(Some(&[" @a:x ", "@a:x", "", "  ", "@b:x"])));
    assert_eq!(
        values.agent_accounts.wake_senders_for(AGENT),
        Some(&["@a:x".to_owned(), "@b:x".to_owned()][..])
    );
}

#[test]
fn an_account_without_the_agent_role_takes_no_list() {
    let mut values = SettingsValues::default();
    values.apply_patch(senders(Some(&["@a:x"])));
    assert!(values.agent_accounts.wake_senders.is_empty());
}

#[test]
fn clearing_the_role_drops_the_list() {
    let mut values = SettingsValues::default();
    mark_agent(&mut values);
    values.apply_patch(senders(Some(&["@a:x"])));
    values.apply_patch(SettingsPatch {
        scope: Some(SettingsPatchScope::App),
        agent_account: Some(AgentAccountPatch {
            user_id: AGENT.to_owned(),
            role: None,
        }),
        ..SettingsPatch::default()
    });
    assert!(values.agent_accounts.wake_senders.is_empty());
}

#[test]
fn the_list_survives_the_app_projection() {
    let mut values = SettingsValues::default();
    mark_agent(&mut values);
    let mut app = values.app_settings();
    app.apply_patch(&senders(Some(&["@a:x"])));
    let mut restored = SettingsValues::default();
    restored.apply_app_settings(&app);
    assert_eq!(
        restored.agent_accounts.wake_senders_for(AGENT),
        Some(&["@a:x".to_owned()][..])
    );
}

#[test]
fn older_files_and_unknown_keys_load() {
    let older: AppSettingsValues = serde_json::from_str("{}").expect("older");
    assert!(older.agent_accounts.wake_senders.is_empty());
    let json = serde_json::to_value(&older).expect("json");
    assert!(json["agent_accounts"].get("wake_senders").is_none());
    let future: AppSettingsValues = serde_json::from_str(
        r#"{"agent_accounts":{"accounts":{},"wake_senders":{"@a:x":["@b:x"]},"later_key":1}}"#,
    )
    .expect("unknown keys are tolerated");
    assert_eq!(
        future.agent_accounts.wake_senders_for("@a:x"),
        Some(&["@b:x".to_owned()][..])
    );
}
