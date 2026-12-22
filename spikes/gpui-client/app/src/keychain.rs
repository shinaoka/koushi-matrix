//! The system's credential store, under a name of this client's own: Core
//! names its entries after the Tauri client, whose list of saved accounts must
//! stay apart from this one's.

use koushi_gpui_bridge::accounts::{CredentialBackend, CredentialBackendErrorKind as Kind};

const TAURI: &str = "koushi-desktop";
/// Shown to the user in Keychain Access.
const OWN: &str = "koushi-gpui";

#[derive(Clone, Debug)]
pub struct Keychain;

fn own_service(service: &str) -> String {
    if service == TAURI {
        OWN.to_owned()
    } else {
        format!("{OWN}.{service}")
    }
}

fn entry(service: &str, account: &str) -> Result<keyring::Entry, Kind> {
    keyring::Entry::new(&own_service(service), account).map_err(kind)
}

/// The error without the system's own words, which can name the entry.
fn kind(error: keyring::Error) -> Kind {
    match error {
        keyring::Error::NoEntry => Kind::MissingCredential,
        keyring::Error::NoStorageAccess(_) => Kind::LockedOrInaccessible,
        keyring::Error::BadEncoding(_) | keyring::Error::Ambiguous(_) => Kind::Corrupt,
        _ => Kind::Unavailable,
    }
}

impl CredentialBackend for Keychain {
    fn set_password(&self, service: &str, account: &str, value: &str) -> Result<(), Kind> {
        entry(service, account)?.set_password(value).map_err(kind)
    }

    fn get_password(&self, service: &str, account: &str) -> Result<String, Kind> {
        entry(service, account)?.get_password().map_err(kind)
    }

    fn delete_password(&self, service: &str, account: &str) -> Result<(), Kind> {
        entry(service, account)?.delete_credential().map_err(kind)
    }
}

#[cfg(test)]
mod tests {
    use super::own_service;

    // Writing to the real Keychain is left to a person: see the README.
    #[test]
    fn no_entry_is_shared_with_the_tauri_client() {
        for service in ["koushi-desktop", "another"] {
            assert!(own_service(service).starts_with("koushi-gpui"));
        }
        assert_ne!(own_service("koushi-desktop"), own_service("another"));
    }
}
