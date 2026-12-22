//! Signing in without the recovery key: the account gets a new identity and a
//! new key from this device. Needs the sandbox; see `features.rs`. Keys and
//! passwords only live in variables: no assertion message prints one.

mod common;

use std::time::Duration;

use common::{Client, Login, Secret, TempDir, fresh_viewer};
use koushi_gpui_bridge::{
    protocol::{CoreCommand, CreateRoomOptions, RoomCommand},
    state::{
        AppState, ComposerDocument, IdentityResetAuthType, IdentityResetState,
        KeptRecoveryKeyState, RoomKeyImportState, SecureBackupGateState, SecureBackupSetupIntent,
        SecureBackupSetupState, SessionState, TrustOperationFailureKind, VerificationAccountKind,
    },
};

/// Signs in on a device that cannot prove itself yet and returns how many
/// message keys the server's backup holds.
fn sign_in_to_gate(client: &mut Client, login: &Login) -> Option<u64> {
    client
        .bridge
        .login(
            login.homeserver.clone(),
            login.username.clone(),
            login.password.clone(),
            None,
        )
        .unwrap();
    let state = client.until("existing identity gate", |_, state| at_gate(state));
    let SessionState::AwaitingVerification { gate, .. } = state.session else {
        unreachable!()
    };
    gate.backed_up_keys
}

fn at_gate(state: &AppState) -> bool {
    matches!(&state.session, SessionState::AwaitingVerification { gate, .. }
        if gate.account_kind == VerificationAccountKind::ExistingIdentity)
}

/// Asks for the reset and returns the flow that waits for the password.
fn ask_for_reset(client: &mut Client) -> u64 {
    client.bridge.reset_identity();
    let state = client.until("the server asks for approval", |_, state| {
        matches!(
            state.e2ee_trust.identity_reset,
            IdentityResetState::AwaitingAuth { .. }
        )
    });
    match state.e2ee_trust.identity_reset {
        IdentityResetState::AwaitingAuth {
            request_id,
            auth_type: IdentityResetAuthType::Uiaa,
            approval_url: None,
        } => request_id,
        other => panic!("unexpected approval {other:?}"),
    }
}

const ROOM: &str = "Before the reset";
const MESSAGE: &str = "Written before the reset";

/// Sends one message in a new encrypted room, so the backup holds a key.
fn write_something(client: &mut Client) {
    let name = ROOM;
    client.bridge.send(|request_id| {
        CoreCommand::Room(RoomCommand::CreateRoom {
            request_id,
            options: CreateRoomOptions {
                name: name.to_owned(),
                topic: None,
                alias_localpart: None,
                encrypted: true,
                invited_only: true,
                visibility: Default::default(),
                parent_space: None,
                access_policy: None,
                history: None,
            },
        })
    });
    let state = client.until("room listed", |_, s| {
        s.rooms.iter().any(|r| r.display_label == name)
    });
    let key = client.open(&state, name);
    client.until("room loaded", |c, _| c.views[&key].model.loaded);
    let text = MESSAGE;
    client
        .bridge
        .send_message(key.clone(), ComposerDocument::from_plain_text(text), None);
    client.until("sent", |c, _| c.sent(&key, text).is_some());
}

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn a_reset_that_is_not_approved_changes_nothing() {
    let login = fresh_viewer("reset-no");
    let (dir_a, dir_b) = (TempDir::new("reset-no-a"), TempDir::new("reset-no-b"));
    let mut first = Client::start(&dir_a.0);
    let (_, recovery_key) = first.sign_in_new(&login);

    let mut second = Client::start(&dir_b.0);
    sign_in_to_gate(&mut second, &login);

    let reset = ask_for_reset(&mut second);
    second
        .bridge
        .approve_identity_reset(reset, Some("not the password".to_owned()));
    second.until("a wrong password is refused", |_, state| {
        at_gate(state)
            && state.e2ee_trust.identity_reset
                == IdentityResetState::Failed {
                    request_id: reset,
                    kind: TrustOperationFailureKind::Forbidden,
                }
    });

    let reset = ask_for_reset(&mut second);
    second.bridge.cancel_identity_reset(reset);
    second.until("cancelled", |_, state| {
        at_gate(state)
            && state.e2ee_trust.identity_reset
                == IdentityResetState::Failed {
                    request_id: reset,
                    kind: TrustOperationFailureKind::Cancelled,
                }
    });

    second.bridge.recover(recovery_key.0.clone());
    second.until("the old key still works", |_, state| {
        matches!(state.session, SessionState::Ready(_)) && state.conversation_access().send_admitted
    });
}

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn a_reset_ends_with_a_new_recovery_key_that_works() {
    let login = fresh_viewer("reset");
    let (dir_a, dir_b, dir_c) = (
        TempDir::new("reset-a"),
        TempDir::new("reset-b"),
        TempDir::new("reset-c"),
    );
    let mut first = Client::start(&dir_a.0);
    first.sign_in_new(&login);
    write_something(&mut first);

    // The backup is filled in the background after sending.
    let mut held = None;
    let mut second = Client::start(&dir_b.0);
    for _ in 0..5 {
        held = sign_in_to_gate(&mut second, &login);
        if held.is_some_and(|keys| keys > 0) {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
        second.bridge.logout();
        second.until("signed out", |_, s| s.session == SessionState::SignedOut);
    }
    assert!(held.is_some_and(|keys| keys > 0), "backup count {held:?}");

    let reset = ask_for_reset(&mut second);
    second
        .bridge
        .approve_identity_reset(reset, Some(login.password.clone()));
    let state = second.until("this device is trusted and owes a key", |_, state| {
        matches!(state.session, SessionState::Ready(_))
            && state.e2ee_trust.identity_reset == IdentityResetState::Idle
            && !matches!(state.secure_backup_gate, SecureBackupGateState::Checking)
    });
    assert!(!state.conversation_access().send_admitted);
    let owed = state.secure_backup_gate.clone();
    let intent = |gate: &SecureBackupGateState| match gate {
        SecureBackupGateState::SetupRequired => SecureBackupSetupIntent::InitialSetup,
        SecureBackupGateState::ExplicitlyDisabledRequiresSetup => {
            SecureBackupSetupIntent::Reenable { confirmed: true }
        }
        other => panic!("no way to a new key from {other:?}"),
    };
    intent(&owed);

    // Stopping here does not lose the step.
    drop(second);
    let mut second = Client::start(&dir_b.0);
    second.bridge.restore_last_session();
    let state = second.until("the key is still owed after a restart", |_, state| {
        matches!(state.session, SessionState::Ready(_)) && state.secure_backup_gate == owed
    });

    second
        .bridge
        .create_recovery_key(intent(&state.secure_backup_gate), None);
    let mut new_key = None;
    let state = second.until("the new key", |_, state| {
        if let SecureBackupSetupState::RecoveryKeyReady { recovery_key, .. } =
            &state.e2ee_trust.key_management.secure_backup_setup
        {
            new_key = Some(Secret(recovery_key.expose_secret().to_owned()));
        }
        new_key.is_some()
    });
    let SecureBackupSetupState::RecoveryKeyReady { request_id, .. } =
        state.e2ee_trust.key_management.secure_backup_setup
    else {
        unreachable!()
    };
    second.bridge.confirm_new_recovery_key(request_id);
    second.until("rooms and sending", |_, state| {
        state.conversation_access().send_admitted && state.rooms.len() >= 4
    });

    // The device of the old identity has to prove itself again.
    first.until("the old device is no longer trusted", |_, state| {
        !matches!(state.session, SessionState::Ready(_))
    });

    let mut third = Client::start(&dir_c.0);
    third.sign_in_recovering(&login, &new_key.unwrap());
}

/// Resets the identity, makes the new key and returns it.
fn start_over(client: &mut Client, login: &Login) -> Secret {
    let reset = ask_for_reset(client);
    client
        .bridge
        .approve_identity_reset(reset, Some(login.password.clone()));
    let state = client.until("this device is trusted and owes a key", |_, state| {
        matches!(state.session, SessionState::Ready(_))
            && state.e2ee_trust.identity_reset == IdentityResetState::Idle
            && !matches!(state.secure_backup_gate, SecureBackupGateState::Checking)
    });
    let intent = if state.secure_backup_gate == SecureBackupGateState::SetupRequired {
        SecureBackupSetupIntent::InitialSetup
    } else {
        SecureBackupSetupIntent::Reenable { confirmed: true }
    };
    client.bridge.create_recovery_key(intent, None);
    let mut new_key = None;
    let state = client.until("the new key", |_, state| {
        if let SecureBackupSetupState::RecoveryKeyReady { recovery_key, .. } =
            &state.e2ee_trust.key_management.secure_backup_setup
        {
            new_key = Some(Secret(recovery_key.expose_secret().to_owned()));
        }
        new_key.is_some()
    });
    if let SecureBackupSetupState::RecoveryKeyReady { request_id, .. } =
        state.e2ee_trust.key_management.secure_backup_setup
    {
        client.bridge.confirm_new_recovery_key(request_id);
    }
    client.until("rooms and sending", |_, state| {
        state.conversation_access().send_admitted
    });
    new_key.unwrap()
}

/// The keys `client` holds, in the form Element Desktop hands them over.
fn exported_keys(client: &mut Client, dir: &TempDir) -> Vec<serde_json::Value> {
    let path = dir.0.join("exported-keys.txt");
    let phrase = "a synthetic export phrase";
    client
        .bridge
        .export_room_keys(path.clone(), phrase.to_owned());
    client.until("keys exported", |_, _| {
        std::fs::metadata(&path).is_ok_and(|file| file.len() > 0)
    });
    let file = std::fs::File::open(&path).unwrap();
    let keys = matrix_sdk_base::crypto::decrypt_room_key_export(file, phrase).unwrap();
    std::fs::remove_file(path).unwrap();
    keys.iter()
        .map(|key| serde_json::to_value(key).unwrap())
        .collect()
}

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn keys_taken_from_another_app_survive_the_reset() {
    let login = fresh_viewer("reset-keep");
    let (dir_a, dir_b, dir_c) = (
        TempDir::new("reset-keep-a"),
        TempDir::new("reset-keep-b"),
        TempDir::new("reset-keep-c"),
    );
    let mut other_app = Client::start(&dir_a.0);
    other_app.sign_in_new(&login);
    write_something(&mut other_app);
    let keys = exported_keys(&mut other_app, &dir_a);
    let count = keys.len() as u64;
    assert!(count > 0);
    // From here on nobody but the server and the export has the keys.
    drop(other_app);

    let mut second = Client::start(&dir_b.0);
    sign_in_to_gate(&mut second, &login);
    let mut handed = second.bridge.import_exported_keys(keys);
    let mut staged = None;
    second.until("keys handed over", |_, _| {
        staged = handed.try_recv().unwrap();
        staged.is_some()
    });
    let staged = staged.unwrap().expect("the gate takes the keys");
    let state = second.until("keys stored", |_, state| {
        matches!(
            state.e2ee_trust.key_management.room_key_import,
            RoomKeyImportState::Imported { request_id, .. }
                if request_id == staged.request.sequence
        )
    });
    assert!(at_gate(&state), "the keys alone do not verify this device");
    assert!(matches!(
        state.e2ee_trust.key_management.room_key_import,
        RoomKeyImportState::Imported { total_count, .. } if total_count == count
    ));

    let new_key = start_over(&mut second, &login);

    // The new backup is filled in the background.
    let mut readable = false;
    for _ in 0..6 {
        let mut third = Client::start(&dir_c.0);
        let state = third.sign_in_recovering(&login, &new_key);
        let key = third.open(&state, ROOM);
        readable = third
            .try_until("the old message", Duration::from_secs(8), |client, _| {
                client.by_body(&key, MESSAGE).is_some()
            })
            .is_some();
        if readable {
            break;
        }
        third.bridge.logout();
        third.until("signed out", |_, s| s.session == SessionState::SignedOut);
    }
    assert!(readable, "the old message on a third device");
}

fn kept(state: &AppState) -> KeptRecoveryKeyState {
    state.e2ee_trust.key_management.kept_recovery_key
}

fn sign_out(client: &mut Client) {
    client.bridge.logout();
    client.until("signed out", |_, s| s.session == SessionState::SignedOut);
}

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn a_kept_key_signs_in_again_until_it_is_removed() {
    use koushi_gpui_bridge::protocol::command::KeptRecoveryKeyOperation as Kept;

    let login = fresh_viewer("kept-key");
    let dir = TempDir::new("kept-key");
    let mut client = Client::start(&dir.0);
    let (state, key) = client.sign_in_new(&login);
    // Nobody asked, so nothing was kept and nothing was looked at.
    assert_eq!(kept(&state), KeptRecoveryKeyState::Unknown);
    sign_out(&mut client);

    // A wrong key is not kept.
    sign_in_to_gate(&mut client, &login);
    client.expect_failures = true;
    client.bridge.recover_and_keep("not the key".to_owned());
    client.until("wrong key refused", |client, state| {
        !client.failures.is_empty() && at_gate(state)
    });
    client.expect_failures = false;
    client.bridge.kept_recovery_key(Kept::Inspect);
    client.until("nothing kept", |_, state| {
        kept(state) == KeptRecoveryKeyState::NotKept
    });

    client.bridge.recover_and_keep(key.0.clone());
    client.until("signed in and kept", |_, state| {
        matches!(state.session, SessionState::Ready(_)) && kept(state) == KeptRecoveryKeyState::Kept
    });
    sign_out(&mut client);

    // It outlives the sign-out, and the key itself is never in the state.
    sign_in_to_gate(&mut client, &login);
    client.bridge.kept_recovery_key(Kept::Inspect);
    let state = client.until("still kept", |_, state| {
        kept(state) == KeptRecoveryKeyState::Kept
    });
    assert!(!serde_json::to_string(&state).unwrap().contains(&key.0));
    client.bridge.kept_recovery_key(Kept::RecoverWithKept);
    client.until("signed in with the kept key", |_, state| {
        matches!(state.session, SessionState::Ready(_))
    });

    use koushi_gpui_bridge::protocol::command::RecoveryKeyQuestionStep as Question;
    // Recorded without a failure, which would end the test; nothing is due.
    client.bridge.recovery_key_question(Question::Check);
    client.bridge.recovery_key_question(Question::Answered);
    client.bridge.kept_recovery_key(Kept::Forget);
    client.until("removed", |_, state| {
        kept(state) == KeptRecoveryKeyState::NotKept
    });
    sign_out(&mut client);
    sign_in_to_gate(&mut client, &login);
    client.expect_failures = true;
    client.failures.clear();
    client.bridge.kept_recovery_key(Kept::RecoverWithKept);
    client.until("nothing to sign in with", |client, state| {
        !client.failures.is_empty() && at_gate(state)
    });

    // As the sign-out dialog does it: the key is gone although the sign-out
    // follows at once.
    client.bridge.recover_and_keep(key.0.clone());
    client.until("kept again", |_, state| {
        matches!(state.session, SessionState::Ready(_)) && kept(state) == KeptRecoveryKeyState::Kept
    });
    client.bridge.kept_recovery_key(Kept::Forget);
    sign_out(&mut client);
    sign_in_to_gate(&mut client, &login);
    client.bridge.kept_recovery_key(Kept::Inspect);
    client.until("forgotten before the sign-out", |_, state| {
        kept(state) == KeptRecoveryKeyState::NotKept
    });
}
