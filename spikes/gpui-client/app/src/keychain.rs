//! The system's credential store. Core names its entries after the Tauri
//! client. An official build takes those over; in any other build they get a
//! name of its own, because the list of saved accounts must stay apart.

use koushi_gpui_bridge::accounts::{CredentialBackend, CredentialBackendErrorKind as Kind};

const TAURI: &str = "koushi-desktop";
/// Shown to the user in Keychain Access.
const OWN: &str = "koushi-gpui";

#[derive(Clone, Debug)]
pub struct Keychain;

fn own_service(service: &str, official: bool) -> String {
    if official {
        service.to_owned()
    } else if service == TAURI {
        OWN.to_owned()
    } else {
        format!("{OWN}.{service}")
    }
}

fn entry(service: &str, account: &str) -> Result<keyring::Entry, Kind> {
    keyring::Entry::new(&own_service(service, crate::OFFICIAL), account).map_err(kind)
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
    fn only_an_official_build_shares_entries_with_the_tauri_client() {
        for service in ["koushi-desktop", "another"] {
            assert!(own_service(service, false).starts_with("koushi-gpui"));
            assert_eq!(own_service(service, true), service);
        }
        assert_ne!(
            own_service("koushi-desktop", false),
            own_service("another", false)
        );
    }
}
