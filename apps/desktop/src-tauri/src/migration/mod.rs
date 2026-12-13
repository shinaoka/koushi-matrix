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

/// Staging layout accepted by `koushi_sdk::import_migrated_room_keys`.
pub(crate) const STAGING_VERSION: u32 = 1;

/// What the settings surface shows before the user picks a source. Carries
/// counts and stable codes only: no key material, no filesystem paths.
#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct MigrationSources {
    pub(crate) element_x: MigrationElementX,
    pub(crate) element_desktop: MigrationElementDesktop,
    /// Set when a source could not be inspected at all: the platform has no
    /// detection, or Element X's group container could not be listed. A count of
    /// zero is only trustworthy when this is `None`.
    pub(crate) unsupported_reason: Option<&'static str>,
}

/// Element X never offers an import; detection only says how much is there and
/// why it stays where it is.
#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct MigrationElementX {
    /// Session directories in Element X's machine-wide `Sessions` container that
    /// hold a crypto store — not the number of sessions this account has. The
    /// container is shared by every Element X account on the machine, so the
    /// count can include other people's accounts. Zero means there is no Element X
    /// data on this machine, unless `unsupported_reason` says the container could
    /// not be listed.
    pub(crate) sessions: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct MigrationElementDesktop {
    pub(crate) installed: bool,
    pub(crate) running: bool,
    /// The DevTools-protocol export runs on this platform.
    pub(crate) import_supported: bool,
    /// The import flag is on. The UI hides the route when it is off, and the
    /// import command refuses as well, so a stale renderer cannot start one.
    pub(crate) import_enabled: bool,
    /// Stable catalog code when Element Desktop is here but cannot be imported.
    pub(crate) unavailable_reason: Option<&'static str>,
}

/// Room keys read out of a local source and written to a staging file.
pub(crate) struct StagedRoomKeys {
    pub(crate) path: PathBuf,
    /// Keys handed to Core.
    pub(crate) keys: u64,
    /// Distinct rooms those keys cover, as far as the source could tell.
    pub(crate) rooms: u64,
}

#[derive(Debug)]
pub(crate) enum MigrationError {
    /// Detection runs on macOS only in this phase.
    UnsupportedPlatform,
    /// The source application reported its own failure.
    Source(element_desktop::ElementDesktopError),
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

impl From<element_desktop::ElementDesktopError> for MigrationError {
    fn from(error: element_desktop::ElementDesktopError) -> Self {
        Self::Source(error)
    }
}

pub(crate) fn detect_sources() -> MigrationSources {
    sweep_stale_staging();
    // Element Desktop is detected on every platform; Element X is a macOS
    // container, so its detection answers "nothing here" elsewhere.
    let (element_x_sessions, element_x_unreadable) = element_x::detect_sessions();
    MigrationSources {
        element_x: MigrationElementX {
            sessions: element_x_sessions,
        },
        element_desktop: element_desktop::detect(),
        // A group container this process may not read looks exactly like "no
        // data" without this hint, and the UI would offer the wrong fallback.
        unsupported_reason: element_x_unreadable.then_some("migration_element_x_unreadable"),
    }
}

pub(crate) async fn stage_element_desktop(
    expected_user_id: &str,
) -> Result<StagedRoomKeys, MigrationError> {
    if !cfg!(target_os = "macos") {
        return Err(MigrationError::UnsupportedPlatform);
    }
    if !element_desktop::import_flag_enabled(
        std::env::var(element_desktop::IMPORT_FLAG_ENV)
            .ok()
            .as_deref(),
    ) {
        return Err(MigrationError::ImportDisabled);
    }
    let keys = element_desktop::export_room_keys(expected_user_id).await?;
    stage(keys)
}

/// A private staging file Core reads once and deletes. `tempfile` creates it
/// with owner-only permissions.
pub(crate) fn stage(keys: Vec<serde_json::Value>) -> Result<StagedRoomKeys, MigrationError> {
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
        .prefix("koushi-migrated-keys-")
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

/// Deletes every staging file at app start. Core deletes the file it is handed
/// when it consumes it *and* when it rejects the command (#1879), so this is the
/// backstop for the one case it cannot cover: a crash or a quit between writing
/// the file and enqueueing the command.
pub(crate) fn sweep_stale_staging_at_startup() {
    sweep_staging_files(&std::env::temp_dir(), |_| true);
}

/// Deletes staging files an interrupted import left behind. Core removes each
/// file it consumes or rejects, so this only has work to do after a crash or a
/// quit between staging and the actor call; without it plaintext keys would stay
/// in the temp directory indefinitely. Files younger than an hour are left alone
/// so two windows importing at once cannot delete each other's staging.
fn sweep_stale_staging() {
    const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(60 * 60);
    sweep_staging_files(&std::env::temp_dir(), |age| {
        age.is_none_or(|age| age > MAX_AGE)
    });
}

fn sweep_staging_files(
    root: &std::path::Path,
    mut delete: impl FnMut(Option<std::time::Duration>) -> bool,
) {
    const PREFIX: &str = "koushi-migrated-keys-";
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with(PREFIX) {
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
