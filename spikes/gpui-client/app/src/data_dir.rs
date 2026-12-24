//! Where this client keeps its accounts, used by one process at a time. An
//! official build takes over the folder of the Tauri client; any other build
//! has a folder of its own and stays out of that one.

use std::{
    fs::{File, TryLockError},
    io,
    path::{Path, PathBuf},
};

use koushi_gpui_bridge::accounts::StoreRoot;

use crate::predecessor;

/// The Tauri client's folder (`DATA_DIR_NAME` in `src-tauri/src/lib.rs`).
const TAURI: &str = "koushi-desktop";
/// This client's folder in the system's place for application data.
const OWN: &str = own(crate::OFFICIAL);
const LOCK: &str = "in-use.lock";

const fn own(official: bool) -> &'static str {
    if official { TAURI } else { "koushi-gpui" }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The system names no place for application data.
    NoDefault,
    /// The folder belongs to the Tauri client.
    TauriData,
    /// Another process of this client uses it.
    InUse,
    /// It cannot be created or written.
    Unusable,
}

impl Refusal {
    pub fn message(&self) -> &'static str {
        match self {
            Refusal::NoDefault => "no folder for application data; pass --data-dir DIR",
            Refusal::TauriData => "this folder belongs to the other Koushi client; use another one",
            Refusal::InUse => "Koushi is already running with this data",
            Refusal::Unusable => "the data folder cannot be written",
        }
    }
}

/// A folder this process may use until the value is dropped.
#[derive(Debug)]
pub struct DataDir {
    pub path: PathBuf,
    /// Whether an explicit folder (`--data-dir`) was asked for.
    asked: bool,
    _lock: File,
}

impl DataDir {
    /// Whether the stores in this folder may be opened without cross-process
    /// locks (#2692). Exclusive only for an official build on its default
    /// folder that also holds the Tauri client's single-instance mark.
    pub fn store_root(&self, predecessor: Option<predecessor::Claim>) -> StoreRoot {
        store_root(crate::OFFICIAL, self.asked, predecessor)
    }
}

/// The folder that [`claim`] claims.
pub fn folder(asked: Option<PathBuf>) -> Option<PathBuf> {
    asked.or_else(|| dirs::data_local_dir().map(|base| base.join(OWN)))
}

/// Claims `asked`, or this client's own folder when none was given.
pub fn claim(asked: Option<PathBuf>) -> Result<DataDir, Refusal> {
    let was_asked = asked.is_some();
    let path = folder(asked).ok_or(Refusal::NoDefault)?;
    let base = dirs::data_local_dir();
    let mut claimed = claim_in(path, base.as_deref().filter(|_| !crate::OFFICIAL))?;
    // Only now that the folder's lock is held.
    claimed.asked = was_asked;
    Ok(claimed)
}

/// Exclusive only for the packaged build on its default folder when it also
/// holds the Tauri client's single-instance mark (#2692). A folder that was
/// asked for is one that QA, tests or a user may share; without the mark
/// (macOS `PermissionDenied` fallback), a later Tauri client is not kept out.
pub(crate) fn store_root(
    official: bool,
    asked: bool,
    predecessor: Option<predecessor::Claim>,
) -> StoreRoot {
    if official && !asked && predecessor == Some(predecessor::Claim::Ours) {
        StoreRoot::Exclusive
    } else {
        StoreRoot::Shared
    }
}

/// `kept_out` holds the folder of the Tauri client, which is refused.
fn claim_in(path: PathBuf, kept_out: Option<&Path>) -> Result<DataDir, Refusal> {
    // Compared after links and `..` are resolved, and before anything is
    // written. The folder itself may not exist yet.
    // A path that cannot be resolved (`missing/..`) is refused, not guessed.
    let asked = real(&path).ok_or(Refusal::Unusable)?;
    if let Some(tauri) = kept_out.and_then(|base| real(&base.join(TAURI)))
        && asked.starts_with(tauri)
    {
        return Err(Refusal::TauriData);
    }
    std::fs::create_dir_all(&path).map_err(|_| Refusal::Unusable)?;
    let lock = File::create(path.join(LOCK)).map_err(|_| Refusal::Unusable)?;
    match lock.try_lock() {
        Ok(()) => Ok(DataDir {
            path,
            asked: true,
            _lock: lock,
        }),
        Err(TryLockError::WouldBlock) => Err(Refusal::InUse),
        Err(TryLockError::Error(_)) => Err(Refusal::Unusable),
    }
}

/// The path with its existing part resolved.
fn real(path: &Path) -> Option<PathBuf> {
    match path.canonicalize() {
        Ok(real) => Some(real),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let parent = match path.parent()? {
                parent if parent.as_os_str().is_empty() => Path::new("."),
                parent => parent,
            };
            Some(real(parent)?.join(path.file_name()?))
        }
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("koushi-data-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_other_clients_folder_is_refused_and_left_untouched() {
        let base = base("tauri");
        let tauri = base.join(TAURI);
        // Also before that client ever ran.
        let refused = |path: PathBuf| claim_in(path, Some(&base)).unwrap_err();
        assert_eq!(refused(tauri.clone()), Refusal::TauriData);
        assert!(!tauri.exists());
        std::fs::create_dir_all(&tauri).unwrap();
        assert_eq!(refused(tauri.join("inside")), Refusal::TauriData);
        let around = base.join("own").join("..").join(TAURI);
        // Windows takes `own/..` away without looking for `own`.
        let unresolved = if cfg!(windows) {
            Refusal::TauriData
        } else {
            Refusal::Unusable
        };
        assert_eq!(refused(around.clone()), unresolved);
        std::fs::create_dir_all(base.join("own")).unwrap();
        assert_eq!(refused(around), Refusal::TauriData);
        #[cfg(unix)]
        {
            let link = base.join("link");
            std::os::unix::fs::symlink(&tauri, &link).unwrap();
            assert_eq!(refused(link), Refusal::TauriData);
        }
        assert_eq!(std::fs::read_dir(&tauri).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn an_official_build_opens_the_folder_it_takes_over() {
        let base = base("official");
        let tauri = base.join(TAURI);
        std::fs::create_dir_all(&tauri).unwrap();
        std::fs::write(tauri.join("settings"), "kept").unwrap();
        assert!(claim_in(tauri.clone(), None).is_ok());
        assert_eq!(
            std::fs::read_to_string(tauri.join("settings")).unwrap(),
            "kept"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_folder_is_named_after_the_build() {
        assert_eq!(own(true), "koushi-desktop");
        assert_eq!(own(false), "koushi-gpui");
        let folder = folder(None).unwrap();
        assert_eq!(folder, dirs::data_local_dir().unwrap().join("koushi-gpui"));
    }

    #[test]
    fn only_the_official_build_on_its_default_folder_owns_the_stores() {
        use predecessor::Claim;

        assert_eq!(
            store_root(true, false, Some(Claim::Ours)),
            StoreRoot::Exclusive
        );
        assert_eq!(
            store_root(true, false, Some(Claim::WithoutMark)),
            StoreRoot::Shared
        );
        assert_eq!(store_root(true, false, None), StoreRoot::Shared);
        assert_eq!(
            store_root(true, false, Some(Claim::Running)),
            StoreRoot::Shared
        );
        assert_eq!(
            store_root(true, false, Some(Claim::Unknown)),
            StoreRoot::Shared
        );
        assert_eq!(store_root(true, true, Some(Claim::Ours)), StoreRoot::Shared);
        assert_eq!(
            store_root(false, false, Some(Claim::Ours)),
            StoreRoot::Shared
        );
        assert_eq!(store_root(false, false, None), StoreRoot::Shared);
        assert_eq!(store_root(false, true, None), StoreRoot::Shared);
        let base = base("asked");
        let claimed = claim(Some(base.join("own"))).unwrap();
        assert_eq!(claimed.store_root(Some(Claim::Ours)), StoreRoot::Shared);
        assert_eq!(claimed.store_root(None), StoreRoot::Shared);
        drop(claimed);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn one_process_at_a_time_uses_a_folder() {
        let base = base("lock");
        let own = base.join("own");
        let first = claim_in(own.clone(), Some(&base)).unwrap();
        assert_eq!(
            claim_in(own.clone(), Some(&base)).unwrap_err(),
            Refusal::InUse
        );
        drop(first);
        assert!(claim_in(own, Some(&base)).is_ok());
        let _ = std::fs::remove_dir_all(&base);
    }
}
