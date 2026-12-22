//! How often this session's user was asked where the recovery key is, and
//! when the next question is due. Account-scoped, envelope-encrypted with its
//! own derived key, never sent anywhere.

use std::path::PathBuf;

use koushi_protocol::SessionKeyId;
use koushi_state::RecoveryKeyQuestions;
use serde::{Deserialize, Serialize};

use super::{CoreFailure, StoreActor};

const MAGIC: &[u8] = b"KOUSHI-RECOVERY-KEY-QUESTION-V1\0";

#[derive(Serialize, Deserialize)]
struct Record {
    device_id: String,
    questions: RecoveryKeyQuestions,
}

impl StoreActor {
    /// `None` before the first check of this session. An unreadable record
    /// counts as that: the questions then start again.
    pub fn load_recovery_key_questions(
        &self,
        key_id: &SessionKeyId,
    ) -> Option<RecoveryKeyQuestions> {
        let bytes = std::fs::read(self.recovery_key_question_file(key_id)).ok()?;
        let key = self
            .load_unlock_secret(key_id)
            .ok()?
            .derive_recovery_key_question_key();
        let plain =
            koushi_store::decrypt_envelope(MAGIC, key.as_bytes(), &bytes, usize::MAX).ok()?;
        let record: Record = serde_json::from_slice(&plain).ok()?;
        (record.device_id == key_id.device_id).then_some(record.questions)
    }

    pub fn save_recovery_key_questions(
        &self,
        key_id: &SessionKeyId,
        questions: RecoveryKeyQuestions,
    ) -> Result<(), CoreFailure> {
        let unavailable = |_| CoreFailure::StoreUnavailable;
        let path = self.recovery_key_question_file(key_id);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|_| CoreFailure::StoreUnavailable)?;
        }
        let plain = serde_json::to_vec(&Record {
            device_id: key_id.device_id.clone(),
            questions,
        })
        .map_err(|_| CoreFailure::StoreUnavailable)?;
        let key = self
            .load_or_create_unlock_secret(key_id)?
            .derive_recovery_key_question_key();
        let payload = koushi_store::encrypt_envelope(MAGIC, key.as_bytes(), &plain, usize::MAX)
            .map_err(|_| CoreFailure::StoreUnavailable)?;
        koushi_store::atomic_replace_file(&path, &payload, false).map_err(unavailable)
    }

    fn recovery_key_question_file(&self, key_id: &SessionKeyId) -> PathBuf {
        self.account_root_dir(key_id)
            .join("recovery-key-question")
            .join("question.v1.enc")
    }
}

#[cfg(test)]
mod tests {
    use koushi_state::RecoveryKeyQuestions;
    use tempfile::tempdir;

    use super::super::test_support::{file_store_actor, make_key_id};

    #[test]
    fn the_questions_of_a_session_survive_a_restart() {
        let (data, credentials) = (tempdir().unwrap(), tempdir().unwrap());
        let key_id = make_key_id();
        let store = file_store_actor(&data, &credentials);
        assert_eq!(store.load_recovery_key_questions(&key_id), None);

        let asked = RecoveryKeyQuestions::starting(1_700_000_000_123).answered(1_700_000_000_456);
        store.save_recovery_key_questions(&key_id, asked).unwrap();
        let store = file_store_actor(&data, &credentials);
        assert_eq!(store.load_recovery_key_questions(&key_id), Some(asked));

        // A new sign-in is a new device and starts over.
        let mut other = key_id.clone();
        other.device_id = format!("{}-NEW", key_id.device_id);
        assert_eq!(store.load_recovery_key_questions(&other), None);
    }
}
