//! Keys taken straight from Element Desktop on this computer.
//!
//! The work with the other app is `koushi-migration`'s, shared with the shipped
//! client; Core imports the staged file and deletes it. A client that is
//! limited to local homeservers never looks at the other app.

use std::{sync::Arc, time::Duration};

use futures_channel::oneshot;
use koushi_core::NativeArtifactKind;
use koushi_protocol::{AccountCommand, CoreCommand};
use koushi_state::{AppState, SessionState};

pub use koushi_migration::{MigrationError, MigrationSources};

use crate::Bridge;

const SUBMIT_TIMEOUT: Duration = Duration::from_secs(2);

/// Keys handed to Core. What it imported arrives with the room-key state.
#[derive(Clone, Copy, Debug)]
pub struct Staged {
    pub keys: u64,
    pub rooms: u64,
}

fn ready_user(state: &AppState) -> Option<String> {
    match &state.session {
        SessionState::Ready(info) if !info.user_id.trim().is_empty() => Some(info.user_id.clone()),
        _ => None,
    }
}

impl Bridge {
    /// What is on this computer. Reads only; `None` where the client must not
    /// look.
    pub fn migration_sources(&self) -> oneshot::Receiver<Option<MigrationSources>> {
        let (done, found) = oneshot::channel();
        let look = !self.local_only;
        self.runtime.spawn_blocking(move || {
            let _ = done.send(look.then(koushi_migration::detect_sources));
        });
        found
    }

    /// Asks Element Desktop for its room keys and hands them to Core. Quits
    /// Element and opens it again: ask the user first.
    pub fn import_element_desktop(&self) -> oneshot::Receiver<Result<Staged, MigrationError>> {
        let (done, result) = oneshot::channel();
        // The export takes up to minutes, and a connection kept alive would
        // hold up the shutdown of Core.
        let conn = Arc::downgrade(&self.conn);
        let commands = self.commands.clone();
        let local_only = self.local_only;
        self.spawn(async move {
            let import = async {
                if local_only {
                    return Err(MigrationError::ImportDisabled);
                }
                // The account is settled first: Element must not be restarted
                // for a session that cannot take the keys.
                let (user, request_id) = conn
                    .upgrade()
                    .and_then(|conn| Some((ready_user(&conn.snapshot())?, conn.next_request_id())))
                    .ok_or(MigrationError::Rejected)?;
                let staged = koushi_migration::stage_element_desktop(&user).await?;
                let discard = || {
                    let _ = std::fs::remove_file(&staged.path);
                };
                // Another account may have come in while Element was exporting.
                let now = conn.upgrade().and_then(|conn| ready_user(&conn.snapshot()));
                if now.as_deref() != Some(&user) {
                    discard();
                    return Err(MigrationError::Rejected);
                }
                let kind = NativeArtifactKind::MigratedRoomKeysStaging;
                let command =
                    CoreCommand::Account(AccountCommand::ImportMigratedRoomKeys { request_id });
                let submitted = tokio::time::timeout(
                    SUBMIT_TIMEOUT,
                    commands.command_with_native_artifact_and_admission(
                        command,
                        kind,
                        staged.path.clone(),
                    ),
                )
                .await;
                // Core deletes the file of a command it refuses, and says so.
                let rejected = commands.take_native_artifact_rejection(request_id, kind);
                match submitted {
                    Ok(Ok(_)) if !rejected => Ok(Staged {
                        keys: staged.keys,
                        rooms: staged.rooms,
                    }),
                    Ok(_) => {
                        discard();
                        Err(MigrationError::Rejected)
                    }
                    Err(_) => {
                        commands.abandon_native_artifact(request_id, kind);
                        discard();
                        Err(MigrationError::Rejected)
                    }
                }
            };
            let _ = done.send(import.await);
        });
        result
    }
}

/// Deletes key files an import left behind when the client was stopped.
pub fn sweep_at_startup() {
    koushi_migration::sweep_stale_staging_at_startup();
}
