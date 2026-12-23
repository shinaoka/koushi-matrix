//! Composer drafts, submissions and uploads. Core owns the draft text and its
//! revisions; a composer holds a lease on its target so Core admits its writes.

use std::{path::PathBuf, sync::Arc};

use futures_channel::oneshot;
use koushi_core::{
    CommandSubmitError, CoreCommandHandle, CoreConnection,
    composer_draft_lifecycle::{ComposerDraftLeaseId, ComposerRendererGeneration},
    store::session_key_id_from_info,
};
use koushi_protocol::{
    AppCommand, CoreCommand, RequestId, SessionKeyId, TimelineCommand, TimelineKey, TimelineKind,
};
use koushi_state::{
    ComposerDocument, ComposerDraftRevision, ComposerTarget, SessionState, SubmissionId,
};

/// Why a send did not reach Core. The text is still the caller's to restore.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SendFailure {
    /// The composer's lease or the session no longer admits it.
    Refused,
    /// Core is shutting down.
    Closed,
}

/// The caption Core holds for a staged file.
fn staged_caption(
    state: &koushi_state::AppState,
    target: &ComposerTarget,
    staged_id: &str,
) -> Option<ComposerDocument> {
    let items = match (target, &state.thread) {
        (ComposerTarget::Main { .. }, _) => &state.timeline.staged_uploads,
        (
            ComposerTarget::Thread { .. },
            koushi_state::ThreadPaneState::Open { staged_uploads, .. },
        ) => staged_uploads,
        _ => return None,
    };
    let item = items.iter().find(|item| item.staged_id == staged_id)?;
    item.caption.clone()
}

fn stored_revision(
    state: &koushi_state::AppState,
    target: &ComposerTarget,
) -> ComposerDraftRevision {
    match target {
        ComposerTarget::Main { room_id } => state.composer_drafts.room_revision(room_id),
        ComposerTarget::Thread {
            room_id,
            root_event_id,
        } => state
            .composer_drafts
            .thread_revision(room_id, root_event_id),
    }
}

/// Core's reason goes to the log: these errors name a kind, never content.
fn refused(step: &str, error: impl std::fmt::Debug) -> SendFailure {
    eprintln!("[koushi] gpui.staged_send step={step} error={error:?}");
    SendFailure::Refused
}

impl From<CommandSubmitError> for SendFailure {
    fn from(error: CommandSubmitError) -> Self {
        match error {
            CommandSubmitError::RuntimeClosed => Self::Closed,
            _ => Self::Refused,
        }
    }
}

/// The draft as the timeline will draw it once sent: Core builds it with the
/// send path's own builder (#2341), so the preview cannot drift from the
/// message.
pub fn render_preview(
    document: ComposerDocument,
    state: &koushi_state::AppState,
    room_id: &str,
) -> koushi_protocol::event::ComposerPreview {
    koushi_core::timeline::render_composer_preview_for_state(document, state, Some(room_id))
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
    /// The connection Core's upload staging runs on (its calls need `&mut`
    /// and a view of events). It is attached when the first file is staged and
    /// dropped when the staging is sent, cancelled or cleared, so Core's event
    /// queue is not held for the life of the app. The lock is only ever held
    /// inside spawned tasks.
    pub(crate) staging: Arc<tokio::sync::Mutex<Option<CoreConnection>>>,
    pub(crate) attach: crate::Attach,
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

    /// Stores clipboard image bytes in a private file the upload can read.
    pub fn stash_image(&self, bytes: &[u8], extension: &str) -> std::io::Result<PathBuf> {
        crate::accounts::private_dir(&self.paste_dir)?;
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
    /// Drops the assistant marker of this target's draft; the text stays.
    pub fn dismiss_assistant_marker(&self) -> RequestId {
        let request_id = self.drafts.conn.next_request_id();
        let command = CoreCommand::App(AppCommand::DismissAssistantDraftMarker {
            request_id,
            expected_account: self.account.clone(),
            target: self.target.clone(),
        });
        let commands = self.drafts.commands.clone();
        self.drafts.runtime.spawn(async move {
            let _ = commands.command(command).await;
        });
        request_id
    }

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

    /// Schedules the draft to send at `send_at_ms` (milliseconds since the Unix
    /// epoch). Core accepts it on the same terms as a send: `revision` must be
    /// newer than anything written, and the draft is settled once accepted.
    pub fn schedule(
        &self,
        document: ComposerDocument,
        send_at_ms: u64,
        revision: ComposerDraftRevision,
    ) -> (RequestId, oneshot::Receiver<Result<(), SendFailure>>) {
        let request_id = self.drafts.conn.next_request_id();
        let (room_id, thread_root_event_id) = match &self.target {
            ComposerTarget::Main { room_id } => (room_id.clone(), None),
            ComposerTarget::Thread {
                room_id,
                root_event_id,
            } => (room_id.clone(), Some(root_event_id.clone())),
        };
        let command = CoreCommand::App(AppCommand::ScheduleSend {
            request_id,
            expected_account: self.account.clone(),
            room_id,
            thread_root_event_id,
            document,
            send_at_ms,
            draft_revision: revision,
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

/// Why a staging operation did not happen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StageFailure {
    /// A file could not be read.
    Read,
    /// Core refused: the target is not open, or the batch is too large.
    Refused(koushi_core::media_staging::MediaStagingError),
    /// Core is shutting down.
    Closed,
}

/// The image types Core prepares for upload (compression applies to them);
/// anything else is a plain file.
fn mime_of(path: &std::path::Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "avif" | "heic" | "heif" => "image/avif",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "json" => "application/json",
        "zip" => "application/zip",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    }
}

type StagingSlot = tokio::sync::Mutex<Option<CoreConnection>>;

/// The staging connection, attached on first use.
fn staging_connection<'a>(
    attach: &crate::Attach,
    slot: &'a mut Option<CoreConnection>,
) -> Option<&'a mut CoreConnection> {
    if slot.is_none() {
        *slot = attach();
    }
    slot.as_mut()
}

impl Drafts {
    /// Runs `call` on the staging connection, in a task of its own. With
    /// `release` the connection is dropped afterwards.
    fn staging_task<R: Send + 'static>(
        &self,
        release: bool,
        call: impl for<'a> FnOnce(
            &'a mut CoreConnection,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = R> + Send + 'a>>
        + Send
        + 'static,
        done: impl FnOnce(Option<R>) + Send + 'static,
    ) {
        let (staging, attach): (Arc<StagingSlot>, _) =
            (Arc::clone(&self.staging), Arc::clone(&self.attach));
        self.runtime.spawn(async move {
            let mut slot = staging.lock().await;
            let result = match staging_connection(&attach, &mut slot) {
                Some(conn) => Some(call(conn).await),
                None => None,
            };
            if release {
                *slot = None;
            }
            drop(slot);
            done(result);
        });
    }

    /// Hands local files to Core's staging, which prepares them (and the
    /// compressed variants of images) off the UI thread. `existing` is the
    /// number of positions already used. Files in `temporary` are deleted once
    /// read.
    pub fn stage_files(
        &self,
        target: ComposerTarget,
        existing: usize,
        files: Vec<(String, PathBuf)>,
        temporary: Vec<PathBuf>,
        caption: Option<ComposerDocument>,
    ) -> oneshot::Receiver<Result<(), StageFailure>> {
        let (tx, rx) = oneshot::channel();
        let this = self.clone();
        self.runtime.spawn(async move {
            let read = tokio::task::spawn_blocking(move || {
                let mut items = Vec::new();
                for (index, (staged_id, path)) in files.into_iter().enumerate() {
                    let bytes = std::fs::read(&path).map_err(|_| StageFailure::Read)?;
                    items.push(koushi_core::media_preparation::StageUploadBytesInput {
                        staged_id,
                        position: (existing + index + 1) as u64,
                        filename: path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "attachment".to_owned()),
                        mime_type: mime_of(&path).to_owned(),
                        bytes,
                    });
                }
                Ok::<_, StageFailure>(items)
            })
            .await;
            for path in temporary {
                let _ = std::fs::remove_file(path);
            }
            match read {
                Ok(Ok(items)) => this.staging_task(
                    false,
                    move |conn| Box::pin(conn.stage_upload_bytes(target, items, caption)),
                    move |result| {
                        let _ = tx.send(match result {
                            Some(Ok(_)) => Ok(()),
                            Some(Err(error)) => Err(StageFailure::Refused(error)),
                            None => Err(StageFailure::Closed),
                        });
                    },
                ),
                Ok(Err(failure)) => {
                    let _ = tx.send(Err(failure));
                }
                Err(_) => {
                    let _ = tx.send(Err(StageFailure::Read));
                }
            }
        });
        rx
    }

    pub fn update_staged_caption(
        &self,
        target: ComposerTarget,
        staged_id: String,
        caption: Option<ComposerDocument>,
    ) {
        self.staging_task(
            false,
            move |conn| Box::pin(conn.update_staged_upload_caption(target, staged_id, caption)),
            |_| {},
        );
    }

    pub fn update_staged_compression(
        &self,
        target: ComposerTarget,
        staged_id: String,
        choice: koushi_state::StagedUploadCompressionChoice,
    ) {
        self.staging_task(
            false,
            move |conn| Box::pin(conn.update_staged_upload_compression(target, staged_id, choice)),
            |_| {},
        );
    }

    /// Chooses how an image is resized before it is uploaded.
    pub fn select_staged_output(
        &self,
        target: ComposerTarget,
        staged_id: String,
        selection: koushi_state::StagedUploadOutputSelection,
    ) {
        self.staging_task(
            false,
            move |conn| Box::pin(conn.select_staged_upload_output(target, staged_id, selection)),
            |_| {},
        );
    }

    /// Sends the image as it is, without compression.
    pub fn use_original_staged(&self, target: ComposerTarget, staged_id: String) {
        self.staging_task(
            false,
            move |conn| Box::pin(conn.use_original_staged_upload(target, staged_id)),
            |_| {},
        );
    }

    /// Prepares the item again after a failure.
    pub fn retry_staged(&self, target: ComposerTarget, staged_id: String) {
        self.staging_task(
            false,
            move |conn| Box::pin(conn.retry_staged_upload_preparation(target, staged_id)),
            |_| {},
        );
    }

    /// The bytes of a prepared output, for a thumbnail.
    pub fn staged_preview(
        &self,
        target: ComposerTarget,
        staged_id: String,
        variant_id: String,
    ) -> oneshot::Receiver<Option<Vec<u8>>> {
        let (tx, rx) = oneshot::channel();
        self.staging_task(
            false,
            move |conn| Box::pin(conn.prepared_upload_preview(target, staged_id, variant_id)),
            move |result| {
                let _ = tx.send(result.and_then(Result::ok));
            },
        );
        rx
    }

    /// Drops every staged file of `target`, the bytes Core prepared for them
    /// and the staging connection.
    pub fn clear_staging(&self, target: ComposerTarget) {
        self.staging_task(
            true,
            move |conn| Box::pin(conn.clear_upload_staging(target)),
            |_| {},
        );
    }

    /// Keeps only `items` staged (removing one file keeps the rest).
    pub fn set_staged_items(
        &self,
        target: ComposerTarget,
        items: Vec<koushi_state::StagedUploadItem>,
    ) -> RequestId {
        let request_id = self.conn.next_request_id();
        let commands = self.commands.clone();
        self.runtime.spawn(async move {
            let _ = commands
                .command(CoreCommand::App(AppCommand::SetUploadStaging {
                    request_id,
                    target,
                    items,
                }))
                .await;
        });
        request_id
    }
}

impl DraftLease {
    /// Sends the staged files of this lease's target. `captions` are written
    /// first, in one go, so the text the user sees is what is sent. Resolves
    /// to whether Core used the draft as the caption of a single file, so the
    /// composer drops its copy of the text. The staging connection is released
    /// once the files are sent.
    pub fn send_staged(
        &self,
        draft_document: Option<ComposerDocument>,
        captions: Vec<(String, Option<ComposerDocument>)>,
    ) -> oneshot::Receiver<Result<bool, SendFailure>> {
        let (tx, rx) = oneshot::channel();
        let (generation, id) = (self.drafts.generation, self.id);
        let (account, target) = (self.account.clone(), self.target.clone());
        // The staging is empty after a send; the connection is let go with it.
        self.drafts.staging_task(
            true,
            move |conn| {
                Box::pin(async move {
                    for (staged_id, caption) in captions {
                        // Core waits for the state to change, so a caption that
                        // stays as it is must not be sent.
                        if staged_caption(&conn.snapshot(), &target, &staged_id) == caption {
                            continue;
                        }
                        conn.update_staged_upload_caption(target.clone(), staged_id, caption)
                            .await
                            .map_err(|error| refused("caption", error))?;
                    }
                    // The draft Core holds now: a send against an older one is
                    // refused. The composer writes none while files go out.
                    let revision = stored_revision(&conn.snapshot(), &target);
                    conn.send_prepared_uploads(
                        account,
                        generation,
                        id,
                        target,
                        revision,
                        draft_document,
                    )
                    .await
                    .map(|sent| sent.consumed_draft)
                    .map_err(|error| refused("send", error))
                })
            },
            move |result| {
                let _ = tx.send(result.unwrap_or(Err(SendFailure::Closed)));
            },
        );
        rx
    }
}

pub use koushi_core::local_upload::{
    MAX_LOCAL_UPLOAD_FILE_BYTES, MAX_LOCAL_UPLOAD_FILES, MAX_LOCAL_UPLOAD_TOTAL_BYTES,
};
