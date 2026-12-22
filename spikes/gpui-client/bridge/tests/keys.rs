//! Room key files and verification between two devices of one account,
//! headless. Needs the sandbox; see `features.rs`. Keys and passphrases only
//! live in variables: no assertion message prints one.

mod common;

use std::time::Duration;

use common::{Client, TempDir, fresh_viewer};
use koushi_gpui_bridge::{
    protocol::{AccountCommand, CoreCommand, CreateRoomOptions, RoomCommand},
    state::{
        ComposerDocument, RoomKeyExportState, RoomKeyImportState, SessionState,
        TrustOperationFailureKind, VerificationCancelReason, VerificationFlowState,
        VerificationInitiator,
    },
};

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn exported_room_keys_import_with_the_passphrase_and_not_without() {
    let login = fresh_viewer("keys");
    let (dir_a, dir_b, files) = (
        TempDir::new("keys-a"),
        TempDir::new("keys-b"),
        TempDir::new("keys-files"),
    );
    let mut first = Client::start(&dir_a.0);
    let (_, recovery_key) = first.sign_in_new(&login);
    let name = "Key file test room";
    first.bridge.send(|request_id| {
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
    let state = first.until("room listed", |_, s| {
        s.rooms.iter().any(|r| r.display_label == name)
    });
    let key = first.open(&state, name);
    first.until("room loaded", |c, _| c.views[&key].model.loaded);
    let text = "Readable after the import";
    first
        .bridge
        .send_message(key.clone(), ComposerDocument::from_plain_text(text), None);
    first.until("sent", |c, _| c.sent(&key, text).is_some());

    // Export with a passphrase into the test's own directory.
    let file = files.0.join("room-keys.txt");
    let passphrase = "correct horse battery staple".to_owned();
    first
        .bridge
        .export_room_keys(file.clone(), passphrase.clone());
    let state = first.until("export settled", |_, s| {
        !matches!(
            s.e2ee_trust.key_management.room_key_export,
            RoomKeyExportState::Idle | RoomKeyExportState::Exporting { .. }
        )
    });
    assert!(
        matches!(
            state.e2ee_trust.key_management.room_key_export,
            RoomKeyExportState::Exported { .. }
        ),
        "the export did not finish"
    );
    let written = std::fs::read_to_string(&file).expect("the export file exists");
    assert!(
        !written.contains(&passphrase),
        "the file holds the passphrase"
    );
    assert!(!written.contains(text), "the file holds a message in clear");

    // A second device of the same account.
    let mut second = Client::start(&dir_b.0);
    second.sign_in_recovering(&login, &recovery_key);

    // A wrong passphrase fails with a state and imports nothing.
    second.expect_failures = true;
    second
        .bridge
        .import_room_keys(file.clone(), "not the passphrase".to_owned());
    let state = second.until("wrong passphrase settled", |_, s| {
        !matches!(
            s.e2ee_trust.key_management.room_key_import,
            RoomKeyImportState::Idle | RoomKeyImportState::Importing { .. }
        )
    });
    assert!(
        matches!(
            state.e2ee_trust.key_management.room_key_import,
            RoomKeyImportState::Failed {
                kind: TrustOperationFailureKind::InvalidPassphrase,
                ..
            }
        ),
        "a wrong passphrase was not reported as one"
    );

    second.expect_failures = false;

    // The right one imports, and the message is readable there.
    let request = second.bridge.import_room_keys(file.clone(), passphrase);
    let state = second.until("import settled", |_, s| {
        matches!(
            s.e2ee_trust.key_management.room_key_import,
            RoomKeyImportState::Imported { request_id, .. }
                | RoomKeyImportState::Failed { request_id, .. }
                if request_id == request.sequence
        )
    });
    assert!(
        matches!(
            state.e2ee_trust.key_management.room_key_import,
            RoomKeyImportState::Imported { .. }
        ),
        "the import with the right passphrase failed"
    );
    let second_key = second.open(&state, name);
    let readable = second.try_until("message readable", Duration::from_secs(40), |c, _| {
        c.has(&second_key, text)
    });
    assert!(
        readable.is_some(),
        "the message is not readable after the import"
    );
    second.bridge.shutdown();
    first.bridge.shutdown();
}

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn declining_a_verification_request_ends_it_without_trust() {
    let login = fresh_viewer("decline");
    let (dir_a, dir_b) = (TempDir::new("decline-a"), TempDir::new("decline-b"));
    let mut first = Client::start(&dir_a.0);
    first.sign_in_new(&login);

    // The new device asks from its sign-in gate.
    let mut second = Client::start(&dir_b.0);
    second
        .bridge
        .login(
            login.homeserver.clone(),
            login.username.clone(),
            login.password.clone(),
            None,
        )
        .unwrap();
    second.until("gate", |_, s| {
        matches!(s.session, SessionState::AwaitingVerification { .. })
    });
    second.bridge.send(|request_id| {
        CoreCommand::Account(AccountCommand::StartOwnUserSas {
            request_id,
            flow_id: request_id.sequence,
        })
    });
    let state = first.until("incoming request", |_, s| {
        matches!(
            s.e2ee_trust.verification,
            VerificationFlowState::Requested {
                initiator: VerificationInitiator::Them,
                ..
            }
        )
    });
    let VerificationFlowState::Requested { request_id, .. } = state.e2ee_trust.verification else {
        unreachable!()
    };
    first.bridge.send(|id| {
        CoreCommand::Account(AccountCommand::CancelVerification {
            request_id: id,
            flow_id: request_id,
            reason: VerificationCancelReason::User,
        })
    });
    first.until("request no longer running", |_, s| {
        !s.e2ee_trust.verification.is_in_progress()
    });

    // The asking device is not let in.
    std::thread::sleep(Duration::from_secs(3));
    second.pump();
    assert!(
        !matches!(second.bridge.snapshot().session, SessionState::Ready(_)),
        "a declined request let the device in"
    );
    second.bridge.shutdown();
    first.bridge.shutdown();
}
