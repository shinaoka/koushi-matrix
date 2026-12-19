use super::super::test_support::{file_store_actor, make_key_id};
use super::*;
use tempfile::tempdir;

#[test]
fn scheduled_sends_are_encrypted_and_reject_corruption() {
    let data_dir = tempdir().expect("tempdir");
    let cred_dir = tempdir().expect("tempdir");
    let key_id = make_key_id();
    let actor = file_store_actor(&data_dir, &cred_dir);
    let plaintext = "secret scheduled body";
    let mut scheduled_sends = ScheduledSendStore {
        capability: koushi_state::ScheduledSendCapability::LocalFallback,
        ..ScheduledSendStore::default()
    };
    scheduled_sends.insert(koushi_state::ScheduledSendItem {
        scheduled_id: "sched-1".to_owned(),
        room_id: "!room:test.example.com".to_owned(),
        thread_root_event_id: None,
        body: plaintext.to_owned(),
        document: None,
        send_at_ms: 1_900_000_000_000,
        handle: koushi_state::ScheduledSendHandle::Local,
        is_dispatching: false,
    });

    actor
        .save_scheduled_sends(&key_id, &scheduled_sends)
        .expect("save encrypted scheduled sends");

    let path = actor.account_scheduled_sends_file(&key_id);
    let bytes = std::fs::read(&path).expect("read encrypted scheduled sends");
    assert!(
        !bytes
            .windows(plaintext.len())
            .any(|window| window == plaintext.as_bytes())
    );

    let loaded = actor
        .load_scheduled_sends(&key_id)
        .expect("load encrypted scheduled sends");
    assert_eq!(
        loaded.items.get("sched-1").map(|item| item.body.as_str()),
        Some(plaintext)
    );
    assert_eq!(
        loaded.capability,
        koushi_state::ScheduledSendCapability::LocalFallback
    );

    let mut corrupted = bytes;
    let last = corrupted
        .last_mut()
        .expect("non-empty encrypted scheduled sends");
    *last ^= 0x01;
    std::fs::write(&path, corrupted).expect("write corrupted scheduled sends");
    assert!(matches!(
        actor.load_scheduled_sends(&key_id),
        Err(CoreFailure::StoreUnavailable)
    ));
}

#[test]
fn loading_scheduled_sends_does_not_create_missing_credentials() {
    let data_dir = tempdir().expect("tempdir");
    let cred_dir = tempdir().expect("tempdir");
    let key_id = make_key_id();
    let actor = file_store_actor(&data_dir, &cred_dir);
    let path = actor.account_scheduled_sends_file(&key_id);
    std::fs::create_dir_all(path.parent().expect("scheduled sends parent")).expect("create parent");
    std::fs::write(&path, SCHEDULED_SENDS_FILE_MAGIC).expect("write scheduled placeholder");

    assert!(matches!(
        actor.load_scheduled_sends(&key_id),
        Err(CoreFailure::LocalEncryptionUnavailable)
    ));
    let missing = actor.credential_backend().load(&key_id).unwrap_err();
    assert!(koushi_key::is_missing_credential_error(&missing));
}

#[test]
fn empty_scheduled_sends_remove_persisted_file() {
    let data_dir = tempdir().expect("tempdir");
    let cred_dir = tempdir().expect("tempdir");
    let key_id = make_key_id();
    let actor = file_store_actor(&data_dir, &cred_dir);
    let mut scheduled_sends = ScheduledSendStore {
        capability: koushi_state::ScheduledSendCapability::LocalFallback,
        ..ScheduledSendStore::default()
    };
    scheduled_sends.insert(koushi_state::ScheduledSendItem {
        scheduled_id: "sched-1".to_owned(),
        room_id: "!room:test.example.com".to_owned(),
        thread_root_event_id: None,
        body: "scheduled body".to_owned(),
        document: None,
        send_at_ms: 1_900_000_000_000,
        handle: koushi_state::ScheduledSendHandle::Local,
        is_dispatching: false,
    });

    actor
        .save_scheduled_sends(&key_id, &scheduled_sends)
        .expect("save non-empty scheduled sends");
    let path = actor.account_scheduled_sends_file(&key_id);
    assert!(path.exists());

    actor
        .save_scheduled_sends(&key_id, &ScheduledSendStore::default())
        .expect("save empty scheduled sends");
    assert!(!path.exists());
    assert!(
        actor
            .load_scheduled_sends(&key_id)
            .expect("load removed scheduled sends")
            .items
            .is_empty()
    );
}

#[test]
fn dispatch_in_flight_flag_is_transient_and_never_restored() {
    let data_dir = tempdir().expect("tempdir");
    let cred_dir = tempdir().expect("tempdir");
    let key_id = make_key_id();
    let actor = file_store_actor(&data_dir, &cred_dir);
    let mut scheduled_sends = ScheduledSendStore {
        capability: koushi_state::ScheduledSendCapability::LocalFallback,
        ..ScheduledSendStore::default()
    };
    scheduled_sends.insert(koushi_state::ScheduledSendItem {
        scheduled_id: "sched-dispatching".to_owned(),
        room_id: "!room:test.example.com".to_owned(),
        thread_root_event_id: None,
        body: "in flight".to_owned(),
        document: None,
        send_at_ms: 1_900_000_000_000,
        handle: koushi_state::ScheduledSendHandle::Local,
        is_dispatching: true,
    });

    actor
        .save_scheduled_sends(&key_id, &scheduled_sends)
        .expect("save dispatching scheduled send");
    let loaded = actor
        .load_scheduled_sends(&key_id)
        .expect("load dispatching scheduled send");
    let item = loaded
        .items
        .get("sched-dispatching")
        .expect("dispatching item must load");
    assert!(
        !item.is_dispatching,
        "a restart must not restore a transient in-flight flag"
    );
}

#[test]
fn scheduled_sends_round_trip_mention_document_and_legacy_items_without_document() {
    let data_dir = tempdir().expect("tempdir");
    let cred_dir = tempdir().expect("tempdir");
    let key_id = make_key_id();
    let actor = file_store_actor(&data_dir, &cred_dir);
    let mention_doc = koushi_state::ComposerDocument::new(vec![
        koushi_state::ComposerInline::Text {
            text: "Ping ".to_owned(),
        },
        koushi_state::ComposerInline::Mention {
            target: koushi_state::MentionTarget::User {
                user_id: "@member1:example.invalid".to_owned(),
                display_label: "Member One".to_owned(),
            },
            display_label: "Member One".to_owned(),
        },
    ]);
    let mut scheduled_sends = ScheduledSendStore {
        capability: koushi_state::ScheduledSendCapability::LocalFallback,
        ..ScheduledSendStore::default()
    };
    scheduled_sends.insert(koushi_state::ScheduledSendItem {
        scheduled_id: "sched-mention".to_owned(),
        room_id: "!room:test.example.com".to_owned(),
        thread_root_event_id: None,
        body: mention_doc.plain_body(),
        document: Some(mention_doc.clone()),
        send_at_ms: 1_900_000_000_000,
        handle: koushi_state::ScheduledSendHandle::Local,
        is_dispatching: false,
    });

    actor
        .save_scheduled_sends(&key_id, &scheduled_sends)
        .expect("save mention scheduled send");
    let loaded = actor
        .load_scheduled_sends(&key_id)
        .expect("load mention scheduled send");
    let loaded_item = loaded
        .items
        .get("sched-mention")
        .expect("mention item must round-trip");
    assert_eq!(loaded_item.body, "Ping @Member One");
    assert_eq!(loaded_item.document, Some(mention_doc.clone()));
    assert_eq!(
        loaded_item.composer_document().mention_intent(),
        mention_doc.mention_intent()
    );

    // Encrypt a legacy v1 payload written by an older build with no
    // `document` field on ScheduledSendItem and verify it loads and
    // round-trips cleanly.
    let legacy_json = serde_json::json!({
        "capability": "localFallback",
        "items": {
            "sched-legacy": {
                "scheduled_id": "sched-legacy",
                "room_id": "!room:test.example.com",
                "body": "legacy scheduled body",
                "send_at_ms": 1_900_000_000_000_u64,
                "handle": { "kind": "local" }
            }
        }
    });
    let secret = actor
        .load_or_create_unlock_secret(&key_id)
        .expect("unlock secret");
    let key = secret.derive_scheduled_sends_key();
    let legacy_payload = koushi_store::encrypt_envelope(
        SCHEDULED_SENDS_FILE_MAGIC,
        key.as_bytes(),
        &serde_json::to_vec(&legacy_json).expect("legacy json bytes"),
        usize::MAX,
    )
    .expect("encrypt legacy payload");
    let path = actor.account_scheduled_sends_file(&key_id);
    std::fs::write(&path, legacy_payload).expect("write legacy scheduled sends");

    let loaded_legacy = actor
        .load_scheduled_sends(&key_id)
        .expect("load legacy scheduled sends");
    let legacy_item = loaded_legacy
        .items
        .get("sched-legacy")
        .expect("legacy item must load");
    assert_eq!(legacy_item.body, "legacy scheduled body");
    assert_eq!(legacy_item.document, None);
    assert_eq!(
        legacy_item.composer_document(),
        koushi_state::ComposerDocument::from_plain_text("legacy scheduled body")
    );

    actor
        .save_scheduled_sends(&key_id, &loaded_legacy)
        .expect("re-save legacy scheduled sends");
    let round_tripped = actor
        .load_scheduled_sends(&key_id)
        .expect("reload re-saved legacy scheduled sends");
    assert_eq!(round_tripped, loaded_legacy);
}
