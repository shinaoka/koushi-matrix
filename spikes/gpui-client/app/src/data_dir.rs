//! Where this client keeps its accounts: a folder of its own, never the one of
//! the Tauri client, and used by one process at a time.

use std::{
    fs::{File, TryLockError},
    io,
    path::{Path, PathBuf},
};

/// This client's folder in the system's place for application data.
const OWN: &str = "koushi-gpui";
/// The Tauri client's folder (`DATA_DIR_NAME` in `src-tauri/src/lib.rs`).
const TAURI: &str = "koushi-desktop";
const LOCK: &str = "in-use.lock";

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
    _lock: File,
}

/// The folder that [`claim`] claims.
pub fn folder(asked: Option<PathBuf>) -> Option<PathBuf> {
    asked.or_else(|| dirs::data_local_dir().map(|base| base.join(OWN)))
}

/// Claims `asked`, or this client's own folder when none was given.
pub fn claim(asked: Option<PathBuf>) -> Result<DataDir, Refusal> {
    let path = folder(asked).ok_or(Refusal::NoDefault)?;
    claim_in(path, dirs::data_local_dir().as_deref())
}

fn claim_in(path: PathBuf, base: Option<&Path>) -> Result<DataDir, Refusal> {
    // Compared after links and `..` are resolved, and before anything is
    // written. The folder itself may not exist yet.
    // A path that cannot be resolved (`missing/..`) is refused, not guessed.
    let asked = real(&path).ok_or(Refusal::Unusable)?;
    if let Some(tauri) = base.and_then(|base| real(&base.join(TAURI)))
        && asked.starts_with(tauri)
    {
        return Err(Refusal::TauriData);
    }
    std::fs::create_dir_all(&path).map_err(|_| Refusal::Unusable)?;
    let lock = File::create(path.join(LOCK)).map_err(|_| Refusal::Unusable)?;
    match lock.try_lock() {
        Ok(()) => Ok(DataDir { path, _lock: lock }),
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
        let around = base.join(OWN).join("..").join(TAURI);
        assert_eq!(refused(around.clone()), Refusal::Unusable);
        std::fs::create_dir_all(base.join(OWN)).unwrap();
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
    fn one_process_at_a_time_uses_a_folder() {
        let base = base("lock");
        let own = base.join(OWN);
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
