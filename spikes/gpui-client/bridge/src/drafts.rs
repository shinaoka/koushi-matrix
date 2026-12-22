//! Composer drafts, submissions and uploads. Core owns the draft text and its
//! revisions; a composer holds a lease on its target so Core admits its writes.

use std::{path::PathBuf, sync::Arc};

use futures_channel::oneshot;
use koushi_core::{
    CommandSubmitError, CoreCommandHandle, CoreConnection,
    composer_draft_lifecycle::{ComposerDraftLeaseId, ComposerRendererGeneration},
    local_upload::{self, LocalUploadFailure},
    store::session_key_id_from_info,
};
use koushi_protocol::{
    AppCommand, CoreCommand, RequestId, SessionKeyId, TimelineCommand, TimelineKey, TimelineKind,
};
use koushi_state::{
    ComposerDocument, ComposerDraftRevision, ComposerFormattingOptions, ComposerTarget,
    ImageUploadCompressionPolicy, SessionState, SubmissionId,
};

/// Why a send did not reach Core. The text is still the caller's to restore.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SendFailure {
    /// The composer's lease or the session no longer admits it.
    Refused,
    /// Core is shutting down.
    Closed,
    Upload(LocalUploadFailure),
}

impl From<CommandSubmitError> for SendFailure {
    fn from(error: CommandSubmitError) -> Self {
        match error {
            CommandSubmitError::RuntimeClosed => Self::Closed,
            _ => Self::Refused,
        }
    }
}

/// The target a timeline key's composer writes its draft to.
pub fn composer_target(key: &TimelineKey) -> Option<ComposerTarget> {
    match &key.kind {
        TimelineKind::Room { room_id } => Some(ComposerTarget::Main {
            room_id: room_id.clone(),
        }),
        TimelineKind::Thread {
            room_id,
            root_event_id,
        } => Some(ComposerTarget::Thread {
            room_id: room_id.clone(),
            root_event_id: root_event_id.clone(),
        }),
        TimelineKind::Focused { .. } => None,
    }
}

#[derive(Clone)]
pub struct Drafts {
    pub(crate) conn: Arc<CoreConnection>,
    pub(crate) commands: CoreCommandHandle,
    pub(crate) generation: ComposerRendererGeneration,
    pub(crate) runtime: tokio::runtime::Handle,
    pub(crate) paste_dir: PathBuf,
}

impl Drafts {
    fn account(&self) -> Option<SessionKeyId> {
        match &self.conn.snapshot().session {
            SessionState::Ready(info) => Some(session_key_id_from_info(info)),
            _ => None,
        }
    }

    /// A lease on `target`, which must be the room or thread Core has open.
    /// `None` until Core has opened it; callers retry on the next state change.
    pub fn acquire(&self, target: ComposerTarget) -> Option<DraftLease> {
        let account = self.account()?;
        let admission = self
            .conn
            .acquire_composer_draft_lease_for_active_target(
                account.clone(),
                self.generation,
                target.clone(),
            )
            .ok()?;
        Some(DraftLease {
            drafts: self.clone(),
            account,
            target,
            id: admission.lease_id,
            open: true,
        })
    }

    /// Reads, prepares and sends local files, `caption` on the first. Files in
    /// `temporary` are deleted once read. Resolves when every upload has been
    /// handed to Core.
    pub fn send_files(
        &self,
        key: TimelineKey,
        paths: Vec<PathBuf>,
        temporary: Vec<PathBuf>,
        caption: Option<ComposerDocument>,
    ) -> oneshot::Receiver<Result<(), SendFailure>> {
        let (tx, rx) = oneshot::channel();
        let (drafts, account) = (self.clone(), self.account());
        self.runtime.spawn(async move {
            let prepared = local_upload::prepare_local_uploads(
                paths,
                caption,
                ComposerFormattingOptions::default(),
                ImageUploadCompressionPolicy::default(),
                None,
            )
            .await;
            for path in temporary {
                let _ = std::fs::remove_file(path);
            }
            let result = match (prepared, account) {
                (Err(failure), _) => Err(SendFailure::Upload(failure)),
                (Ok(_), None) => Err(SendFailure::Refused),
                (Ok(requests), Some(account)) => {
                    let mut result = Ok(());
                    for request in requests {
                        let request_id = drafts.conn.next_request_id();
                        let command = CoreCommand::Timeline(TimelineCommand::UploadAndSendMedia {
                            request_id,
                            expected_account: account.clone(),
                            key: key.clone(),
                            transaction_id: transaction_id(request_id),
                            request,
                        });
                        if let Err(error) = drafts.commands.command(command).await {
                            result = Err(error.into());
                            break;
                        }
                    }
                    result
                }
            };
            let _ = tx.send(result);
        });
        rx
    }

    /// Stores clipboard image bytes in a private file the upload can read.
    pub fn stash_image(&self, bytes: &[u8], extension: &str) -> std::io::Result<PathBuf> {
        std::fs::create_dir_all(&self.paste_dir)?;
        let id = self.conn.next_request_id();
        let path = self.paste_dir.join(format!(
            "Pasted image {}-{}.{extension}",
            std::process::id(),
            id.sequence
        ));
        std::fs::write(&path, bytes)?;
        Ok(path)
    }
}

fn transaction_id(request_id: RequestId) -> String {
    format!(
        "gpui-{}-{}-{}",
        std::process::id(),
        request_id.connection_id.0,
        request_id.sequence
    )
}

pub struct DraftLease {
    drafts: Drafts,
    account: SessionKeyId,
    target: ComposerTarget,
    id: ComposerDraftLeaseId,
    open: bool,
}

impl DraftLease {
    fn write_command(
        &self,
        request_id: RequestId,
        document: ComposerDocument,
        revision: ComposerDraftRevision,
    ) -> CoreCommand {
        let expected_account = self.account.clone();
        CoreCommand::App(match self.target.clone() {
            ComposerTarget::Main { room_id } => AppCommand::SetComposerDraft {
                request_id,
                expected_account,
                room_id,
                document,
                revision,
            },
            ComposerTarget::Thread {
                room_id,
                root_event_id,
            } => AppCommand::SetThreadComposerDraft {
                request_id,
                expected_account,
                room_id,
                root_event_id,
                document,
                revision,
            },
        })
    }

    /// Stores `document` as the draft at `revision`. Core ignores a revision
    /// that is not newer than the stored one.
    pub fn write(&self, document: ComposerDocument, revision: ComposerDraftRevision) {
        let request_id = self.drafts.conn.next_request_id();
        let command = self.write_command(request_id, document, revision);
        let (drafts, id) = (self.drafts.clone(), self.id);
        self.drafts.runtime.spawn(async move {
            let _ = drafts
                .commands
                .command_with_composer_lease(drafts.generation, id, command)
                .await;
        });
    }

    /// Sends the draft; Core clears it once it accepts the message. `revision`
    /// must be newer than anything written.
    pub fn submit(
        &self,
        key: TimelineKey,
        document: ComposerDocument,
        revision: ComposerDraftRevision,
        in_reply_to: Option<String>,
    ) -> (RequestId, oneshot::Receiver<Result<(), SendFailure>>) {
        let request_id = self.drafts.conn.next_request_id();
        let transaction_id = transaction_id(request_id);
        let submission_id = SubmissionId::new(format!("sub-{transaction_id}"));
        let expected_account = self.account.clone();
        let command = CoreCommand::Timeline(match in_reply_to {
            Some(in_reply_to_event_id) => TimelineCommand::SubmitReply {
                request_id,
                expected_account,
                submission_id,
                key,
                transaction_id,
                in_reply_to_event_id,
                document,
                draft_revision: revision,
            },
            None => TimelineCommand::SubmitText {
                request_id,
                expected_account,
                submission_id,
                key,
                transaction_id,
                document,
                draft_revision: revision,
            },
        });
        let (tx, rx) = oneshot::channel();
        let (drafts, id) = (self.drafts.clone(), self.id);
        self.drafts.runtime.spawn(async move {
            let result = drafts
                .commands
                .command_with_composer_lease(drafts.generation, id, command)
                .await
                .map_err(SendFailure::from);
            let _ = tx.send(result);
        });
        (request_id, rx)
    }

    /// Writes the last unsent text, then releases the lease.
    pub fn close(mut self, last: Option<(ComposerDocument, ComposerDraftRevision)>) {
        self.open = false;
        let write = last.map(|(document, revision)| {
            let request_id = self.drafts.conn.next_request_id();
            self.write_command(request_id, document, revision)
        });
        let (drafts, id) = (self.drafts.clone(), self.id);
        self.drafts.runtime.spawn(async move {
            if let Some(command) = write {
                let _ = drafts
                    .commands
                    .command_with_composer_lease(drafts.generation, id, command)
                    .await;
            }
            let _ = drafts
                .conn
                .release_composer_draft_lease(drafts.generation, id);
        });
    }
}

impl Drop for DraftLease {
    fn drop(&mut self) {
        if self.open {
            let (drafts, id) = (self.drafts.clone(), self.id);
            self.drafts.runtime.spawn(async move {
                let _ = drafts
                    .conn
                    .release_composer_draft_lease(drafts.generation, id);
            });
        }
    }
}

pub use koushi_core::local_upload::{
    MAX_LOCAL_UPLOAD_FILE_BYTES, MAX_LOCAL_UPLOAD_FILES, MAX_LOCAL_UPLOAD_TOTAL_BYTES,
};
