use super::{CoreFailure, StoreActor};
use koushi_key::LocalUnlockSecret;
use koushi_protocol::SessionKeyId;
use koushi_state::RoomPreferencesState;
use std::path::PathBuf;

const ROOM_PREFERENCES_FILE_MAGIC: &[u8] = b"KOUSHI-ROOM-PREFERENCES-V1\0";

impl StoreActor {
    pub fn load_room_preferences(
        &self,
        key_id: &SessionKeyId,
    ) -> Result<RoomPreferencesState, CoreFailure> {
        let path = self.account_room_preferences_file(key_id);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(RoomPreferencesState::default());
            }
            Err(_) => return Err(CoreFailure::StoreUnavailable),
        };
        decrypt_room_preferences_payload(&self.load_unlock_secret(key_id)?, &bytes)
    }

    pub fn save_room_preferences(
        &self,
        key_id: &SessionKeyId,
        preferences: &RoomPreferencesState,
    ) -> Result<(), CoreFailure> {
        let path = self.account_room_preferences_file(key_id);
        if preferences == &RoomPreferencesState::default() {
            match std::fs::remove_file(&path) {
                Ok(()) => return Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(_) => return Err(CoreFailure::StoreUnavailable),
            }
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|_| CoreFailure::StoreUnavailable)?;
        }
        let payload = encrypt_room_preferences_payload(
            &self.load_or_create_unlock_secret(key_id)?,
            preferences,
        )?;
        std::fs::write(path, payload).map_err(|_| CoreFailure::StoreUnavailable)
    }

    fn account_room_preferences_file(&self, key_id: &SessionKeyId) -> PathBuf {
        self.account_root_dir(key_id)
            .join("room-preferences")
            .join("preferences.v1.enc")
    }
}

fn encrypt_room_preferences_payload(
    secret: &LocalUnlockSecret,
    preferences: &RoomPreferencesState,
) -> Result<Vec<u8>, CoreFailure> {
    let plaintext = serde_json::to_vec(preferences).map_err(|_| CoreFailure::StoreUnavailable)?;
    let key = secret.derive_room_preferences_key();
    koushi_store::encrypt_envelope(
        ROOM_PREFERENCES_FILE_MAGIC,
        key.as_bytes(),
        &plaintext,
        usize::MAX,
    )
    .map_err(|_| CoreFailure::StoreUnavailable)
}

fn decrypt_room_preferences_payload(
    secret: &LocalUnlockSecret,
    payload: &[u8],
) -> Result<RoomPreferencesState, CoreFailure> {
    let key = secret.derive_room_preferences_key();
    let plaintext = koushi_store::decrypt_envelope(
        ROOM_PREFERENCES_FILE_MAGIC,
        key.as_bytes(),
        payload,
        usize::MAX,
    )
    .map_err(|_| CoreFailure::StoreUnavailable)?;
    serde_json::from_slice(&plaintext).map_err(|_| CoreFailure::StoreUnavailable)
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{file_store_actor, make_key_id};
    use super::*;
    use koushi_state::{RoomNotificationMode, RoomPreference, RoomPreferencesState};
    use tempfile::tempdir;

    /// Shape of the released beta.6 / 0.42.6 `RoomPreference`: only the two
    /// pre-#2780 fields and no `deny_unknown_fields`, so unknown fields are
    /// ignored.
    #[derive(Debug, serde::Deserialize)]
    struct Beta6RoomPreferences {
        #[serde(default)]
        rooms: std::collections::BTreeMap<String, Beta6RoomPreference>,
    }

    #[derive(Debug, serde::Deserialize)]
    struct Beta6RoomPreference {
        #[serde(default)]
        url_previews_enabled_override: Option<bool>,
        #[serde(default)]
        notification_mode: Option<RoomNotificationMode>,
    }

    #[test]
    fn beta6_reads_new_preferences_ignoring_local_indexing_and_keeping_other_fields() {
        let indexed_room = "!indexed:test.example.com";
        let plain_room = "!plain:test.example.com";
        let preferences = RoomPreferencesState {
            rooms: std::collections::BTreeMap::from([
                (
                    indexed_room.to_owned(),
                    RoomPreference {
                        local_indexing: Some(koushi_state::LocalIndexingOverride::Disable),
                        url_previews_enabled_override: Some(false),
                        notification_mode: Some(RoomNotificationMode::Mentions),
                    },
                ),
                (
                    plain_room.to_owned(),
                    RoomPreference {
                        url_previews_enabled_override: Some(true),
                        notification_mode: Some(RoomNotificationMode::Mute),
                        ..RoomPreference::default()
                    },
                ),
            ])
            .into(),
        };

        let json = serde_json::to_vec(&preferences).expect("serialize new room preferences");
        let value: serde_json::Value = serde_json::from_slice(&json).expect("valid JSON");
        assert_eq!(
            value["rooms"][indexed_room]["local_indexing"],
            serde_json::json!("disable")
        );

        let beta6: Beta6RoomPreferences =
            serde_json::from_slice(&json).expect("beta.6 reads preferences with local_indexing");
        let indexed = beta6.rooms.get(indexed_room).expect("indexed room kept");
        assert_eq!(indexed.url_previews_enabled_override, Some(false));
        assert_eq!(
            indexed.notification_mode,
            Some(RoomNotificationMode::Mentions)
        );
        let plain = beta6.rooms.get(plain_room).expect("plain room kept");
        assert_eq!(plain.url_previews_enabled_override, Some(true));
        assert_eq!(plain.notification_mode, Some(RoomNotificationMode::Mute));
    }

    #[test]
    fn room_preferences_are_encrypted_and_reject_corruption() {
        let data_dir = tempdir().expect("tempdir");
        let cred_dir = tempdir().expect("tempdir");
        let key_id = make_key_id();
        let actor = file_store_actor(&data_dir, &cred_dir);
        let room_id = "!room:test.example.com";
        let preferences = RoomPreferencesState {
            rooms: std::collections::BTreeMap::from([(
                room_id.to_owned(),
                RoomPreference {
                    url_previews_enabled_override: Some(false),
                    ..RoomPreference::default()
                },
            )])
            .into(),
        };

        actor
            .save_room_preferences(&key_id, &preferences)
            .expect("save encrypted room preferences");

        let path = actor.account_room_preferences_file(&key_id);
        let bytes = std::fs::read(&path).expect("read encrypted room preferences");
        assert!(
            !bytes
                .windows(room_id.len())
                .any(|window| window == room_id.as_bytes())
        );

        let loaded = actor
            .load_room_preferences(&key_id)
            .expect("load encrypted room preferences");
        assert_eq!(loaded, preferences);

        let mut corrupted = bytes;
        let last = corrupted
            .last_mut()
            .expect("non-empty encrypted room preferences");
        *last ^= 0x01;
        std::fs::write(&path, corrupted).expect("write corrupted room preferences");
        assert!(matches!(
            actor.load_room_preferences(&key_id),
            Err(CoreFailure::StoreUnavailable)
        ));
    }

    /// Restore, re-login on a saved device and soft-logout reauthentication all
    /// build their client from this configuration. Its live worker runs before
    /// any policy arrives, so it must start held whenever a room may be excluded
    /// or that cannot be known (#2780).
    #[test]
    fn an_existing_store_starts_held_unless_no_room_can_be_excluded() {
        let data_dir = tempdir().expect("tempdir");
        let cred_dir = tempdir().expect("tempdir");
        let key_id = make_key_id();
        let actor = file_store_actor(&data_dir, &cred_dir);
        let created = actor.account_store_config(&key_id).expect("account store");
        // The crypto database is what makes the account an existing one.
        let store_root = created.store_config.path();
        std::fs::create_dir_all(store_root).expect("store root");
        std::fs::write(store_root.join("matrix-sdk-crypto.sqlite3"), []).expect("crypto store");
        let held = || {
            actor
                .existing_account_store_config(&key_id)
                .expect("existing store")
                .store_config
                .holds_search_indexing()
        };
        assert!(!held(), "no stored choice");

        let save = |local_indexing, url_previews_enabled_override| {
            let preference = RoomPreference {
                local_indexing,
                url_previews_enabled_override,
                ..RoomPreference::default()
            };
            let rooms = [("!room:test.example.com".to_owned(), preference)].into();
            actor
                .save_room_preferences(&key_id, &RoomPreferencesState { rooms })
                .expect("save room preferences");
        };
        save(None, Some(false));
        assert!(!held(), "an unrelated preference excludes nothing");
        save(
            Some(koushi_state::LocalIndexingOverride::Disable),
            Some(false),
        );
        assert!(held());

        let path = actor.account_room_preferences_file(&key_id);
        std::fs::write(path, b"damaged").expect("damage the preferences");
        assert!(held(), "unreadable preferences are not an empty policy");
    }
}
