//! The recovery key a user chose to keep on this computer.
//!
//! It belongs to the Matrix account, not to a device, so it outlives a
//! sign-out: that is when it is needed. No other account-scoped cleanup
//! deletes it; only the user does.

use koushi_key::{KeptRecoveryKey, KeptRecoveryKeyId, LocalSecretError};

use super::StoreActor;

impl StoreActor {
    pub fn keep_recovery_key(&self, user_id: &str, key: &str) -> Result<(), LocalSecretError> {
        self.credential_store.save_recovery_key(
            &KeptRecoveryKeyId::for_user(user_id),
            &KeptRecoveryKey::new(key)?,
        )
    }

    pub fn kept_recovery_key(
        &self,
        user_id: &str,
    ) -> Result<Option<KeptRecoveryKey>, LocalSecretError> {
        match self
            .credential_store
            .load_recovery_key(&KeptRecoveryKeyId::for_user(user_id))
        {
            Ok(key) => Ok(Some(key)),
            Err(error) if koushi_key::is_missing_credential_error(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn forget_recovery_key(&self, user_id: &str) -> Result<(), LocalSecretError> {
        match self
            .credential_store
            .delete_recovery_key(&KeptRecoveryKeyId::for_user(user_id))
        {
            Err(error) if !koushi_key::is_missing_credential_error(&error) => Err(error),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use koushi_key::{CredentialBackendErrorKind, InMemoryCredentialBackend};

    use super::*;

    #[test]
    fn a_kept_key_belongs_to_its_account_until_it_is_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let backend = InMemoryCredentialBackend::default();
        let store = StoreActor::with_os_backend(dir.path(), std::sync::Arc::new(backend.clone()));
        let (one, other) = ("@one:example.invalid", "@other:example.invalid");
        assert!(store.kept_recovery_key(one).unwrap().is_none());

        store.keep_recovery_key(one, "synthetic key").unwrap();
        store.keep_recovery_key(one, "synthetic key 2").unwrap();
        let kept = store.kept_recovery_key(one).unwrap().unwrap();
        assert_eq!(kept.as_str(), "synthetic key 2");
        assert!(!format!("{kept:?}").contains("synthetic"));
        assert!(store.kept_recovery_key(other).unwrap().is_none());

        store.forget_recovery_key(one).unwrap();
        store.forget_recovery_key(one).unwrap();
        assert!(store.kept_recovery_key(one).unwrap().is_none());

        // A locked store is not the same as "nothing kept".
        backend.set_error(CredentialBackendErrorKind::LockedOrInaccessible);
        assert!(store.kept_recovery_key(one).is_err());
        assert!(store.forget_recovery_key(one).is_err());
    }
}
