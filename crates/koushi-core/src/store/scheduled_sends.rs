use super::{CoreFailure, StoreActor};
use koushi_key::LocalUnlockSecret;
use koushi_protocol::SessionKeyId;
use koushi_state::ScheduledSendStore;
use std::path::PathBuf;

const SCHEDULED_SENDS_FILE_MAGIC: &[u8] = b"KOUSHI-SCHEDULED-SENDS-V1\0";

impl StoreActor {
    pub fn load_scheduled_sends(
        &self,
        key_id: &SessionKeyId,
    ) -> Result<ScheduledSendStore, CoreFailure> {
        let path = self.account_scheduled_sends_file(key_id);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ScheduledSendStore::default());
            }
            Err(_) => return Err(CoreFailure::StoreUnavailable),
        };
        decrypt_scheduled_sends_payload(&self.load_unlock_secret(key_id)?, &bytes)
    }

    pub fn save_scheduled_sends(
        &self,
        key_id: &SessionKeyId,
        scheduled_sends: &ScheduledSendStore,
    ) -> Result<(), CoreFailure> {
        let path = self.account_scheduled_sends_file(key_id);
        if scheduled_sends.items.is_empty() {
            match std::fs::remove_file(&path) {
                Ok(()) => return Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(_) => return Err(CoreFailure::StoreUnavailable),
            }
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|_| CoreFailure::StoreUnavailable)?;
        }
        let payload = encrypt_scheduled_sends_payload(
            &self.load_or_create_unlock_secret(key_id)?,
            scheduled_sends,
        )?;
        std::fs::write(path, payload).map_err(|_| CoreFailure::StoreUnavailable)
    }

    fn account_scheduled_sends_file(&self, key_id: &SessionKeyId) -> PathBuf {
        self.account_root_dir(key_id)
            .join("scheduled-sends")
            .join("scheduled.v1.enc")
    }
}

/// #2541: `is_dispatching` is transient runtime state; a persisted `true`
/// would leave a restarted item marked in flight and never dispatched again.
fn without_in_flight_flags(scheduled_sends: &ScheduledSendStore) -> ScheduledSendStore {
    let mut stored = scheduled_sends.clone();
    for item in stored.items.values_mut() {
        item.is_dispatching = false;
    }
    stored
}

fn encrypt_scheduled_sends_payload(
    secret: &LocalUnlockSecret,
    scheduled_sends: &ScheduledSendStore,
) -> Result<Vec<u8>, CoreFailure> {
    let stored = without_in_flight_flags(scheduled_sends);
    let plaintext = serde_json::to_vec(&stored).map_err(|_| CoreFailure::StoreUnavailable)?;
    let key = secret.derive_scheduled_sends_key();
    koushi_store::encrypt_envelope(
        SCHEDULED_SENDS_FILE_MAGIC,
        key.as_bytes(),
        &plaintext,
        usize::MAX,
    )
    .map_err(|_| CoreFailure::StoreUnavailable)
}

fn decrypt_scheduled_sends_payload(
    secret: &LocalUnlockSecret,
    payload: &[u8],
) -> Result<ScheduledSendStore, CoreFailure> {
    let key = secret.derive_scheduled_sends_key();
    let plaintext = koushi_store::decrypt_envelope(
        SCHEDULED_SENDS_FILE_MAGIC,
        key.as_bytes(),
        payload,
        usize::MAX,
    )
    .map_err(|_| CoreFailure::StoreUnavailable)?;
    let mut scheduled_sends: ScheduledSendStore =
        serde_json::from_slice(&plaintext).map_err(|_| CoreFailure::StoreUnavailable)?;
    for item in scheduled_sends.items.values_mut() {
        item.is_dispatching = false;
    }
    Ok(scheduled_sends)
}

#[cfg(test)]
mod tests;
