//! Commands that hand Core a file the user chose: room key export and import,
//! the optional "save to file" of a recovery key, and the folder of a history
//! export. Core takes the path from
//! its native-artifact registry exactly once; the bridge never reads or writes
//! the file, and the passphrase only lives inside the command.

use std::path::PathBuf;

use koushi_core::NativeArtifactKind;
use koushi_protocol::{
    AccountCommand, CoreCommand, HistoryExportRequest, RequestId, RoomKeyExportRequest,
    RoomKeyImportRequest,
};
use koushi_state::AuthSecret;

use crate::Bridge;

impl Bridge {
    fn send_with_file(
        &self,
        kind: NativeArtifactKind,
        path: PathBuf,
        build: impl FnOnce(RequestId) -> CoreCommand,
    ) -> RequestId {
        let request_id = self.conn.next_request_id();
        let command = build(request_id);
        let handle = self.commands.clone();
        self.spawn(async move {
            // A refused registration leaves Core's state untouched, which the
            // view reads as "nothing happened"; there is no secret to clean up.
            let _ = handle
                .command_with_native_artifact_and_admission(command, kind, path)
                .await;
        });
        request_id
    }

    /// Writes the room keys, encrypted with `passphrase`, to `path`.
    pub fn export_room_keys(&self, path: PathBuf, passphrase: String) -> RequestId {
        self.send_with_file(
            NativeArtifactKind::RoomKeyExportDestination,
            path,
            |request_id| {
                CoreCommand::Account(AccountCommand::ExportRoomKeys {
                    request_id,
                    request: RoomKeyExportRequest {
                        passphrase: AuthSecret::new(passphrase),
                    },
                })
            },
        )
    }

    /// Reads room keys from `path`, decrypting them with `passphrase`.
    pub fn import_room_keys(&self, path: PathBuf, passphrase: String) -> RequestId {
        self.send_with_file(
            NativeArtifactKind::RoomKeyImportSource,
            path,
            |request_id| {
                CoreCommand::Account(AccountCommand::ImportRoomKeys {
                    request_id,
                    request: RoomKeyImportRequest {
                        passphrase: AuthSecret::new(passphrase),
                    },
                })
            },
        )
    }

    /// Saves the revealed recovery key of `reveal_request_id` to `path`.
    pub fn save_recovery_key(&self, reveal_request_id: u64, path: PathBuf) -> RequestId {
        self.send_with_file(
            NativeArtifactKind::RecoveryKeyDestination,
            path,
            |request_id| {
                CoreCommand::Account(AccountCommand::SaveSecureBackupRecoveryKey {
                    request_id,
                    reveal_request_id,
                })
            },
        )
    }

    /// Exports message history into a new folder inside `directory`, or
    /// resumes the export that is there. The files are not encrypted.
    pub fn export_history(&self, directory: PathBuf, request: HistoryExportRequest) -> RequestId {
        self.send_with_file(
            NativeArtifactKind::HistoryExportDirectory,
            directory,
            |request_id| {
                CoreCommand::Account(AccountCommand::ExportHistory {
                    request_id,
                    request,
                })
            },
        )
    }
}
