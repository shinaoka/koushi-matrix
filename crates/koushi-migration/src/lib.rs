//! Local migration sources for #1871: detection and room-key staging.
//!
//! Platform capability only. The adapter asks Element Desktop for its own room-key
//! export and stages what it got into a private (`0600`) file. What Koushi keeps
//! from that file and what "imported" means belongs to Core, which consumes the
//! staging file through `AccountCommand::ImportMigratedRoomKeys` and deletes it
//! afterwards.
//!
//! Element X is detected and never imported: its crypto store is encrypted under a
//! key it keeps in its own keychain, so the migration path for those accounts is
//! verifying from the old device with secret sharing.

mod element_desktop;
mod element_x;

#[cfg(test)]
mod detection_tests;
#[cfg(test)]
mod element_desktop_tests;
#[cfg(test)]
mod element_launch_tests;
#[cfg(test)]
mod element_x_tests;
#[cfg(test)]
mod staging_tests;

use serde::Serialize;
use std::{fmt, path::PathBuf};

pub use element_desktop::{ElementDesktopError, ElementImport};

/// Staging layout accepted by `koushi_sdk::import_migrated_room_keys`.
pub const STAGING_VERSION: u32 = 1;

/// What the settings surface shows before the user picks a source. Carries
/// counts and stable codes only: no key material, no filesystem paths.
#[derive(Clone, Debug, Default, Serialize)]
pub struct MigrationSources {
    pub element_x: MigrationElementX,
    pub element_desktop: MigrationElementDesktop,
    /// Set when a source could not be inspected at all: the platform has no
    /// detection, or Element X's group container could not be listed. A count of
    /// zero is only trustworthy when this is `None`.
    pub unsupported_reason: Option<&'static str>,
}

/// Element X never offers an import; detection only says how much is there and
/// why it stays where it is.
#[derive(Clone, Debug, Default, Serialize)]
pub struct MigrationElementX {
    /// Session directories in Element X's machine-wide `Sessions` container that
    /// hold a crypto store — not the number of sessions this account has. The
    /// container is shared by every Element X account on the machine, so the
    /// count can include other people's accounts. Zero means there is no Element X
    /// data on this machine, unless `unsupported_reason` says the container could
    /// not be listed.
    pub sessions: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct MigrationElementDesktop {
    pub installed: bool,
    pub running: bool,
    /// The DevTools-protocol export runs on this platform.
    pub import_supported: bool,
    /// The import flag is on. The UI hides the route when it is off, and the
    /// import command refuses as well, so a stale renderer cannot start one.
    pub import_enabled: bool,
    /// Stable catalog code when Element Desktop is here but cannot be imported.
    pub unavailable_reason: Option<&'static str>,
}

/// What every staging file's name starts with.
const STAGING_PREFIX: &str = "koushi-migrated-keys-";

impl ElementImport {
    /// Two clients can run side by side, and one that starts must not delete
    /// the file the other is about to import.
    fn staging_prefix(self) -> &'static str {
        match self {
            Self::OptIn => "koushi-migrated-keys-desktop-",
            Self::Offered => "koushi-migrated-keys-offered-",
        }
    }
}

/// Room keys read out of a local source and written to a staging file.
pub struct StagedRoomKeys {
    pub path: PathBuf,
    /// Keys handed to Core.
    pub keys: u64,
    /// Distinct rooms those keys cover, as far as the source could tell.
    pub rooms: u64,
}

#[derive(Debug)]
pub enum MigrationError {
    /// Detection runs on macOS only in this phase.
    UnsupportedPlatform,
    /// The source application reported its own failure.
    Source(ElementDesktopError),
    /// The staging file could not be written.
    Staging,
    /// The Element Desktop import flag is off.
    ImportDisabled,
    /// Core rejected the import before any handler took the staged keys, so
    /// nothing was imported (#1879).
    Rejected,
}

impl fmt::Display for MigrationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::UnsupportedPlatform => "migration_source_unsupported_platform",
            Self::Source(error) => error.code(),
            Self::Staging => "migration_staging_failed",
            Self::ImportDisabled => "migration_element_desktop_import_disabled",
            Self::Rejected => "migration_element_desktop_import_rejected",
        })
    }
}

impl From<ElementDesktopError> for MigrationError {
    fn from(error: ElementDesktopError) -> Self {
        Self::Source(error)
    }
}

/// Whether Element Desktop is here and can be asked for its keys. Unlike
/// [`detect_sources`] it opens no other app's data, so it is safe to call
/// before the user has asked for anything.
pub fn can_import_element_desktop(import: ElementImport) -> bool {
    let element = element_desktop::detect(import);
    element.installed && element.import_supported && element.import_enabled
}

pub fn detect_sources(import: ElementImport) -> MigrationSources {
    sweep_stale_staging();
    // Element Desktop is detected on every platform; Element X is a macOS
    // container, so its detection answers "nothing here" elsewhere.
    let (element_x_sessions, element_x_unreadable) = element_x::detect_sessions();
    MigrationSources {
        element_x: MigrationElementX {
            sessions: element_x_sessions,
        },
        element_desktop: element_desktop::detect(import),
        // A group container this process may not read looks exactly like "no
        // data" without this hint, and the UI would offer the wrong fallback.
        unsupported_reason: element_x_unreadable.then_some("migration_element_x_unreadable"),
    }
}

pub async fn stage_element_desktop(
    expected_user_id: &str,
    import: ElementImport,
) -> Result<StagedRoomKeys, MigrationError> {
    if !cfg!(target_os = "macos") {
        return Err(MigrationError::UnsupportedPlatform);
    }
    if !import.enabled() {
        return Err(MigrationError::ImportDisabled);
    }
    let keys = element_desktop::export_room_keys(expected_user_id).await?;
    stage(keys, import)
}

/// A private staging file Core reads once and deletes. `tempfile` creates it
/// with owner-only permissions.
pub fn stage(
    keys: Vec<serde_json::Value>,
    import: ElementImport,
) -> Result<StagedRoomKeys, MigrationError> {
    sweep_stale_staging();
    #[derive(Serialize)]
    struct StagingFile<'a> {
        version: u32,
        keys: &'a [serde_json::Value],
    }
    let rooms = keys
        .iter()
        .filter_map(|key| key.get("room_id").and_then(|room| room.as_str()))
        .collect::<std::collections::BTreeSet<_>>()
        .len() as u64;
    let keys_staged = keys.len() as u64;
    let file = tempfile::Builder::new()
        .prefix(import.staging_prefix())
        .suffix(".json")
        .tempfile()
        .map_err(|_| MigrationError::Staging)?;
    let staging = StagingFile {
        version: STAGING_VERSION,
        keys: &keys,
    };
    serde_json::to_writer(file.as_file(), &staging).map_err(|_| MigrationError::Staging)?;
    let path = file
        .into_temp_path()
        .keep()
        .map_err(|_| MigrationError::Staging)?;
    Ok(StagedRoomKeys {
        path,
        keys: keys_staged,
        rooms,
    })
}

/// Deletes every staging file of this client at app start. Core deletes the file it is handed
/// when it consumes it *and* when it rejects the command (#1879), so this is the
/// backstop for the one case it cannot cover: a crash or a quit between writing
/// the file and enqueueing the command.
///
/// Runs on a thread of its own: the temp directory is shared with every other
/// program and can hold enough entries to keep the window from opening. A file
/// staged since this call is therefore left alone.
pub fn sweep_stale_staging_at_startup(import: ElementImport) {
    let started = std::time::Instant::now();
    std::thread::spawn(move || {
        let prefix = import.staging_prefix();
        sweep_staging_files(&std::env::temp_dir(), prefix, |age| {
            age.is_none_or(|age| age > started.elapsed())
        });
    });
}

/// Deletes staging files an interrupted import left behind. Core removes each
/// file it consumes or rejects, so this only has work to do after a crash or a
/// quit between staging and the actor call; without it plaintext keys would stay
/// in the temp directory indefinitely. Files younger than an hour are left alone
/// so two windows importing at once cannot delete each other's staging.
fn sweep_stale_staging() {
    const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(60 * 60);
    // Of either client: one that is no longer started leaves its files here.
    sweep_staging_files(&std::env::temp_dir(), STAGING_PREFIX, |age| {
        age.is_none_or(|age| age > MAX_AGE)
    });
}

fn sweep_staging_files(
    root: &std::path::Path,
    prefix: &str,
    mut delete: impl FnMut(Option<std::time::Duration>) -> bool,
) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with(prefix) {
            continue;
        }
        let age = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok());
        if delete(age) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}
