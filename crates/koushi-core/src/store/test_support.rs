use super::StoreActor;
use koushi_protocol::SessionKeyId;
use koushi_store::{CredentialStoreBackend, FileCredentialStore};

pub(crate) fn make_key_id() -> SessionKeyId {
    SessionKeyId {
        homeserver: "https://test.example.com".to_owned(),
        user_id: "@alice:test.example.com".to_owned(),
        device_id: "DEVICE1".to_owned(),
    }
}

pub(crate) fn file_store_actor(
    data_dir: &tempfile::TempDir,
    cred_dir: &tempfile::TempDir,
) -> StoreActor {
    StoreActor::with_backend(
        CredentialStoreBackend::FileDir(FileCredentialStore::new(cred_dir.path())),
        data_dir.path(),
    )
}
