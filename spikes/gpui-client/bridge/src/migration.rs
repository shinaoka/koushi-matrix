//! Keys taken straight from Element Desktop on this computer.
//!
//! The work with the other app is `koushi-migration`'s, shared with the shipped
//! client; Core imports the staged file and deletes it. A client that is
//! limited to local homeservers never looks at the other app.

use std::{
    sync::{Arc, Weak},
    time::Duration,
};

use futures_channel::oneshot;
use koushi_core::{CoreCommandHandle, CoreConnection, NativeArtifactKind};
use koushi_protocol::{AccountCommand, CoreCommand, RequestId};
use koushi_state::{AppState, SessionState};

pub use koushi_migration::{ElementDesktopError, MigrationError, MigrationSources};
use koushi_migration::{ElementImport, StagedRoomKeys};

use crate::Bridge;

const SUBMIT_TIMEOUT: Duration = Duration::from_secs(2);

/// This client offers the import to everyone; the user is asked each time.
const IMPORT: ElementImport = ElementImport::Offered;

/// Keys handed to Core. What it imported arrives with the room-key state.
#[derive(Clone, Copy, Debug)]
pub struct Staged {
    /// The import in Core that these keys went to.
    pub request: RequestId,
    pub keys: u64,
    pub rooms: u64,
}

/// The account that can take keys: signed in, or about to give up a recovery
/// key nobody has.
fn receiving_user(state: &AppState) -> Option<String> {
    let info = match &state.session {
        SessionState::Ready(info) => info,
        SessionState::AwaitingVerification { info, .. }
            if state.session.is_existing_identity_gate() =>
        {
            info
        }
        _ => return None,
    };
    (!info.user_id.trim().is_empty()).then(|| info.user_id.clone())
}

impl Bridge {
    /// What is on this computer. Reads only; `None` where the client must not
    /// look.
    pub fn migration_sources(&self) -> oneshot::Receiver<Option<MigrationSources>> {
        let (done, found) = oneshot::channel();
        let look = !self.local_only;
        self.runtime.spawn_blocking(move || {
            let _ = done.send(look.then(|| koushi_migration::detect_sources(IMPORT)));
        });
        found
    }

    /// Whether Element Desktop is on this computer and can be asked for its
    /// keys. Looks at no other app's data, so the system asks nothing.
    pub fn element_desktop_found(&self) -> oneshot::Receiver<bool> {
        let (done, found) = oneshot::channel();
        // Settled without a thread, so that tests stay deterministic.
        if self.local_only {
            let _ = done.send(false);
            return found;
        }
        self.runtime.spawn_blocking(move || {
            let _ = done.send(koushi_migration::can_import_element_desktop(IMPORT));
        });
        found
    }

    /// Asks Element Desktop for its room keys and hands them to Core. Quits
    /// Element and opens it again: ask the user first.
    pub fn import_element_desktop(&self) -> oneshot::Receiver<Result<Staged, MigrationError>> {
        let (done, result) = oneshot::channel();
        if self.local_only {
            let _ = done.send(Err(MigrationError::ImportDisabled));
            return result;
        }
        // The export takes up to minutes, and a connection kept alive would
        // hold up the shutdown of Core.
        let conn = Arc::downgrade(&self.conn);
        let commands = self.commands.clone();
        self.spawn(async move {
            let import = async {
                // The account is settled first: Element must not be restarted
                // for a session that cannot take the keys.
                let (user, request_id) = conn
                    .upgrade()
                    .and_then(|conn| {
                        Some((receiving_user(&conn.snapshot())?, conn.next_request_id()))
                    })
                    .ok_or(MigrationError::Rejected)?;
                let staged = koushi_migration::stage_element_desktop(&user, IMPORT).await?;
                hand_over(&conn, &commands, &user, request_id, staged).await
            };
            let _ = done.send(import.await);
        });
        result
    }

    /// Hands over keys as Element would have exported them.
    #[cfg(feature = "local-qa")]
    pub fn import_exported_keys(
        &self,
        keys: Vec<serde_json::Value>,
    ) -> oneshot::Receiver<Result<Staged, MigrationError>> {
        let (done, result) = oneshot::channel();
        let conn = Arc::downgrade(&self.conn);
        let commands = self.commands.clone();
        self.spawn(async move {
            let import = async {
                let (user, request_id) = conn
                    .upgrade()
                    .and_then(|conn| {
                        Some((receiving_user(&conn.snapshot())?, conn.next_request_id()))
                    })
                    .ok_or(MigrationError::Rejected)?;
                let staged = koushi_migration::stage(keys, IMPORT)?;
                hand_over(&conn, &commands, &user, request_id, staged).await
            };
            let _ = done.send(import.await);
        });
        result
    }
}

/// Gives staged keys to Core, which deletes the file whether it takes them or
/// not.
async fn hand_over(
    conn: &Weak<CoreConnection>,
    commands: &CoreCommandHandle,
    user: &str,
    request: RequestId,
    staged: StagedRoomKeys,
) -> Result<Staged, MigrationError> {
    let discard = || {
        let _ = std::fs::remove_file(&staged.path);
    };
    // Another account may have come in while Element was exporting.
    let now = conn
        .upgrade()
        .and_then(|conn| receiving_user(&conn.snapshot()));
    if now.as_deref() != Some(user) {
        discard();
        return Err(MigrationError::Rejected);
    }
    let kind = NativeArtifactKind::MigratedRoomKeysStaging;
    let command = CoreCommand::Account(AccountCommand::ImportMigratedRoomKeys {
        request_id: request,
    });
    let submitted = tokio::time::timeout(
        SUBMIT_TIMEOUT,
        commands.command_with_native_artifact_and_admission(command, kind, staged.path.clone()),
    )
    .await;
    // Core deletes the file of a command it refuses, and says so.
    let rejected = commands.take_native_artifact_rejection(request, kind);
    match submitted {
        Ok(Ok(_)) if !rejected => Ok(Staged {
            request,
            keys: staged.keys,
            rooms: staged.rooms,
        }),
        Ok(_) => {
            discard();
            Err(MigrationError::Rejected)
        }
        Err(_) => {
            commands.abandon_native_artifact(request, kind);
            discard();
            Err(MigrationError::Rejected)
        }
    }
}

/// Deletes key files an import left behind when the client was stopped.
pub fn sweep_at_startup() {
    koushi_migration::sweep_stale_staging_at_startup(IMPORT);
}
