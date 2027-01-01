//! The message composer of one timeline: text, mentions, attachments, reply
//! and edit modes, typing notices, and drafts kept by Core.

pub mod document;
pub mod field;
pub mod gif;
pub mod poll;
pub mod schedule;
mod send_blocked;
pub mod shortcode;
pub mod sticker;
mod upload_dialog;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::InputContent,
        menu::{DropdownMenu as _, PopupMenuItem},
        tooltip::Tooltip,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    account_key,
    drafts::{
        DraftLease, Drafts, MAX_LOCAL_UPLOAD_FILE_BYTES, MAX_LOCAL_UPLOAD_FILES,
        MAX_LOCAL_UPLOAD_TOTAL_BYTES, StageFailure, composer_target,
    },
    protocol::{
        AccountCommand, CoreCommand, CoreFailure, RequestId, TimelineEvent, TimelineFailureKind,
        TimelineItem, TimelineItemId, TimelineKey, TimelineKind,
    },
    state::{
        AppState, ComposerDocument, ComposerDraftRevision, ComposerTarget,
        MediaPreparationFailureKind, MentionSurface, StagedUploadFormatChoice, StagedUploadItem,
        StagedUploadKind, StagedUploadOutputSelection, StagedUploadPreparation,
        StagedUploadResizeChoice, ThreadPaneState, staged_uploads_are_sendable,
    },
};

use gpui_kit::prelude::FluentBuilder as _;

pub use field::Format;
use field::{FieldEvent, FieldOptions, MessageField};

use crate::{
    i18n::{t, tf, tn},
    store::{Store, StoreEvent},
};

const DRAFT_DEBOUNCE: Duration = Duration::from_millis(350);
const TYPING_RESEND: Duration = Duration::from_secs(4);
const TYPING_IDLE: Duration = Duration::from_secs(6);
/// The line above the input that shows typing and problems; it keeps its
/// height when empty so nothing moves when it fills.
const STATUS_HEIGHT: f32 = 20.;

/// Core's reasons for refusing a send that earn their own sentence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Refusal {
    SlashCommand,
    SecureBackup,
}

fn refusal_of(kind: TimelineFailureKind) -> Option<Refusal> {
    match kind {
        TimelineFailureKind::UnsupportedSlashCommand => Some(Refusal::SlashCommand),
        TimelineFailureKind::SecureBackupRequired => Some(Refusal::SecureBackup),
        _ => None,
    }
}

pub enum ComposerMode {
    Message,
    Reply(TimelineItem),
    Edit(TimelineItem),
}

pub enum ComposerEvent {
    /// Up arrow in an empty composer: the owner should edit the user's last message.
    EditLast,
}

/// A plain Escape that closed nothing in the composer: the owner may close
/// the thread pane.
pub struct DismissRequested;

/// What the composer keeps for one file Core has staged: the caption the user
/// is typing and the thumbnail it decoded. Everything else is Core's state.
struct StagedView {
    caption: Entity<MessageField>,
    thumb: Thumb,
    /// The picture is shown in its own size instead of fitted.
    actual_size: bool,
    _events: Subscription,
}

enum Thumb {
    /// Not asked for yet.
    None,
    Asked,
    Ready(Arc<RenderImage>),
    /// The bytes are not a picture this app can draw.
    Failed,
}

/// A send whose text must come back if it fails.
struct InFlight {
    request: RequestId,
    document: ComposerDocument,
    mode: ComposerMode,
}

pub struct Composer {
    store: Entity<Store>,
    key: TimelineKey,
    target: Option<ComposerTarget>,
    /// Where the message is written.
    field: Entity<MessageField>,
    mode: ComposerMode,
    /// The text that was in the input when an edit began.
    stashed: Option<InputContent>,
    drafts: Option<Drafts>,
    lease: Option<DraftLease>,
    /// The newest draft revision this composer wrote.
    revision: ComposerDraftRevision,
    hydrated: bool,
    touched: bool,
    unsaved: Option<ComposerDocument>,
    flush_task: Option<Task<()>>,
    typing: Option<Instant>,
    typing_task: Option<Task<()>>,
    notice: Option<SharedString>,
    /// Why Core refused the send that is being put back, if it said.
    refusal: Option<Refusal>,
    /// The refusal was the Secure Backup one: its actions are shown.
    secure_backup_refused: bool,
    /// A look at Secure Backup was asked for a moment ago.
    rechecking: Option<Task<()>>,
    in_flight: Option<InFlight>,
    /// Per staged file, by Core's staged id.
    staged: HashMap<String, StagedView>,
    /// Tells the captions of this composer apart.
    caption_seq: usize,
    /// Ids and positions of files this composer asked Core to stage.
    staged_seq: u64,
    /// Staging calls that have not answered yet.
    staging_pending: usize,
    /// The staged files are on their way out.
    sending_staged: bool,
    upload_dialog: Option<Entity<upload_dialog::UploadDialog>>,
    /// The user closed the dialog; Core has yet to let go of the files.
    upload_dismissed: bool,
    /// True while external files are dragged over the composer.
    file_drag_over: bool,
    submit_attempts: usize,
    /// A GIF chosen in the picker, waiting to be sent with the message.
    gif: Option<gif::Pending>,
    _subscriptions: Vec<Subscription>,
}

/// Whose names `@` offers in the message of `key`, and in its captions.
fn surface_of(key: &TimelineKey) -> MentionSurface {
    match key.kind {
        TimelineKind::Thread { .. } => MentionSurface::Thread,
        _ => MentionSurface::Main,
    }
}

impl EventEmitter<ComposerEvent> for Composer {}
impl EventEmitter<DismissRequested> for Composer {}

fn plural_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [a] => tf("timeline.typingOne", &[("user", a)]).to_string(),
        many => tn("timeline.typingMany", many.len() as u64).to_string(),
    }
}

impl Composer {
    pub fn new(
        store: Entity<Store>,
        key: TimelineKey,
        placeholder: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| {
            MessageField::new(
                store.clone(),
                FieldOptions {
                    index: 0,
                    room_id: key.room_id().to_owned(),
                    surface: surface_of(&key),
                    placeholder,
                    rows: (3, 10),
                    files: true,
                    report_keys: true,
                },
                window,
                cx,
            )
        });
        let field_sub = cx.subscribe_in(&field, window, Self::on_field);
        let field_drawn = cx.observe(&field, |_, _, cx| cx.notify());
        let store_sub = cx.observe_in(&store, window, |this, _, window, cx| {
            if this.send_admitted(cx) {
                this.secure_backup_refused = false;
            }
            this.hydrate(window, cx);
            this.sync_staged(window, cx);
            cx.notify();
        });
        let failed_sub = cx.subscribe_in(&store, window, |this, _, event, window, cx| {
            let (request_id, kind) = match event {
                StoreEvent::Failed {
                    request_id,
                    failure: CoreFailure::TimelineOperationFailed { kind },
                } => (request_id, Some(*kind)),
                StoreEvent::Failed { request_id, .. } => (request_id, None),
                StoreEvent::Timeline(TimelineEvent::SubmissionRejected {
                    request_id,
                    kind,
                    ..
                }) => (request_id, Some(*kind)),
                _ => return,
            };
            if this
                .in_flight
                .as_ref()
                .is_some_and(|f| f.request == *request_id)
            {
                this.refusal = kind.and_then(refusal_of);
                this.restore_failed(window, cx);
            }
        });
        let drafts = store.read(cx).bridge().drafts();
        let mut this = Self {
            target: composer_target(&key),
            store,
            key,
            field,
            mode: ComposerMode::Message,
            stashed: None,
            drafts,
            lease: None,
            revision: ComposerDraftRevision::ZERO,
            hydrated: false,
            touched: false,
            unsaved: None,
            flush_task: None,
            typing: None,
            typing_task: None,
            notice: None,
            refusal: None,
            secure_backup_refused: false,
            rechecking: None,
            in_flight: None,
            staged: HashMap::new(),
            caption_seq: 0,
            staged_seq: 0,
            staging_pending: 0,
            sending_staged: false,
            upload_dialog: None,
            upload_dismissed: false,
            file_drag_over: false,
            submit_attempts: 0,
            gif: None,
            _subscriptions: vec![field_sub, field_drawn, store_sub, failed_sub],
        };
        this.hydrate(window, cx);
        this.sync_staged(window, cx);
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| field.focus(window, cx));
    }

    /// How many times Enter asked to send, whether or not anything was sent.
    pub fn submit_attempts(&self) -> usize {
        self.submit_attempts
    }

    /// Whether the text input holds the keyboard focus.
    pub fn input_focused(&self, window: &Window, cx: &App) -> bool {
        self.field.read(cx).is_focused(window, cx)
    }

    /// Whether an IME composition is open: its keys belong to the IME.
    pub fn is_composing(&self, cx: &App) -> bool {
        self.field.read(cx).is_composing(cx)
    }

    /// Types text as if the user had, for a character that arrived before the
    /// input had the focus.
    pub fn type_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.field
            .update(cx, |field, cx| field.insert(text.to_owned(), window, cx));
    }

    pub fn attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.send_admitted(cx) {
            self.browse(window, cx);
        }
    }

    /// How many files passed the limits and were meant for Core's staging.
    pub fn files_handed_to_staging(&self) -> u64 {
        self.staged_seq
    }

    /// The problem line above the input, if any.
    pub fn notice(&self) -> Option<SharedString> {
        self.notice.clone()
    }

    /// Where the message is written.
    pub fn field(&self) -> &Entity<MessageField> {
        &self.field
    }

    pub fn text(&self, cx: &App) -> String {
        self.field.read(cx).text(cx)
    }

    pub fn reply_to(&mut self, item: TimelineItem, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_edit(window, cx);
        self.set_mode(ComposerMode::Reply(item), cx);
        self.focus(window, cx);
        cx.notify();
    }

    pub fn edit(&mut self, item: TimelineItem, window: &mut Window, cx: &mut Context<Self>) {
        let TimelineItemId::Event { .. } = item.id else {
            return;
        };
        if self.stashed.is_none() {
            self.stashed = Some(self.field.read(cx).content(cx));
        }
        let content = match &item.actions.editable_document {
            Some(document) => document::to_content(document),
            None => InputContent::new(item.body.clone().unwrap_or_default()),
        };
        self.set_mode(ComposerMode::Edit(item), cx);
        self.set_content(content, window, cx);
        self.focus(window, cx);
        cx.notify();
    }

    fn set_content(&mut self, content: InputContent, window: &mut Window, cx: &mut Context<Self>) {
        self.field
            .update(cx, |field, cx| field.set_content(content, window, cx));
    }

    /// Puts back what the input held before an edit began.
    fn leave_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.mode, ComposerMode::Edit(_)) {
            let content = self.stashed.take().unwrap_or_else(|| InputContent::new(""));
            self.set_content(content, window, cx);
            self.set_mode(ComposerMode::Message, cx);
        }
    }

    fn cancel_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_edit(window, cx);
        self.set_mode(ComposerMode::Message, cx);
        cx.notify();
    }

    fn editing(&self) -> bool {
        matches!(self.mode, ComposerMode::Edit(_))
    }

    /// Changes what sending does, and returns what it did before.
    fn set_mode(&mut self, mode: ComposerMode, cx: &mut Context<Self>) -> ComposerMode {
        let surface = match mode {
            ComposerMode::Edit(_) => MentionSurface::Edit,
            _ => surface_of(&self.key),
        };
        self.field.update(cx, |field, _| field.set_surface(surface));
        std::mem::replace(&mut self.mode, mode)
    }

    fn on_field(
        &mut self,
        _: &Entity<MessageField>,
        event: &FieldEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            FieldEvent::Changed => self.changed(cx),
            FieldEvent::Submit => self.submit(window, cx),
            FieldEvent::Files { paths, temporary } => self.add_paths(paths.clone(), *temporary, cx),
            // The composer's fields take files, so this never reaches it.
            FieldEvent::FilesRefused => {}
            FieldEvent::Escape if self.mode_is_active() => self.cancel_mode(window, cx),
            FieldEvent::Escape => cx.emit(DismissRequested),
            FieldEvent::Up => {
                if !self.mode_is_active() && self.staged_items(cx).is_empty() {
                    cx.emit(ComposerEvent::EditLast);
                }
            }
        }
    }

    fn stored_draft(&self, cx: &App) -> (Option<ComposerDocument>, ComposerDraftRevision) {
        let state = self.store.read(cx).state();
        let drafts = &state.composer_drafts;
        match &self.target {
            Some(ComposerTarget::Main { room_id }) => (
                drafts.rooms.get(room_id).cloned(),
                drafts.room_revision(room_id),
            ),
            Some(ComposerTarget::Thread {
                room_id,
                root_event_id,
            }) => (
                drafts
                    .threads
                    .get(room_id)
                    .and_then(|threads| threads.get(root_event_id))
                    .cloned(),
                drafts.thread_revision(room_id, root_event_id),
            ),
            None => (None, ComposerDraftRevision::ZERO),
        }
    }

    fn next_revision(&self, cx: &App) -> ComposerDraftRevision {
        let stored = self.stored_draft(cx).1;
        ComposerDraftRevision::checked_successor(stored, self.revision).unwrap_or(self.revision)
    }

    fn ensure_lease(&mut self) -> bool {
        if self.lease.is_none()
            && let (Some(drafts), Some(target)) = (&self.drafts, &self.target)
        {
            self.lease = drafts.acquire(target.clone());
        }
        self.lease.is_some()
    }

    /// Shows the draft Core holds, once, unless the user has already typed.
    fn hydrate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.hydrated {
            return;
        }
        let leased = self.ensure_lease();
        let (document, revision) = self.stored_draft(cx);
        if let Some(document) = document
            && !document.is_empty()
        {
            if !self.touched {
                self.set_content(document::to_content(&document), window, cx);
            }
            self.revision = revision;
            self.hydrated = true;
        } else if leased {
            self.hydrated = true;
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.touched = true;
        self.notice = None;
        let document = self.field.read(cx).document(cx);
        if !self.editing() {
            self.unsaved = Some(document.clone());
            self.flush_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DRAFT_DEBOUNCE).await;
                this.update(cx, |this, cx| this.flush_draft(cx)).ok();
            }));
            self.update_typing(!document.is_empty(), cx);
        }
        cx.notify();
    }

    fn flush_draft(&mut self, cx: &mut Context<Self>) {
        if self.sending_staged {
            // Core settles the send against the draft it holds. What is typed
            // meanwhile is written when the files are out.
            return;
        }
        let Some(document) = self.unsaved.take() else {
            return;
        };
        if !self.ensure_lease() {
            self.unsaved = Some(document);
            return;
        }
        let revision = self.next_revision(cx);
        self.revision = revision;
        if let Some(lease) = &self.lease {
            lease.write(document, revision);
        }
    }

    fn update_typing(&mut self, typing: bool, cx: &mut Context<Self>) {
        if !typing {
            self.stop_typing(cx);
            return;
        }
        if self.typing.is_none_or(|at| at.elapsed() >= TYPING_RESEND) {
            self.typing = Some(Instant::now());
            self.store
                .read(cx)
                .bridge()
                .set_typing(self.key.clone(), true);
        }
        self.typing_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING_IDLE).await;
            this.update(cx, |this, cx| this.stop_typing(cx)).ok();
        }));
    }

    fn stop_typing(&mut self, cx: &mut Context<Self>) {
        self.typing_task = None;
        if self.typing.take().is_some() {
            self.store
                .read(cx)
                .bridge()
                .set_typing(self.key.clone(), false);
        }
    }

    fn mode_is_active(&self) -> bool {
        !matches!(self.mode, ComposerMode::Message)
    }

    fn send_admitted(&self, cx: &App) -> bool {
        self.store
            .read(cx)
            .state()
            .conversation_access()
            .send_admitted
    }

    fn can_send(&self, cx: &App) -> bool {
        let has_content =
            !self.field.read(cx).document(cx).is_empty() || self.pending_gif().is_some();
        self.send_admitted(cx) && has_content
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submit_attempts += 1;
        if !self.send_admitted(cx) {
            self.notice = Some(t("composer.sendBlockedSecureBackup"));
            cx.notify();
            return;
        }
        let mut document = self.field.read(cx).document(cx);
        let gif = self
            .pending_gif()
            .map(|pending| pending.gif.media_url.clone());
        if document.is_empty() && gif.is_none() {
            return;
        }
        if let Some(url) = gif {
            document = gif::document_with_gif(&document, &url);
            self.clear_gif(cx);
        }
        self.notice = None;
        self.secure_backup_refused = false;
        if let ComposerMode::Edit(item) = &self.mode {
            let TimelineItemId::Event { event_id } = &item.id else {
                return;
            };
            let (key, event_id) = (self.key.clone(), event_id.clone());
            let request =
                self.store
                    .read(cx)
                    .bridge()
                    .edit_message(key, event_id, document.clone());
            self.store
                .update(cx, |s, _| s.watch(request, "edit the message"));
            let mode = self.set_mode(ComposerMode::Message, cx);
            self.in_flight = Some(InFlight {
                request,
                document,
                mode,
            });
            let content = self.stashed.take().unwrap_or_else(|| InputContent::new(""));
            self.set_content(content, window, cx);
            cx.notify();
            return;
        }
        let in_reply_to = match &self.mode {
            ComposerMode::Reply(TimelineItem {
                id: TimelineItemId::Event { event_id },
                ..
            }) => Some(event_id.clone()),
            _ => None,
        };
        let revision = self.next_revision(cx);
        let key = self.key.clone();
        let sent = if self.ensure_lease() {
            self.lease.as_ref().map(|lease| {
                lease.submit(key.clone(), document.clone(), revision, in_reply_to.clone())
            })
        } else {
            None
        };
        let request = match sent {
            Some((request, done)) => {
                self.revision = revision;
                cx.spawn_in(window, async move |this, cx| {
                    if !matches!(done.await, Ok(Ok(()))) {
                        this.update_in(cx, |this, window, cx| this.restore_failed(window, cx))
                            .ok();
                    }
                })
                .detach();
                request
            }
            // No draft lease (Core has not opened the room yet): send directly;
            // the stored draft is cleared by the next edit.
            None => self
                .store
                .read(cx)
                .bridge()
                .send_message(key, document.clone(), in_reply_to),
        };
        self.store
            .update(cx, |s, _| s.watch(request, "send the message"));
        self.unsaved = None;
        self.flush_task = None;
        self.stop_typing(cx);
        let mode = self.set_mode(ComposerMode::Message, cx);
        self.in_flight = Some(InFlight {
            request,
            document,
            mode,
        });
        self.set_content(InputContent::new(""), window, cx);
        cx.notify();
    }

    /// Whether Core has this composer's room or thread open, which staging
    /// needs.
    fn target_open(&self, cx: &App) -> bool {
        let state = self.store.read(cx).state();
        match &self.key.kind {
            TimelineKind::Room { room_id } => {
                state.timeline.room_id.as_deref() == Some(room_id.as_str())
            }
            TimelineKind::Thread {
                room_id,
                root_event_id,
            } => matches!(
                &state.thread,
                ThreadPaneState::Open { room_id: r, root_event_id: e, .. }
                    if r == room_id && e == root_event_id
            ),
            TimelineKind::Focused { .. } => false,
        }
    }

    /// The files Core has staged for this composer's room or thread.
    fn staged_items(&self, cx: &App) -> Vec<StagedUploadItem> {
        let state = self.store.read(cx).state();
        match &self.key.kind {
            TimelineKind::Room { room_id } => {
                if state.timeline.room_id.as_deref() == Some(room_id.as_str()) {
                    state.timeline.staged_uploads.clone()
                } else {
                    Vec::new()
                }
            }
            TimelineKind::Thread {
                room_id,
                root_event_id,
            } => match &state.thread {
                ThreadPaneState::Open {
                    room_id: open_room,
                    root_event_id: open_root,
                    staged_uploads,
                    ..
                } if open_room == room_id && open_root == root_event_id => staged_uploads.clone(),
                _ => Vec::new(),
            },
            TimelineKind::Focused { .. } => Vec::new(),
        }
    }

    /// Keeps the per-file views in step with Core's staged list: a caption box
    /// for each new file, a thumbnail asked for once a picture is prepared, and
    /// nothing for files that are gone.
    fn sync_staged(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_staged_views(window, cx);
        self.sync_upload_dialog(window, cx);
    }

    fn sync_staged_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.staged_items(cx);
        self.staged
            .retain(|id, _| items.iter().any(|item| &item.staged_id == id));
        for item in &items {
            if !self.staged.contains_key(&item.staged_id) {
                self.caption_seq += 1;
                let filename = upload_dialog::display_filename(&item.filename);
                let options = FieldOptions {
                    index: self.caption_seq,
                    room_id: self.key.room_id().to_owned(),
                    surface: surface_of(&self.key),
                    placeholder: tf("upload.captionForFile", &[("filename", filename.as_ref())]),
                    rows: (2, 5),
                    files: true,
                    report_keys: false,
                };
                let caption =
                    cx.new(|cx| MessageField::new(self.store.clone(), options, window, cx));
                if let Some(document) = &item.caption {
                    let content = document::to_content(document);
                    caption.update(cx, |field, cx| field.set_content(content, window, cx));
                }
                let events =
                    cx.subscribe_in(&caption, window, |this, _, event, window, cx| match event {
                        FieldEvent::Submit => this.send_attachments(window, cx),
                        FieldEvent::Files { paths, temporary } => {
                            this.add_paths(paths.clone(), *temporary, cx)
                        }
                        _ => {}
                    });
                self.staged.insert(
                    item.staged_id.clone(),
                    StagedView {
                        caption,
                        thumb: Thumb::None,
                        actual_size: false,
                        _events: events,
                    },
                );
            }
            let (Some(target), Some(drafts)) = (self.target.clone(), self.drafts.clone()) else {
                continue;
            };
            let StagedUploadPreparation::Ready {
                variants,
                selected,
                pending: None,
                ..
            } = &item.preparation
            else {
                continue;
            };
            if !matches!(item.kind, StagedUploadKind::Image { .. }) {
                continue;
            }
            let Some(view) = self.staged.get_mut(&item.staged_id) else {
                continue;
            };
            if !matches!(view.thumb, Thumb::None) {
                continue;
            }
            let Some(variant) = variants
                .iter()
                .find(|v| v.resize == selected.resize && v.format_choice == selected.format)
                .or_else(|| variants.first())
            else {
                continue;
            };
            view.thumb = Thumb::Asked;
            let id = item.staged_id.clone();
            let bytes = drafts.staged_preview(target, id.clone(), variant.variant_id.clone());
            cx.spawn(async move |this, cx| {
                let image = match bytes.await {
                    Ok(Some(bytes)) => this
                        .update(cx, |_, cx| {
                            let format = crate::format::image(None, &bytes);
                            Image::from_bytes(format, bytes)
                                .to_image_data(cx.svg_renderer())
                                .ok()
                        })
                        .ok()
                        .flatten(),
                    _ => None,
                };
                this.update(cx, |this, cx| {
                    if let Some(view) = this.staged.get_mut(&id) {
                        view.thumb = match image {
                            Some(image) => Thumb::Ready(image),
                            None => Thumb::Failed,
                        };
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    /// Sends the staged files with their captions. The text in the message
    /// input is a message of its own and stays where it is.
    fn submit_staged(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ensure_lease() {
            self.notice = Some(t("timeline.notSent"));
            cx.notify();
            return;
        }
        let captions: Vec<(String, Option<ComposerDocument>)> = self
            .staged_items(cx)
            .iter()
            .map(|item| {
                let caption = self
                    .staged
                    .get(&item.staged_id)
                    .map(|view| view.caption.read(cx).document(cx))
                    .filter(|caption| !caption.is_empty());
                (item.staged_id.clone(), caption)
            })
            .collect();
        let Some(lease) = self.lease.as_ref() else {
            return;
        };
        let done = lease.send_staged(None, captions);
        self.sending_staged = true;
        self.notice = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            this.update(cx, |this, cx| {
                this.sending_staged = false;
                this.flush_draft(cx);
                if !matches!(result, Ok(Ok(_))) {
                    // The files are still staged: nothing is lost, the user
                    // can try again.
                    this.notice = Some(t("timeline.notSent"));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// A send did not go out: the text goes back into the input.
    fn restore_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sent) = self.in_flight.take() else {
            return;
        };
        if self.field.read(cx).is_empty(cx) {
            if matches!(sent.mode, ComposerMode::Edit(_)) {
                self.stashed = Some(InputContent::new(""));
            }
            self.set_content(document::to_content(&sent.document), window, cx);
            self.set_mode(sent.mode, cx);
            self.unsaved = Some(sent.document);
        }
        self.notice = Some(match self.refusal.take() {
            Some(Refusal::SlashCommand) => t("composer.slashCommandUnavailable"),
            Some(Refusal::SecureBackup) => {
                self.secure_backup_refused = true;
                t("composer.sendBlockedSecureBackup")
            }
            None => t("timeline.notSentTextKept"),
        });
        cx.notify();
    }

    /// Hands `paths` to Core's staging, after the limits that spare the user
    /// a long read of a file Core would refuse anyway.
    fn add_paths(&mut self, paths: Vec<PathBuf>, temporary: bool, cx: &mut Context<Self>) {
        let (Some(drafts), Some(target)) = (self.drafts.clone(), self.target.clone()) else {
            return;
        };
        // #2882: captured before the files are read, so a slow read cannot
        // capture a newer composer state than the one the user attached from.
        // Core owns the caption rule.
        let caption = self.field.read(cx).document(cx);
        let staged = self.staged_items(cx);
        let mut count = staged.len();
        let mut total: u64 = staged.iter().map(|item| item.byte_count).sum();
        let mut accepted: Vec<(String, PathBuf)> = Vec::new();
        for path in paths {
            let size = match std::fs::metadata(&path) {
                Ok(m) if m.is_file() => m.len(),
                Ok(_) => {
                    self.notice = Some(t("upload.preparationFailure.unsupported"));
                    continue;
                }
                Err(_) => {
                    self.notice = Some(t("upload.preparationFailed"));
                    continue;
                }
            };
            let message = if size == 0 {
                Some(t("upload.preparationFailure.empty"))
            } else if size > MAX_LOCAL_UPLOAD_FILE_BYTES {
                let size = crate::format::size(size);
                let limit = crate::format::size(MAX_LOCAL_UPLOAD_FILE_BYTES);
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                Some(tf(
                    "upload.fileTooLarge",
                    &[("name", &name), ("size", &size), ("limit", &limit)],
                ))
            } else if total + size > MAX_LOCAL_UPLOAD_TOTAL_BYTES {
                let limit = crate::format::size(MAX_LOCAL_UPLOAD_TOTAL_BYTES);
                Some(tf("upload.totalTooLarge", &[("limit", &limit)]))
            } else if count >= MAX_LOCAL_UPLOAD_FILES {
                let count = MAX_LOCAL_UPLOAD_FILES.to_string();
                Some(tf("upload.tooManyFiles", &[("count", &count)]))
            } else {
                None
            };
            if let Some(message) = message {
                self.notice = Some(message);
                if temporary {
                    let _ = std::fs::remove_file(&path);
                }
                continue;
            }
            self.notice = None;
            count += 1;
            total += size;
            self.staged_seq += 1;
            accepted.push((format!("gpui-{}", self.staged_seq), path));
        }
        if !accepted.is_empty() {
            self.upload_dismissed = false;
        }
        if !accepted.is_empty() && !self.target_open(cx) {
            // Core would refuse: its staging works on the room that is open.
            if temporary {
                for (_, path) in &accepted {
                    let _ = std::fs::remove_file(path);
                }
            }
            self.notice = Some(t("timeline.notSent"));
        } else if !accepted.is_empty() {
            let temporary_paths = if temporary {
                accepted.iter().map(|(_, path)| path.clone()).collect()
            } else {
                Vec::new()
            };
            // Positions follow the ids, so they stay unique across batches.
            let first = self.staged_seq - accepted.len() as u64;
            let done = drafts.stage_files(
                target,
                first as usize,
                accepted,
                temporary_paths,
                Some(caption),
            );
            self.staging_pending += 1;
            cx.spawn(async move |this, cx| {
                let result = done.await;
                this.update(cx, |this, cx| {
                    this.staging_pending = this.staging_pending.saturating_sub(1);
                    if !matches!(result, Ok(Ok(()))) {
                        this.notice = Some(match result {
                            Ok(Err(StageFailure::Read)) => t("upload.preparationFailed"),
                            _ => t("timeline.notSent"),
                        });
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    /// Drops one staged file. Core keeps the rest; with none left, it frees
    /// everything it prepared.
    fn remove_staged(&mut self, staged_id: &str, cx: &mut Context<Self>) {
        let (Some(drafts), Some(target)) = (self.drafts.clone(), self.target.clone()) else {
            return;
        };
        let remaining: Vec<StagedUploadItem> = self
            .staged_items(cx)
            .into_iter()
            .filter(|item| item.staged_id != staged_id)
            .collect();
        self.staged.remove(staged_id);
        if remaining.is_empty() {
            drafts.clear_staging(target);
        } else {
            drafts.set_staged_items(target, remaining);
        }
        cx.notify();
    }

    /// Cancels the staging: nothing is sent and Core frees what it prepared.
    fn clear_staged(&mut self, cx: &mut Context<Self>) {
        if let (Some(drafts), Some(target)) = (self.drafts.clone(), self.target.clone()) {
            drafts.clear_staging(target);
        }
        self.staged.clear();
        cx.notify();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A script cannot operate the system's file dialog.
        #[cfg(feature = "driver")]
        if let Some(paths) = std::env::var_os("KOUSHI_GPUI_PICK") {
            self.add_paths(std::env::split_paths(&paths).collect(), false, cx);
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                this.update(cx, |this, cx| this.add_paths(paths, false, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn typing_line(&self, cx: &App) -> Option<String> {
        if matches!(self.key.kind, TimelineKind::Thread { .. }) {
            return None;
        }
        let state = self.store.read(cx).state();
        let me = account_key(state).map(|a| a.0);
        let names: Vec<String> = state
            .live_signals
            .rooms
            .get(self.key.room_id())?
            .typing_users
            .iter()
            .filter(|user| Some(&user.user_id) != me.as_ref())
            .map(|user| {
                user.display_label.clone().unwrap_or_else(|| {
                    user.user_id
                        .trim_start_matches('@')
                        .split(':')
                        .next()
                        .unwrap_or_default()
                        .to_owned()
                })
            })
            .collect();
        (!names.is_empty()).then(|| plural_names(&names))
    }

    /// The assistant that wrote the draft in this composer, as Core marks it.
    fn assistant_client(&self, cx: &App) -> Option<String> {
        let state = self.store.read(cx).state();
        match &self.key.kind {
            TimelineKind::Room { room_id } => (state.timeline.room_id.as_deref()
                == Some(room_id.as_str()))
            .then(|| state.timeline.composer.assistant_draft.as_ref())
            .flatten()
            .map(|marker| marker.client_name.clone()),
            TimelineKind::Thread {
                room_id,
                root_event_id,
            } => match &state.thread {
                ThreadPaneState::Open {
                    room_id: r,
                    root_event_id: e,
                    composer,
                    ..
                } if r == room_id && e == root_event_id => composer
                    .assistant_draft
                    .as_ref()
                    .map(|marker| marker.client_name.clone()),
                _ => None,
            },
            TimelineKind::Focused { .. } => None,
        }
    }

    /// Hides the "drafted by" mark; the text stays.
    fn dismiss_assistant_marker(&mut self, cx: &mut Context<Self>) {
        if !self.ensure_lease() {
            return;
        }
        if let Some(lease) = &self.lease {
            let request = lease.dismiss_assistant_marker();
            self.store.update(cx, |s, _| {
                s.watch(request, t("composer.assistantDraftDismiss"))
            });
        }
    }

    fn assistant_marker(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let client = self.assistant_client(cx)?;
        let label = t("composer.assistantDraftDismiss");
        Some(
            h_flex()
                .id("assistant-draft")
                .test_support()
                .w_full()
                .min_w_0()
                .px_3()
                .py_1()
                .gap_2()
                .items_center()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(tf("composer.assistantDraftMarker", &[("client", &client)])),
                )
                .child(
                    Button::new("assistant-draft-dismiss")
                        .ghost()
                        .small()
                        .icon(IconName::Close)
                        .accessibility_label(label.clone())
                        .tooltip(label)
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_assistant_marker(cx))),
                ),
        )
    }

    /// Re-check and Settings, beside the Secure Backup notice.
    fn send_blocked_actions(&mut self, cx: &mut Context<Self>) -> Div {
        let gate = self.store.read(cx).state().secure_backup_gate.clone();
        let this = cx.weak_entity();
        let store = self.store.clone();
        send_blocked::actions(
            send_blocked::recheck_can_help(&gate),
            self.rechecking.is_some(),
            move |_, cx| {
                this.update(cx, |this, cx| this.recheck_backup(cx)).ok();
            },
            move |window, cx| {
                crate::settings::SettingsDialog::open_page(
                    store.clone(),
                    crate::settings::Page::Encryption,
                    window,
                    cx,
                );
            },
        )
        .px_3()
        .pb_1()
    }

    fn recheck_backup(&mut self, cx: &mut Context<Self>) {
        if self.rechecking.is_some() {
            return;
        }
        crate::settings::ui::send(&self.store, cx, t("sessionStatus.recheck"), |request_id| {
            CoreCommand::Account(AccountCommand::RetrySecureBackupInspection { request_id })
        });
        // A second command would make Core discard the look that is settling.
        self.rechecking = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            this.update(cx, |this, cx| {
                this.rechecking = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn mode_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (icon, title, who, item) = match &self.mode {
            ComposerMode::Message => return None,
            ComposerMode::Reply(item) => {
                let who = item
                    .sender_label
                    .clone()
                    .or_else(|| item.sender.clone())
                    .unwrap_or_default();
                (
                    IconName::Undo2,
                    t("composer.replying").to_string(),
                    Some(who),
                    item,
                )
            }
            ComposerMode::Edit(item) => (
                IconName::FileText,
                t("timeline.editMessage").to_string(),
                None,
                item,
            ),
        };
        let first_line = item
            .body
            .clone()
            .unwrap_or_default()
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned();
        let formulas = koushi_gpui_bridge::preview_formulas(
            &first_line,
            item.formatted.as_ref().map(|body| body.html.as_str()),
        );
        let snippet = match who {
            Some(who) if !who.is_empty() => format!("{who}: {first_line}"),
            _ => first_line.clone(),
        };
        let formulas = crate::preview::shifted(&formulas, snippet.len() - first_line.len());
        let cancel_label = if matches!(self.mode, ComposerMode::Edit(_)) {
            t("action.cancel")
        } else {
            t("composer.cancelReply")
        };
        let theme = cx.theme();
        Some(
            h_flex()
                .w_full()
                .flex_none()
                .gap_2()
                .items_center()
                .pl_2()
                .pr_1()
                .py_1()
                .min_h(px(32.))
                .rounded_t(px(7.))
                .bg(theme.muted)
                .border_b_1()
                .border_color(theme.border)
                .child(Icon::new(icon).size_4().text_color(theme.muted_foreground))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.primary)
                                .truncate()
                                .child(title),
                        )
                        .child(crate::preview::line(
                            &snippet,
                            &formulas,
                            12.,
                            theme.muted_foreground,
                        )),
                )
                .child(
                    Button::new("cancel-mode")
                        .ghost()
                        .small()
                        .icon(IconName::Close)
                        .tooltip(cancel_label)
                        .on_click(cx.listener(|this, _, window, cx| this.cancel_mode(window, cx))),
                )
                .into_any_element(),
        )
    }

    /// Runs `call` with the bridge's draft handle and this composer's target.
    fn with_staging(&mut self, cx: &mut Context<Self>, call: impl FnOnce(&Drafts, ComposerTarget)) {
        if let (Some(drafts), Some(target)) = (&self.drafts, &self.target) {
            call(drafts, target.clone());
        }
        cx.notify();
    }
}

impl Drop for Composer {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() {
            let last = self.unsaved.take().map(|document| {
                let revision = ComposerDraftRevision::checked_successor(
                    self.revision,
                    ComposerDraftRevision::ZERO,
                )
                .unwrap_or(self.revision);
                (document, revision)
            });
            lease.close(last);
        }
        // Files staged for a room or thread that closes are released with it.
        if let (Some(drafts), Some(target)) = (&self.drafts, &self.target)
            && !self.staged.is_empty()
        {
            drafts.clear_staging(target.clone());
        }
    }
}

impl Composer {
    fn can_schedule(&self, cx: &App) -> bool {
        self.can_send(cx)
            && self.staged_items(cx).is_empty()
            && matches!(self.mode, ComposerMode::Message)
            && !self.field.read(cx).previewing()
    }

    fn scheduled_count(&self, cx: &App) -> usize {
        schedule::items_for_room(self.store.read(cx).state(), self.key.room_id()).len()
    }

    pub fn open_schedule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_schedule(cx) {
            return;
        }
        let capability = self
            .store
            .read(cx)
            .state()
            .scheduled_sends
            .capability
            .clone();
        let weak = cx.weak_entity();
        schedule::ask_time(
            t("scheduled.schedule"),
            schedule::now_ms() + schedule::DEFAULT_DELAY_MS,
            capability,
            move |at, window, cx| {
                weak.update(cx, |this, cx| this.schedule_at(at, window, cx))
                    .ok();
            },
            window,
            cx,
        );
    }

    pub fn open_scheduled_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        schedule::open_list(
            self.store.clone(),
            self.key.room_id().to_owned(),
            window,
            cx,
        );
    }

    pub fn open_poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.send_admitted(cx) && matches!(self.key.kind, TimelineKind::Room { .. }) {
            poll::open(self.store.clone(), self.key.clone(), window, cx);
        }
    }

    /// Hands the draft to Core to send at `send_at_ms`; the text goes back
    /// into the input if Core does not take it.
    fn schedule_at(&mut self, send_at_ms: u64, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_schedule(cx) {
            return;
        }
        let document = self.field.read(cx).document(cx);
        let revision = self.next_revision(cx);
        let Some((request, done)) = self
            .ensure_lease()
            .then_some(self.lease.as_ref())
            .flatten()
            .map(|lease| lease.schedule(document.clone(), send_at_ms, revision))
        else {
            return;
        };
        self.revision = revision;
        cx.spawn_in(window, async move |this, cx| {
            if !matches!(done.await, Ok(Ok(()))) {
                this.update_in(cx, |this, window, cx| this.restore_failed(window, cx))
                    .ok();
            }
        })
        .detach();
        self.store
            .update(cx, |s, _| s.watch(request, "schedule the message"));
        self.unsaved = None;
        self.flush_task = None;
        self.stop_typing(cx);
        self.in_flight = Some(InFlight {
            request,
            document,
            mode: ComposerMode::Message,
        });
        self.set_content(InputContent::new(""), window, cx);
        cx.notify();
    }

    /// The GIF waiting to be sent: only while the picker is on and a new
    /// message is written.
    pub fn pending_gif(&self) -> Option<&gif::Pending> {
        self.gif.as_ref().filter(|_| !self.editing())
    }

    /// Chooses a GIF from the picker. The picture of the full GIF is asked
    /// for, as the shipped client does, to show it here.
    pub fn set_gif(
        &mut self,
        gif: koushi_gpui_bridge::state::GifSearchResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_gif(cx);
        let url = gif.media_url.clone();
        self.store.read(cx).bridge().send(|request_id| {
            CoreCommand::App(
                koushi_gpui_bridge::protocol::AppCommand::FetchRemoteGifMedia { request_id, url },
            )
        });
        self.gif = Some(gif::Pending::new(gif, cx));
        self.focus(window, cx);
        cx.notify();
    }

    /// Drops the waiting GIF and gives its picture back.
    pub fn clear_gif(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = self.gif.take() {
            pending.release(cx);
            cx.notify();
        }
    }

    fn open_gifs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.send_admitted(cx) && !matches!(self.key.kind, TimelineKind::Focused { .. }) {
            gif::open(self.store.clone(), cx.weak_entity(), window, cx);
        }
    }

    fn open_stickers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.send_admitted(cx) && !matches!(self.key.kind, TimelineKind::Focused { .. }) {
            sticker::open(self.store.clone(), self.key.clone(), window, cx);
        }
    }

    /// Who the message is from, when several accounts are signed in.
    fn sender_chip(&self, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        (crate::accounts::signed_in(cx) > 1)
            .then(|| {
                let state = self.store.read(cx).state();
                koushi_gpui_bridge::account_key(state).map(|account| account.0)
            })
            .flatten()
            .map(|user_id| {
                let (_, dot) = crate::theme::tokens(cx).avatar(&user_id);
                let label = tf("composer.sendingAs", &[("account", &user_id)]);
                h_flex()
                    .id("composer-sending-as")
                    .test_support()
                    .aria_label(label.clone())
                    .flex_1()
                    .min_w(px(72.))
                    .ml_2()
                    .gap(px(6.))
                    .items_center()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .tooltip({
                        let label = label.clone();
                        move |window, cx| Tooltip::new(label.clone()).build(window, cx)
                    })
                    .child(div().size(px(8.)).flex_none().rounded_full().bg(dot))
                    .child(div().min_w_0().truncate().child(user_id))
                    .into_any_element()
            })
    }

    /// One 32pt icon button of the bars; it never takes the input's focus
    /// away from a click, and says what it is in a tooltip.
    fn icon_button(
        id: &'static str,
        path: &'static str,
        label: SharedString,
        disabled: bool,
        cx: &mut Context<Self>,
        run: fn(&mut Composer, &mut Window, &mut Context<Composer>),
    ) -> Button {
        Button::new(id)
            .ghost()
            .icon(Icon::empty().path(path))
            .tooltip(label)
            .disabled(disabled)
            .on_click(cx.listener(move |this, _, window, cx| run(this, window, cx)))
    }

    /// "+" opens the less used actions: poll and the scheduled messages.
    fn plus_menu(&self, polls: bool, cx: &mut Context<Self>) -> AnyElement {
        type Run = fn(&mut Composer, &mut Window, &mut Context<Composer>);
        let weak = cx.weak_entity();
        let previewing = self.field.read(cx).previewing();
        let count = self.scheduled_count(cx);
        let list_label = if count > 0 {
            tn("scheduled.sendLaterWithCount", count as u64)
        } else {
            t("scheduled.sendLater")
        };
        Button::new("plus")
            .ghost()
            .icon(IconName::Plus)
            .tooltip(t("composer.moreActions"))
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                let item = |icon: Icon, label: SharedString, run: Run| {
                    let weak = weak.clone();
                    PopupMenuItem::new(label)
                        .icon(icon)
                        .on_click(move |_, window, cx| {
                            weak.update(cx, |this, cx| run(this, window, cx)).ok();
                        })
                };
                menu.when(polls, |menu| {
                    menu.item(
                        item(
                            Icon::new(IconName::ChartPie),
                            t("poll.createAction"),
                            Self::open_poll,
                        )
                        .disabled(previewing),
                    )
                })
                .item(item(
                    Icon::new(IconName::Calendar),
                    list_label.clone(),
                    Self::open_scheduled_list,
                ))
            })
            .into_any_element()
    }

    /// The clock opens the schedule form; the count of this room's waiting
    /// messages sits on it as a badge.
    fn schedule_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.scheduled_count(cx);
        let label = if count > 0 {
            tn("scheduled.sendLaterWithCount", count as u64)
        } else {
            t("scheduled.sendLater")
        };
        let button = Button::new("schedule")
            .ghost()
            .icon(Icon::empty().path("icons/clock-3.svg"))
            .tooltip(label)
            .disabled(!self.can_schedule(cx))
            .on_click(cx.listener(|this, _, window, cx| this.open_schedule(window, cx)));
        div()
            .relative()
            .flex_none()
            .child(button)
            .when(count > 0, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(-3.))
                        .right(px(-3.))
                        .child(crate::ui::badge(
                            count as u64,
                            crate::theme::tokens(cx).unread,
                        )),
                )
            })
            .into_any_element()
    }

    /// The shipped send button: 34x28, solid grey with a white icon until
    /// there is something to send, then brand blue.
    fn send_button(&self, can_send: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fill, ring) = if can_send {
            (theme.primary, theme.primary_hover)
        } else {
            (rgb(crate::theme::tokens(cx).faint).into(), theme.border)
        };
        div()
            .id("send")
            .test_support()
            .role(Role::Button)
            .aria_label(t("action.send"))
            .focusable()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(34.))
            .h(px(28.))
            .rounded(px(6.))
            .bg(fill)
            .text_color(theme.primary_foreground)
            .focus_visible(move |style| style.border_2().border_color(ring))
            .tooltip(|window, cx| Tooltip::new(t("action.send")).build(window, cx))
            .when(can_send, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.submit(window, cx);
                        }
                    }))
            })
            .child(Icon::empty().path("icons/send.svg").size_4())
            .into_any_element()
    }

    fn footer(&self, polls: bool, cx: &mut Context<Self>) -> AnyElement {
        let admitted = self.send_admitted(cx);
        let previewing = self.field.read(cx).previewing();
        let editing = self.editing();
        let can_send = self.can_send(cx) && !previewing;
        let stickers = admitted && !matches!(self.key.kind, TimelineKind::Focused { .. });
        let gifs = self
            .store
            .read(cx)
            .state()
            .settings
            .values
            .gif_picker
            .enabled;
        let controls = h_flex()
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .gap_1()
            .when(!editing, |row| {
                row.child(Self::icon_button(
                    "attach",
                    "icons/paperclip.svg",
                    t("composer.attachFile"),
                    previewing,
                    cx,
                    Self::browse,
                ))
            })
            .children(self.field.update(cx, |field, cx| field.insert_buttons(cx)))
            .when(!editing, |row| row.child(self.schedule_button(cx)))
            .when(!editing && stickers && gifs, |row| {
                row.child(
                    Button::new("gif")
                        .ghost()
                        .label(t("timeline.gifRemoteLabel"))
                        .tooltip(t("composer.gifButton"))
                        .disabled(previewing)
                        .on_click(cx.listener(|this, _, window, cx| this.open_gifs(window, cx))),
                )
            })
            .when(!editing && stickers, |row| {
                row.child(Self::icon_button(
                    "sticker",
                    "icons/sticker.svg",
                    t("composer.sticker"),
                    previewing,
                    cx,
                    Self::open_stickers,
                ))
            })
            .when(!editing, |row| row.child(self.plus_menu(polls, cx)));
        h_flex()
            .id("composer-footer")
            .w_full()
            .min_h(px(36.))
            .px_2()
            .pb_2()
            .gap_1()
            .items_center()
            .justify_between()
            .child(controls)
            .child(self.send_button(can_send, cx))
            .into_any_element()
    }
}

/// Core error code indicating that local scheduled-send changes were not persisted to disk.
pub const SCHEDULED_SEND_PERSISTENCE_FAILED_CODE: &str = "scheduled_send_persistence_failed";

/// Whether Core currently reports a scheduled-send persistence failure.
pub fn has_scheduled_send_persistence_failure(state: &AppState) -> bool {
    state
        .errors
        .iter()
        .any(|error| error.code == SCHEDULED_SEND_PERSISTENCE_FAILED_CODE)
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let admitted = self.send_admitted(cx);
        let scheduled_persistence_failed =
            has_scheduled_send_persistence_failure(self.store.read(cx).state());
        let notice: Option<SharedString> = if let Some(notice) = &self.notice {
            Some(notice.clone())
        } else if !admitted {
            Some(t("composer.sendBlockedSecureBackup"))
        } else {
            None
        };
        let typing = self.typing_line(cx);
        let (danger, muted) = (cx.theme().danger, cx.theme().muted_foreground);
        let mode_bar = self.mode_bar(cx);
        let assistant = self.assistant_marker(cx);
        let backup_actions =
            (!admitted || self.secure_backup_refused).then(|| self.send_blocked_actions(cx));
        // The picker turned off: nothing is sent with the next message.
        if self.gif.is_some()
            && !self
                .store
                .read(cx)
                .state()
                .settings
                .values
                .gif_picker
                .enabled
        {
            self.clear_gif(cx);
        }
        let pending_gif = gif::chip(self, cx);
        let preparing = (self.staging_pending > 0 && self.upload_dialog.is_none())
            .then(|| crate::ui::muted(t("upload.preparing"), cx).px_3().pt_2());
        let editing = self.editing();
        let polls = admitted && matches!(self.key.kind, TimelineKind::Room { .. }) && !editing;
        let sender = self.sender_chip(cx);
        let (probe, suggestions, tools, editor, emoji_chips) =
            self.field.update(cx, |field, cx| {
                (
                    field.card_probe(),
                    field.suggestion_list(cx),
                    field.tools(sender, cx),
                    field.editor(window, cx),
                    field.resolved_emoji(cx),
                )
            });
        let footer = self.footer(polls, cx);
        if self.file_drag_over && !cx.has_active_drag() {
            self.file_drag_over = false;
        }
        let file_drag_over = self.file_drag_over;
        let theme = cx.theme();
        let side = if matches!(self.key.kind, TimelineKind::Thread { .. }) {
            16.
        } else {
            20.
        };
        let bottom = if side == 16. { 16. } else { 18. };
        v_flex()
            .id("composer")
            .relative()
            .w_full()
            .flex_none()
            .px(px(side))
            .pb(px(bottom))
            .gap_1()
            .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().accent))
            .on_drag_move::<ExternalPaths>(cx.listener(
                |this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                    let over = event.bounds.contains(&event.event.position);
                    if this.file_drag_over != over {
                        this.file_drag_over = over;
                        cx.notify();
                    }
                },
            ))
            .on_file_drop_exit(cx.listener(|this, _, _, cx| {
                if this.file_drag_over {
                    this.file_drag_over = false;
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.file_drag_over = false;
                this.add_paths(paths.paths().to_vec(), false, cx);
            }))
            .child(
                div()
                    .h(px(STATUS_HEIGHT))
                    .w_full()
                    .flex_none()
                    .pt_1()
                    .text_xs()
                    .truncate()
                    .text_color(muted)
                    .children(typing),
            )
            .child(
                v_flex()
                    .id("composer-card")
                    .relative()
                    .w_full()
                    .min_w_0()
                    .border_1()
                    .border_color(theme.border)
                    .rounded(px(8.))
                    .bg(theme.background)
                    .child(probe)
                    .children(suggestions)
                    .children(notice.map(|text| {
                        div()
                            .w_full()
                            .px_3()
                            .py(px(6.))
                            .border_b_1()
                            .border_color(theme.border)
                            .text_xs()
                            .text_color(danger)
                            .child(text)
                    }))
                    .when(scheduled_persistence_failed, |this| {
                        let warning = t("scheduled.persistenceFailed");
                        this.child(
                            div()
                                .id("composer-scheduled-persistence-failed")
                                .debug_selector(|| "scheduled-persistence-failed".to_owned())
                                .w_full()
                                .px_3()
                                .py(px(6.))
                                .border_b_1()
                                .border_color(theme.border)
                                .text_xs()
                                .text_color(danger)
                                .child(warning.clone())
                                .test_text(warning),
                        )
                    })
                    .children(backup_actions)
                    .children(assistant)
                    .children(mode_bar)
                    .children(pending_gif)
                    .child(tools)
                    .children(preparing)
                    .child(editor)
                    .children(emoji_chips)
                    .child(footer)
                    .when(file_drag_over, |this| {
                        let text = t("composer.dropFiles");
                        this.child(
                            div()
                                .id("composer-drop-overlay")
                                .test_support()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(8.))
                                .bg(theme.accent.opacity(0.92))
                                .border_2()
                                .border_color(theme.primary)
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.foreground)
                                .child(text.clone())
                                .test_text(text),
                        )
                    }),
            )
    }
}
