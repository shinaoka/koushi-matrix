//! The message composer of one timeline: text, mentions, attachments, reply
//! and edit modes, typing notices, and drafts kept by Core.

pub mod document;
pub mod poll;
pub mod schedule;
pub mod shortcode;
pub mod sticker;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{
            InlineToken, Input, InputContent, InputEvent, InputState, Textarea, TextareaState,
        },
        popover::Popover,
        text::{TextView, TextViewStyle},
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
        RequestId, TimelineItem, TimelineItemId, TimelineKey, TimelineKind, event::ComposerPreview,
    },
    state::{
        ComposerDocument, ComposerDraftRevision, ComposerTarget, ImageUploadCompressionMode,
        MediaPreparationFailureKind, MentionSurface, MentionTarget, RoomMentionPermission,
        StagedUploadCompressionChoice, StagedUploadItem, StagedUploadKind,
        StagedUploadOutputSelection, StagedUploadPreparation, StagedUploadResizeChoice,
        ThreadPaneState, staged_uploads_are_sendable,
    },
};

use gpui_kit::prelude::FluentBuilder as _;

use crate::{
    emoji_picker::{PickedEmoji, emoji_picker},
    i18n::{t, tf, tn},
    store::{Store, StoreEvent},
};

const DRAFT_DEBOUNCE: Duration = Duration::from_millis(350);
const TYPING_RESEND: Duration = Duration::from_secs(4);
const TYPING_IDLE: Duration = Duration::from_secs(6);
const MAX_SUGGESTIONS: usize = 6;
/// The line above the input that shows typing and problems; it keeps its
/// height when empty so nothing moves when it fills.
const STATUS_HEIGHT: f32 = 20.;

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

/// The inline and block marks of the formatting shortcuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Bold,
    Italic,
    Code,
    Link,
    Quote,
}

/// What the composer keeps for one file Core has staged: the caption the user
/// is typing and the thumbnail it decoded. Everything else is Core's state.
struct StagedView {
    caption: Entity<InputState>,
    thumb: Thumb,
}

enum Thumb {
    /// Not asked for yet.
    None,
    Asked,
    Ready(Arc<RenderImage>),
    /// The bytes are not a picture this app can draw.
    Failed,
}

enum SuggestionKind {
    Mention(MentionTarget),
    /// The text that replaces `:query`.
    Emoji(String),
}

struct Suggestion {
    kind: SuggestionKind,
    label: SharedString,
    detail: SharedString,
}

struct MentionState {
    range: std::ops::Range<usize>,
    query: String,
    selected: usize,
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
    input: Entity<TextareaState>,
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
    in_flight: Option<InFlight>,
    /// Per staged file, by Core's staged id.
    staged: HashMap<String, StagedView>,
    /// Ids and positions of files this composer asked Core to stage.
    staged_seq: u64,
    /// Staging calls that have not answered yet.
    staging_pending: usize,
    /// The staged files are on their way out.
    sending_staged: bool,
    /// The completion list under the caret: mentions, or `:shortcode` emoji
    /// when `completing_emoji`.
    mention: Option<MentionState>,
    completing_emoji: bool,
    /// The draft as the timeline will draw it, while the preview is shown.
    preview: Option<ComposerPreview>,
    mention_asked: Option<String>,
    submit_attempts: usize,
    _subscriptions: Vec<Subscription>,
    _keys: Subscription,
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
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .submit_on_enter(true)
                .placeholder(placeholder)
        });
        let input_sub = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            match event {
                // Enter that confirms an IME candidate must never send.
                InputEvent::PressEnter { shift: false, .. }
                    if !input.update(cx, |input, _| input.is_composing()) =>
                {
                    this.submit(window, cx);
                }
                InputEvent::Change => this.changed(cx),
                _ => {}
            }
        });
        let store_sub = cx.observe_in(&store, window, |this, _, window, cx| {
            this.hydrate(window, cx);
            this.sync_staged(window, cx);
            cx.notify();
        });
        let failed_sub = cx.subscribe_in(&store, window, |this, _, event, window, cx| {
            if let StoreEvent::Failed { request_id, .. } = event
                && this
                    .in_flight
                    .as_ref()
                    .is_some_and(|f| f.request == *request_id)
            {
                this.restore_failed(window, cx);
            }
        });
        let weak = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let handled = weak
                .update(cx, |this, cx| this.intercept(&event.keystroke, window, cx))
                .unwrap_or(false);
            if handled {
                cx.stop_propagation();
            }
        });
        let drafts = store.read(cx).bridge().drafts();
        let mut this = Self {
            target: composer_target(&key),
            store,
            key,
            input,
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
            in_flight: None,
            staged: HashMap::new(),
            staged_seq: 0,
            staging_pending: 0,
            sending_staged: false,
            mention: None,
            completing_emoji: false,
            preview: None,
            mention_asked: None,
            submit_attempts: 0,
            _subscriptions: vec![input_sub, store_sub, failed_sub],
            _keys: keys,
        };
        this.hydrate(window, cx);
        this.sync_staged(window, cx);
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// How many times Enter asked to send, whether or not anything was sent.
    pub fn submit_attempts(&self) -> usize {
        self.submit_attempts
    }

    /// Whether the text input holds the keyboard focus.
    pub fn input_focused(&self, window: &Window, cx: &App) -> bool {
        self.input.focus_handle(cx).is_focused(window)
    }

    /// Whether an IME composition is open: its keys belong to the IME.
    pub fn is_composing(&self, cx: &App) -> bool {
        self.input.read(cx).is_composing()
    }

    /// Types text as if the user had, for a character that arrived before the
    /// input had the focus.
    pub fn type_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.focus(window, cx);
        self.input
            .update(cx, |input, cx| input.insert(text.to_owned(), window, cx));
        self.changed(cx);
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

    pub fn input_state(&self) -> &Entity<TextareaState> {
        &self.input
    }

    pub fn text(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    pub fn reply_to(&mut self, item: TimelineItem, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_edit(window, cx);
        self.mode = ComposerMode::Reply(item);
        self.focus(window, cx);
        cx.notify();
    }

    pub fn edit(&mut self, item: TimelineItem, window: &mut Window, cx: &mut Context<Self>) {
        let TimelineItemId::Event { .. } = item.id else {
            return;
        };
        if self.stashed.is_none() {
            self.stashed = Some(self.input.read(cx).content());
        }
        let content = match &item.actions.editable_document {
            Some(document) => document::to_content(document),
            None => InputContent::new(item.body.clone().unwrap_or_default()),
        };
        self.mode = ComposerMode::Edit(item);
        self.set_content(content, window, cx);
        self.mention = None;
        self.focus(window, cx);
        cx.notify();
    }

    fn set_content(&mut self, content: InputContent, window: &mut Window, cx: &mut Context<Self>) {
        let end = content.text().len();
        self.input.update(cx, |input, cx| {
            input.set_value(content, window, cx);
            input.set_selected_range(end..end, cx);
        });
    }

    /// Puts back what the input held before an edit began.
    fn leave_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.mode, ComposerMode::Edit(_)) {
            let content = self.stashed.take().unwrap_or_else(|| InputContent::new(""));
            self.set_content(content, window, cx);
            self.mode = ComposerMode::Message;
        }
    }

    fn cancel_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_edit(window, cx);
        self.mode = ComposerMode::Message;
        cx.notify();
    }

    fn editing(&self) -> bool {
        matches!(self.mode, ComposerMode::Edit(_))
    }

    fn surface(&self) -> MentionSurface {
        match (&self.mode, &self.key.kind) {
            (ComposerMode::Edit(_), _) => MentionSurface::Edit,
            (_, TimelineKind::Thread { .. }) => MentionSurface::Thread,
            _ => MentionSurface::Main,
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
        let content = self.input.read(cx).content();
        let document = document::to_document(&content);
        if !self.editing() {
            self.unsaved = Some(document.clone());
            self.flush_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DRAFT_DEBOUNCE).await;
                this.update(cx, |this, cx| this.flush_draft(cx)).ok();
            }));
            self.update_typing(!document.is_empty(), cx);
        }
        self.update_mention(&content, cx);
        cx.notify();
    }

    fn flush_draft(&mut self, cx: &mut Context<Self>) {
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

    fn update_mention(&mut self, content: &InputContent, cx: &mut Context<Self>) {
        let cursor = self.input.read(cx).cursor();
        let inside_token = content
            .tokens()
            .iter()
            .any(|span| span.range().start < cursor && cursor <= span.range().end);
        let mention = if inside_token {
            None
        } else {
            document::mention_query(content.text(), cursor)
        };
        let emoji = if inside_token || mention.is_some() {
            None
        } else {
            shortcode::shortcode_query(content.text(), cursor)
        };
        self.completing_emoji = mention.is_none() && emoji.is_some();
        let Some((range, query)) = mention.or(emoji) else {
            self.mention = None;
            self.mention_asked = None;
            return;
        };
        if self.completing_emoji {
            let selected = self
                .mention
                .as_ref()
                .filter(|m| m.query == query)
                .map_or(0, |m| m.selected);
            self.mention = Some(MentionState {
                range,
                query,
                selected,
            });
            return;
        }
        if self.mention_asked.as_deref() != Some(&query) {
            self.mention_asked = Some(query.clone());
            let state = self.store.read(cx).state().clone();
            if let Some(account) = account_key(&state) {
                self.store.read(cx).bridge().query_mentions(
                    account,
                    self.key.room_id().to_owned(),
                    self.surface(),
                    query.clone(),
                );
            }
        }
        let selected = self.mention.as_ref().map_or(0, |m| m.selected);
        self.mention = Some(MentionState {
            range,
            query,
            selected,
        });
    }

    /// The custom emoji (shortcode, body) the room's packs offer.
    fn custom_emoji(&self, cx: &App) -> Vec<(String, String)> {
        let state = self.store.read(cx).state();
        let view = koushi_gpui_bridge::state::resolve_image_packs_view(&state.image_packs);
        let packs = view
            .by_room
            .get(self.key.room_id())
            .cloned()
            .unwrap_or(view.default);
        packs
            .emoticon_sections
            .iter()
            .flat_map(|section| section.items.iter())
            .map(|item| (item.shortcode.clone(), item.body.clone()))
            .collect()
    }

    fn suggestions(&self, cx: &App) -> Vec<Suggestion> {
        let Some(mention) = &self.mention else {
            return Vec::new();
        };
        if self.completing_emoji {
            return shortcode::suggestions(&mention.query, &self.custom_emoji(cx), MAX_SUGGESTIONS)
                .into_iter()
                .map(|found| Suggestion {
                    kind: SuggestionKind::Emoji(found.insert),
                    label: found.glyph.into(),
                    detail: format!(":{}:", found.name).into(),
                })
                .collect();
        }
        let state = self.store.read(cx).state();
        let Some(target) = state
            .mention_candidates
            .target(self.key.room_id(), self.surface())
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if target.room_mention_allowed == RoomMentionPermission::Allowed
            && "room".starts_with(&mention.query.to_lowercase())
        {
            out.push(Suggestion {
                kind: SuggestionKind::Mention(MentionTarget::RoomMention {
                    display_label: "room".into(),
                }),
                label: "@room".into(),
                detail: t("composer.mentionRoomNotificationDescription"),
            });
        }
        for candidate in &target.candidates {
            let label = candidate
                .display_label
                .clone()
                .or_else(|| candidate.original_display_label.clone())
                .unwrap_or_else(|| candidate.user_id.clone());
            out.push(Suggestion {
                kind: SuggestionKind::Mention(MentionTarget::User {
                    user_id: candidate.user_id.clone(),
                    display_label: label.clone(),
                }),
                label: label.into(),
                detail: candidate.user_id.clone().into(),
            });
        }
        out.truncate(MAX_SUGGESTIONS);
        out
    }

    fn pick_mention(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let suggestions = self.suggestions(cx);
        let (Some(suggestion), Some(mention)) = (suggestions.get(index), self.mention.take())
        else {
            return;
        };
        match &suggestion.kind {
            SuggestionKind::Mention(target) => {
                let token: InlineToken = document::mention_token(target);
                self.input.update(cx, |input, cx| {
                    if input
                        .replace_range_with_token(mention.range, token, window, cx)
                        .is_ok()
                    {
                        input.insert(" ", window, cx);
                    }
                });
            }
            SuggestionKind::Emoji(text) => {
                let text = text.clone();
                self.input.update(cx, |input, cx| {
                    input.set_selected_range(mention.range, cx);
                    input.replace(text, window, cx);
                });
            }
        }
        self.completing_emoji = false;
        self.mention_asked = None;
        self.focus(window, cx);
        cx.notify();
    }

    /// Keys that mean something to the composer before the input sees them.
    fn intercept(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let focused = self.input.focus_handle(cx).is_focused(window);
        if !focused || self.input.read(cx).is_composing() {
            return false;
        }
        let m = &keystroke.modifiers;
        let plain = !(m.shift || m.control || m.alt || m.platform);
        let key = keystroke.key.as_str();
        let count = if self.mention.is_some() {
            self.suggestions(cx).len()
        } else {
            0
        };
        if count > 0 && plain {
            let selected = self.mention.as_ref().map_or(0, |m| m.selected);
            match key {
                "up" | "down" => {
                    let next = if key == "up" {
                        (selected + count - 1) % count
                    } else {
                        (selected + 1) % count
                    };
                    if let Some(mention) = &mut self.mention {
                        mention.selected = next;
                    }
                    cx.notify();
                    return true;
                }
                "enter" | "tab" => {
                    self.pick_mention(selected, window, cx);
                    return true;
                }
                "escape" => {
                    self.mention = None;
                    cx.notify();
                    return true;
                }
                _ => {}
            }
        }
        if key == "escape" && plain {
            if self.mention.take().is_some() {
                cx.notify();
                return true;
            }
            if self.mode_is_active() {
                self.cancel_mode(window, cx);
                return true;
            }
            cx.emit(DismissRequested);
            return true;
        }
        if key == "up"
            && plain
            && matches!(self.mode, ComposerMode::Message)
            && self.staged_items(cx).is_empty()
            && self.input.read(cx).value().is_empty()
        {
            cx.emit(ComposerEvent::EditLast);
            return true;
        }
        false
    }

    /// Wraps the selection in Markdown, or removes the marks again when they
    /// already surround it. Only the marks are inserted, so mentions inside
    /// the selection stay tokens, and every step is an undoable edit.
    pub fn format(&mut self, format: Format, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing(cx) || self.preview.is_some() {
            return;
        }
        // One command is one undo step, however many edits it makes.
        self.input.update(cx, |input, _| input.begin_undo_group());
        self.apply_format(format, window, cx);
        self.input.update(cx, |input, _| input.end_undo_group());
    }

    fn apply_format(&mut self, format: Format, window: &mut Window, cx: &mut Context<Self>) {
        let (range, text) = {
            let input = self.input.read(cx);
            (input.selected_range(), input.value().to_string())
        };
        let (start, end) = (range.start.min(range.end), range.start.max(range.end));
        let selected = &text[start..end];
        let edit = |this: &mut Self,
                    at: usize,
                    text: &str,
                    window: &mut Window,
                    cx: &mut Context<Self>| {
            this.input.update(cx, |input, cx| {
                input.set_selected_range(at..at, cx);
                input.insert(text.to_owned(), window, cx);
            });
        };
        let remove = |this: &mut Self,
                      range: std::ops::Range<usize>,
                      window: &mut Window,
                      cx: &mut Context<Self>| {
            this.input.update(cx, |input, cx| {
                input.set_selected_range(range, cx);
                input.replace("", window, cx);
            });
        };
        let select = |this: &mut Self, range: std::ops::Range<usize>, cx: &mut Context<Self>| {
            this.input
                .update(cx, |input, cx| input.set_selected_range(range, cx));
        };
        match format {
            Format::Bold | Format::Italic => {
                let (mark, placeholder) = if format == Format::Bold {
                    ("**", "bold")
                } else {
                    ("_", "italic")
                };
                let marks = mark.len();
                if start == end {
                    edit(
                        self,
                        start,
                        &format!("{mark}{placeholder}{mark}"),
                        window,
                        cx,
                    );
                    select(self, start + marks..start + marks + placeholder.len(), cx);
                } else if start >= marks
                    && text[..start].ends_with(mark)
                    && text[end..].starts_with(mark)
                {
                    remove(self, end..end + marks, window, cx);
                    remove(self, start - marks..start, window, cx);
                    select(self, start - marks..end - marks, cx);
                } else {
                    edit(self, end, mark, window, cx);
                    edit(self, start, mark, window, cx);
                    select(self, start + marks..end + marks, cx);
                }
            }
            Format::Code if !selected.contains('\n') => {
                if start == end {
                    edit(self, start, "`code`", window, cx);
                    select(self, start + 1..start + 5, cx);
                } else if start >= 1 && text[..start].ends_with('`') && text[end..].starts_with('`')
                {
                    remove(self, end..end + 1, window, cx);
                    remove(self, start - 1..start, window, cx);
                    select(self, start - 1..end - 1, cx);
                } else {
                    edit(self, end, "`", window, cx);
                    edit(self, start, "`", window, cx);
                    select(self, start + 1..end + 1, cx);
                }
            }
            Format::Code => {
                let longest = selected
                    .split(|c| c != '`')
                    .map(str::len)
                    .max()
                    .unwrap_or(0);
                let fence = "`".repeat(3.max(longest + 1));
                let before = text[..start].chars().next_back();
                let after = text[end..].chars().next();
                let lead = if before.is_some_and(|c| c != '\n') {
                    "\n"
                } else {
                    ""
                };
                let close = if after.is_some_and(|c| c != '\n') {
                    "\n"
                } else {
                    ""
                };
                edit(self, end, &format!("\n{fence}{close}"), window, cx);
                let opening = format!("{lead}{fence}\n");
                edit(self, start, &opening, window, cx);
                select(self, start + opening.len()..end + opening.len(), cx);
            }
            Format::Link => {
                if start == end {
                    edit(self, start, "[link](https://)", window, cx);
                    select(self, start + 1..start + 5, cx);
                } else {
                    edit(self, end, "](https://)", window, cx);
                    edit(self, start, "[", window, cx);
                    let caret = end + 1 + "](https://".len();
                    select(self, caret..caret, cx);
                }
            }
            Format::Quote => {
                // A bare `>` already marks a quote to the formatter.
                let marked = |line: &str| line.trim_start_matches(' ').starts_with('>');
                let mut at = Vec::new();
                let mut offset = start;
                for line in selected.split('\n') {
                    if !marked(line) {
                        at.push(offset);
                    }
                    offset += line.len() + 1;
                }
                if start == end {
                    at = vec![start];
                }
                let added = at.len() * 2;
                for position in at.into_iter().rev() {
                    edit(self, position, "> ", window, cx);
                }
                select(self, start + added.min(2)..end + added, cx);
            }
        }
        self.changed(cx);
        self.focus(window, cx);
    }

    /// Whether the preview of the draft is shown instead of the input.
    pub fn previewing(&self) -> bool {
        self.preview.is_some()
    }

    /// Shows the draft as the timeline will draw it, or goes back to writing.
    /// Core renders it with the send path's own builder, so it cannot differ
    /// from the sent message.
    pub fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview.take().is_some() {
            self.focus(window, cx);
            cx.notify();
            return;
        }
        if self.is_composing(cx) {
            return;
        }
        let document = document::to_document(&self.input.read(cx).content());
        let state = self.store.read(cx).state().clone();
        self.preview = Some(if document.is_empty() {
            ComposerPreview::Empty
        } else {
            koushi_gpui_bridge::drafts::render_preview(document, &state, self.key.room_id())
        });
        self.mention = None;
        cx.notify();
    }

    /// Puts a picked emoji at the caret. A custom emoji goes in as `:name:`,
    /// which Core resolves against the image packs when the message is sent.
    pub fn insert_emoji(
        &mut self,
        pick: &PickedEmoji,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preview.is_some() {
            return;
        }
        let text = match pick {
            PickedEmoji::Unicode(text) => text.clone(),
            PickedEmoji::Custom { shortcode, .. } => format!(":{shortcode}:"),
        };
        self.input
            .update(cx, |input, cx| input.insert(text, window, cx));
        self.changed(cx);
        self.focus(window, cx);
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
        let has_content = !document::to_document(&self.input.read(cx).content()).is_empty();
        let staged = self.staged_items(cx);
        self.send_admitted(cx)
            && if staged.is_empty() {
                has_content
            } else {
                self.staging_pending == 0 && staged_uploads_are_sendable(&staged)
            }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submit_attempts += 1;
        if !self.send_admitted(cx) {
            self.notice = Some(t("composer.sendBlockedSecureBackup"));
            cx.notify();
            return;
        }
        let document = document::to_document(&self.input.read(cx).content());
        let staged = !self.staged_items(cx).is_empty();
        if document.is_empty() && !staged {
            return;
        }
        self.mention = None;
        self.mention_asked = None;
        self.notice = None;
        if let ComposerMode::Edit(item) = &self.mode {
            if document.is_empty() {
                return;
            }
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
            let mode = std::mem::replace(&mut self.mode, ComposerMode::Message);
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
        if staged && !matches!(self.mode, ComposerMode::Edit(_)) {
            // Enter again while the files go out must not send them twice.
            if !self.sending_staged {
                self.submit_staged(document, window, cx);
            }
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
        let mode = std::mem::replace(&mut self.mode, ComposerMode::Message);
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
        let items = self.staged_items(cx);
        self.staged
            .retain(|id, _| items.iter().any(|item| &item.staged_id == id));
        for item in &items {
            if !self.staged.contains_key(&item.staged_id) {
                let caption = cx.new(|cx| {
                    InputState::new(window, cx).placeholder(tf(
                        "upload.captionForFile",
                        &[("filename", item.filename.as_str())],
                    ))
                });
                if let Some(text) = item.caption.as_ref().map(|c| c.plain_body()) {
                    caption.update(cx, |input, cx| input.set_value(text, window, cx));
                }
                self.staged.insert(
                    item.staged_id.clone(),
                    StagedView {
                        caption,
                        thumb: Thumb::None,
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
            let (id, mime) = (item.staged_id.clone(), variant.mime_type.clone());
            let bytes = drafts.staged_preview(target, id.clone(), variant.variant_id.clone());
            cx.spawn(async move |this, cx| {
                let image = match bytes.await {
                    Ok(Some(bytes)) => this
                        .update(cx, |_, cx| {
                            let format = match mime.as_str() {
                                "image/jpeg" => ImageFormat::Jpeg,
                                "image/webp" => ImageFormat::Webp,
                                "image/gif" => ImageFormat::Gif,
                                _ => ImageFormat::Png,
                            };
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

    /// Sends the staged files. The text in the input stays where it is, unless
    /// Core used it as the caption of a single file.
    fn submit_staged(
        &mut self,
        document: ComposerDocument,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ensure_lease() {
            self.notice = Some("The files were not sent.".into());
            cx.notify();
            return;
        }
        let items = self.staged_items(cx);
        let captions: Vec<(String, Option<ComposerDocument>)> = items
            .iter()
            .map(|item| {
                let text = self
                    .staged
                    .get(&item.staged_id)
                    .map(|view| view.caption.read(cx).value().to_string())
                    .unwrap_or_default();
                let caption =
                    (!text.trim().is_empty()).then(|| ComposerDocument::from_plain_text(&text));
                (item.staged_id.clone(), caption)
            })
            .collect();
        let revision = self.stored_revision(cx);
        let draft = (!document.is_empty()).then_some(document);
        let Some(lease) = self.lease.as_ref() else {
            return;
        };
        let sent_text = self.input.read(cx).value().to_string();
        let done = lease.send_staged(revision, draft, captions);
        self.sending_staged = true;
        self.stop_typing(cx);
        self.notice = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            this.update_in(cx, |this, window, cx| {
                this.sending_staged = false;
                match result {
                    Ok(Ok(true)) => {
                        // Core used the text as the caption. What was typed
                        // while the files went out stays in the box.
                        let now = this.input.read(cx).value().to_string();
                        let rest = after_sent(&now, &sent_text).to_owned();
                        this.unsaved = Some(ComposerDocument::from_plain_text(&rest));
                        this.flush_draft(cx);
                        this.set_content(InputContent::new(rest), window, cx);
                    }
                    Ok(Ok(false)) => {}
                    _ => {
                        // The files are still staged: nothing is lost, the
                        // user can try again.
                        this.notice = Some("The files were not sent.".into());
                    }
                }
            })
            .ok();
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        cx.notify();
    }

    /// The revision of the draft Core holds, which a staged send settles against.
    fn stored_revision(&self, cx: &App) -> ComposerDraftRevision {
        let drafts = &self.store.read(cx).state().composer_drafts;
        match &self.key.kind {
            TimelineKind::Thread {
                room_id,
                root_event_id,
            } => drafts.thread_revision(room_id, root_event_id),
            _ => drafts.room_revision(self.key.room_id()),
        }
    }

    /// A send did not go out: the text goes back into the input.
    fn restore_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sent) = self.in_flight.take() else {
            return;
        };
        if self.input.read(cx).value().is_empty() {
            if matches!(sent.mode, ComposerMode::Edit(_)) {
                self.stashed = Some(InputContent::new(""));
            }
            self.set_content(document::to_content(&sent.document), window, cx);
            self.mode = sent.mode;
            self.unsaved = Some(sent.document);
        }
        self.notice = Some("The message was not sent. Your text is back in the box.".into());
        cx.notify();
    }

    /// Hands `paths` to Core's staging, after the limits that spare the user
    /// a long read of a file Core would refuse anyway.
    fn add_paths(&mut self, paths: Vec<PathBuf>, temporary: bool, cx: &mut Context<Self>) {
        let (Some(drafts), Some(target)) = (self.drafts.clone(), self.target.clone()) else {
            return;
        };
        let staged = self.staged_items(cx);
        let mut count = staged.len();
        let mut total: u64 = staged.iter().map(|item| item.byte_count).sum();
        let mut accepted: Vec<(String, PathBuf)> = Vec::new();
        for path in paths {
            let name: SharedString = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "attachment".into())
                .into();
            let size = match std::fs::metadata(&path) {
                Ok(m) if m.is_file() => m.len(),
                Ok(_) => {
                    self.notice =
                        Some(format!("“{name}” is a folder; attach files instead.").into());
                    continue;
                }
                Err(_) => {
                    self.notice = Some(format!("“{name}” could not be read.").into());
                    continue;
                }
            };
            let message = if size == 0 {
                Some(format!("“{name}” is empty."))
            } else if size > MAX_LOCAL_UPLOAD_FILE_BYTES {
                Some(format!(
                    "“{name}” is {}; the limit is {} per file.",
                    crate::format::size(size),
                    crate::format::size(MAX_LOCAL_UPLOAD_FILE_BYTES)
                ))
            } else if total + size > MAX_LOCAL_UPLOAD_TOTAL_BYTES {
                Some(format!(
                    "Attachments may total {} at most.",
                    crate::format::size(MAX_LOCAL_UPLOAD_TOTAL_BYTES)
                ))
            } else if count >= MAX_LOCAL_UPLOAD_FILES {
                Some(format!(
                    "You can attach {MAX_LOCAL_UPLOAD_FILES} files at once."
                ))
            } else {
                None
            };
            if let Some(message) = message {
                self.notice = Some(message.into());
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
        if !accepted.is_empty() && !self.target_open(cx) {
            // Core would refuse: its staging works on the room that is open.
            if temporary {
                for (_, path) in &accepted {
                    let _ = std::fs::remove_file(path);
                }
            }
            self.notice = Some("The files were not sent.".into());
        } else if !accepted.is_empty() {
            let temporary_paths = if temporary {
                accepted.iter().map(|(_, path)| path.clone()).collect()
            } else {
                Vec::new()
            };
            // Positions follow the ids, so they stay unique across batches.
            let first = self.staged_seq - accepted.len() as u64;
            let done = drafts.stage_files(target, first as usize, accepted, temporary_paths, None);
            self.staging_pending += 1;
            cx.spawn(async move |this, cx| {
                let result = done.await;
                this.update(cx, |this, cx| {
                    this.staging_pending = this.staging_pending.saturating_sub(1);
                    if !matches!(result, Ok(Ok(()))) {
                        this.notice = Some(
                            match result {
                                Ok(Err(StageFailure::Read)) => {
                                    "The files could not be read, so nothing was sent."
                                }
                                _ => "The files were not sent.",
                            }
                            .into(),
                        );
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

    fn paste(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        let mut consumed = false;
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    let extension = match image.format {
                        ImageFormat::Png => "png",
                        ImageFormat::Jpeg => "jpg",
                        ImageFormat::Webp => "webp",
                        ImageFormat::Gif => "gif",
                        _ => continue,
                    };
                    if let Some(path) = self
                        .drafts
                        .as_ref()
                        .and_then(|d| d.stash_image(&image.bytes, extension).ok())
                    {
                        self.add_paths(vec![path], true, cx);
                        consumed = true;
                    }
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    self.add_paths(paths.paths().to_vec(), false, cx);
                    consumed = true;
                }
                ClipboardEntry::String(_) => {}
            }
        }
        consumed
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
        let snippet = match who {
            Some(who) if !who.is_empty() => format!("{who}: {first_line}"),
            _ => first_line,
        };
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
                .rounded_md()
                .bg(theme.muted)
                .border_l_2()
                .border_color(theme.primary)
                .child(Icon::new(icon).size_4().text_color(theme.muted_foreground))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(title),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(snippet),
                        ),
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

    /// The files staged for sending: a card for each, with its thumbnail,
    /// caption, size choice and a way to take it out, then a way to drop all.
    fn attachment_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let items = self.staged_items(cx);
        if items.is_empty() && self.staging_pending == 0 {
            return None;
        }
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let cards: Vec<AnyElement> = items
            .iter()
            .enumerate()
            .map(|(index, item)| self.staged_card(index, item, cx))
            .collect();
        let preparing = self.staging_pending > 0;
        Some(
            v_flex()
                .id("staged-uploads")
                .w_full()
                .gap_1()
                .child(
                    v_flex()
                        .id("staged-list")
                        .w_full()
                        .max_h(rems(14.))
                        .overflow_y_scroll()
                        .gap_1()
                        .children(cards),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .child(
                            crate::ui::label(if preparing {
                                t("upload.preparing")
                            } else {
                                SharedString::default()
                            })
                            .text_xs()
                            .text_color(muted),
                        )
                        .child(
                            Button::new("staged-clear")
                                .ghost()
                                .small()
                                .icon(IconName::Delete)
                                .label(t("upload.clear"))
                                .on_click(cx.listener(|this, _, _, cx| this.clear_staged(cx))),
                        ),
                )
                .border_b_1()
                .border_color(border)
                .pb_1()
                .into_any_element(),
        )
    }

    fn staged_card(
        &self,
        index: usize,
        item: &StagedUploadItem,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (border, muted, danger) = (theme.border, theme.muted_foreground, theme.danger);
        let id = item.staged_id.clone();
        let view = self.staged.get(&id);
        let thumb: AnyElement = match view.map(|v| &v.thumb) {
            Some(Thumb::Ready(image)) => img(ImageSource::Render(image.clone()))
                .size(px(40.))
                .flex_none()
                .rounded_md()
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            _ => div()
                .size(px(40.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(IconName::File).size_5().text_color(muted))
                .into_any_element(),
        };
        let remove_id = id.clone();
        let top = crate::ui::list_row(("staged-row", index), false, cx)
            .child(thumb)
            .child(crate::ui::label(item.filename.clone()))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(muted)
                    .child(crate::format::size(item.byte_count)),
            )
            .child(
                Button::new(("remove-attachment", index))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .tooltip(t("composer.removeAttachment"))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.remove_staged(&remove_id, cx)),
                    ),
            );
        let status: Option<AnyElement> = match &item.preparation {
            StagedUploadPreparation::Preparing => Some(
                crate::ui::label(t("upload.preparing"))
                    .text_xs()
                    .text_color(muted)
                    .into_any_element(),
            ),
            StagedUploadPreparation::Ready {
                pending: Some(_), ..
            } => Some(
                crate::ui::label(t("upload.recompressing"))
                    .text_xs()
                    .text_color(muted)
                    .into_any_element(),
            ),
            StagedUploadPreparation::Failed {
                failure_kind,
                can_use_original,
            } => {
                let reason = match failure_kind {
                    MediaPreparationFailureKind::Empty => "upload.preparationFailure.empty",
                    MediaPreparationFailureKind::Unsupported => {
                        "upload.preparationFailure.unsupported"
                    }
                    MediaPreparationFailureKind::Decode => "upload.preparationFailure.decode",
                    MediaPreparationFailureKind::Encode => "upload.preparationFailure.encode",
                    MediaPreparationFailureKind::MissingPreparedBytes => {
                        "upload.preparationFailure.missingPreparedBytes"
                    }
                };
                let (retry_id, original_id, can_use_original) =
                    (id.clone(), id.clone(), *can_use_original);
                Some(
                    h_flex()
                        .w_full()
                        .gap_1()
                        .items_center()
                        .child(
                            crate::ui::label(format!(
                                "{} {}",
                                t("upload.preparationFailed"),
                                t(reason)
                            ))
                            .text_xs()
                            .text_color(danger),
                        )
                        .child(
                            Button::new(("staged-retry", index))
                                .ghost()
                                .xsmall()
                                .label(t("upload.retryPreparation"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.with_staging(cx, |drafts, target| {
                                        drafts.retry_staged(target, retry_id.clone())
                                    })
                                })),
                        )
                        .when(can_use_original, |row| {
                            row.child(
                                Button::new(("staged-original", index))
                                    .ghost()
                                    .xsmall()
                                    .label(t("upload.useOriginal"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.with_staging(cx, |drafts, target| {
                                            drafts.use_original_staged(target, original_id.clone())
                                        })
                                    })),
                            )
                        })
                        .into_any_element(),
                )
            }
            _ => None,
        };
        let caption = view.map(|v| Input::new(&v.caption).into_any_element());
        let choice = self.compression_choice_row(index, item, cx);
        v_flex()
            .id(("staged", index))
            .w_full()
            .gap_1()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(border)
            .child(top)
            .children(status)
            .children(caption)
            .children(choice)
            .into_any_element()
    }

    /// Runs `call` with the bridge's draft handle and this composer's target.
    fn with_staging(&mut self, cx: &mut Context<Self>, call: impl FnOnce(&Drafts, ComposerTarget)) {
        if let (Some(drafts), Some(target)) = (&self.drafts, &self.target) {
            call(drafts, target.clone());
        }
        cx.notify();
    }

    /// How an image is uploaded: as it is, or compressed to a fraction of its
    /// size. Core owns the choice; these buttons only ask for it.
    fn compression_choice_row(
        &self,
        index: usize,
        item: &StagedUploadItem,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !matches!(item.kind, StagedUploadKind::Image { .. })
            || matches!(
                item.compression_choice,
                StagedUploadCompressionChoice::NotApplicable
            )
            || !matches!(item.preparation, StagedUploadPreparation::Ready { .. })
        {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let compressed = matches!(
            item.compression_choice,
            StagedUploadCompressionChoice::Compressed { .. }
        );
        let original = matches!(
            item.compression_choice,
            StagedUploadCompressionChoice::Original
        );
        let selected = match &item.preparation {
            StagedUploadPreparation::Ready { selected, .. } => *selected,
            _ => StagedUploadOutputSelection::default(),
        };
        let (original_id, compressed_id) = (item.staged_id.clone(), item.staged_id.clone());
        let mut row = h_flex()
            .id(("staged-choice", index))
            .w_full()
            .flex_wrap()
            .gap_1()
            .items_center()
            .child(
                Button::new(("staged-use-original", index))
                    .ghost()
                    .xsmall()
                    .selected(original)
                    .label(t("upload.original"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.with_staging(cx, |drafts, target| {
                            drafts.use_original_staged(target, original_id.clone())
                        })
                    })),
            )
            .child(
                Button::new(("staged-compress", index))
                    .ghost()
                    .xsmall()
                    .selected(compressed)
                    .label(t("upload.compressed"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.with_staging(cx, |drafts, target| {
                            drafts.update_staged_compression(
                                target,
                                compressed_id.clone(),
                                StagedUploadCompressionChoice::Compressed {
                                    mode: ImageUploadCompressionMode::Always,
                                },
                            )
                        })
                    })),
            );
        if compressed {
            row = row.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t("upload.resizeChoice")),
            );
            for (n, (resize, label)) in [
                (StagedUploadResizeChoice::Original, "upload.resizeOriginal"),
                (StagedUploadResizeChoice::Half, "upload.resizeHalf"),
                (StagedUploadResizeChoice::Quarter, "upload.resizeQuarter"),
                (StagedUploadResizeChoice::Eighth, "upload.resizeEighth"),
            ]
            .into_iter()
            .enumerate()
            {
                let staged_id = item.staged_id.clone();
                row = row.child(
                    Button::new(("staged-resize", index * 8 + n))
                        .ghost()
                        .xsmall()
                        .selected(selected.resize == resize)
                        .label(t(label))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.with_staging(cx, |drafts, target| {
                                drafts.select_staged_output(
                                    target,
                                    staged_id.clone(),
                                    StagedUploadOutputSelection {
                                        resize,
                                        format: selected.format,
                                    },
                                )
                            })
                        })),
                );
            }
        }
        Some(row.into_any_element())
    }
    fn suggestion_list(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let suggestions = self.suggestions(cx);
        if suggestions.is_empty() {
            return None;
        }
        let selected = self.mention.as_ref().map_or(0, |m| m.selected);
        let theme = cx.theme();
        let rows = suggestions.into_iter().enumerate().map(|(index, s)| {
            crate::ui::list_row(("mention", index), index == selected, cx)
                .child(div().flex_none().child(s.label))
                .child(
                    crate::ui::label(s.detail)
                        .text_xs()
                        .text_color(theme.muted_foreground),
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| this.pick_mention(index, window, cx)),
                )
        });
        Some(
            v_flex()
                .id("mention-list")
                .absolute()
                .bottom_full()
                .left_3()
                .mb_1()
                .w(px(320.))
                .max_w_full()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .shadow_md()
                .occlude()
                .children(rows)
                .into_any_element(),
        )
    }
}

/// What of `now` was typed after `sent` went out.
fn after_sent<'a>(now: &'a str, sent: &str) -> &'a str {
    now.strip_prefix(sent).unwrap_or(now)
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

/// Draft HTML made safe to draw: no images (a custom emoji would fetch on
/// view) and no reply fallback.
fn preview_html(html: &str) -> String {
    fn remove_between(text: &str, open: &str, close: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        loop {
            let lower = rest.to_ascii_lowercase();
            let Some(start) = lower.find(open) else {
                out.push_str(rest);
                return out;
            };
            out.push_str(&rest[..start]);
            match lower[start..].find(close) {
                Some(end) => rest = &rest[start + end + close.len()..],
                None => return out,
            }
        }
    }
    remove_between(
        &remove_between(html, "<mx-reply>", "</mx-reply>"),
        "<img",
        ">",
    )
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\n', "<br>")
}

impl Composer {
    fn can_schedule(&self, cx: &App) -> bool {
        self.can_send(cx)
            && self.staged_items(cx).is_empty()
            && matches!(self.mode, ComposerMode::Message)
            && self.preview.is_none()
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
        let document = document::to_document(&self.input.read(cx).content());
        let revision = self.next_revision(cx);
        let Some((request, done)) = self
            .ensure_lease()
            .then(|| self.lease.as_ref())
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

    fn preview_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let note = |text: SharedString| {
            div()
                .p_2()
                .text_sm()
                .italic()
                .text_color(theme.muted_foreground)
                .child(text)
                .into_any_element()
        };
        let body = match &self.preview {
            Some(ComposerPreview::Message {
                body, formatted, ..
            }) => {
                let html = match (formatted, body) {
                    (Some(formatted), _) => preview_html(&formatted.html),
                    (None, Some(body)) => escape_html(body),
                    (None, None) => String::new(),
                };
                TextView::html("composer-preview-text", html)
                    .selectable(true)
                    .style(TextViewStyle::default())
                    .into_any_element()
            }
            Some(ComposerPreview::NotPreviewable) => note(t("composer.previewNotAvailable")),
            _ => note(t("composer.previewEmpty")),
        };
        div()
            .id("composer-preview")
            .flex_1()
            .min_w_0()
            .min_h(rems(2.5))
            .max_h(px(240.))
            .overflow_y_scroll()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .child(body)
            .into_any_element()
    }

    fn open_stickers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.send_admitted(cx) && !matches!(self.key.kind, TimelineKind::Focused { .. }) {
            sticker::open(self.store.clone(), self.key.clone(), window, cx);
        }
    }

    /// "+" opens the less used actions: attach, poll, preview. Keeps the row
    /// narrow so the input keeps most of the width.
    fn plus_menu(&self, polls: bool, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.weak_entity();
        let previewing = self.preview.is_some();
        Popover::new("plus-popover")
            .anchor(Anchor::BottomLeft)
            .trigger(
                Button::new("attach")
                    .ghost()
                    .icon(IconName::Plus)
                    .tooltip(t("composer.attachFile")),
            )
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let item = |id: &'static str, icon: Icon, label: SharedString, off: bool| {
                    Button::new(id)
                        .ghost()
                        .icon(icon)
                        .label(label)
                        .disabled(off)
                };
                let (w1, p1) = (weak.clone(), popover.clone());
                let (w2, p2) = (weak.clone(), popover.clone());
                let (w3, p3) = (weak.clone(), popover.clone());
                let (w4, p4) = (weak.clone(), popover.clone());
                v_flex()
                    .gap_1()
                    .min_w(px(180.))
                    .child(
                        item(
                            "attach-file",
                            Icon::empty().path("icons/paperclip.svg"),
                            t("composer.attachFile"),
                            previewing,
                        )
                        .on_click(move |_, window, cx| {
                            p1.update(cx, |state, cx| state.dismiss(window, cx));
                            w1.update(cx, |this, cx| this.browse(window, cx)).ok();
                        }),
                    )
                    .when(polls, |menu| {
                        menu.child(
                            item(
                                "poll",
                                Icon::new(IconName::ChartPie),
                                t("poll.createAction"),
                                previewing,
                            )
                            .on_click(move |_, window, cx| {
                                p2.update(cx, |state, cx| state.dismiss(window, cx));
                                w2.update(cx, |this, cx| this.open_poll(window, cx)).ok();
                            }),
                        )
                    })
                    .child(
                        item(
                            "stickers",
                            Icon::new(IconName::Inbox),
                            t("composer.sticker"),
                            previewing,
                        )
                        .on_click(move |_, window, cx| {
                            p4.update(cx, |state, cx| state.dismiss(window, cx));
                            w4.update(cx, |this, cx| this.open_stickers(window, cx))
                                .ok();
                        }),
                    )
                    .child(
                        item(
                            "preview",
                            Icon::new(IconName::Eye),
                            t("composer.preview"),
                            false,
                        )
                        .selected(previewing)
                        .on_click(move |_, window, cx| {
                            p3.update(cx, |state, cx| state.dismiss(window, cx));
                            w3.update(cx, |this, cx| this.toggle_preview(window, cx))
                                .ok();
                        }),
                    )
            })
            .into_any_element()
    }

    fn emoji_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.clone();
        let weak = cx.weak_entity();
        Popover::new("emoji-popover")
            .anchor(Anchor::BottomLeft)
            .trigger(
                Button::new("emoji")
                    .ghost()
                    .icon(Icon::empty().path("icons/face-slightly-smiling.svg"))
                    .disabled(self.preview.is_some())
                    .tooltip(t("composer.emoji")),
            )
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let weak = weak.clone();
                emoji_picker("emoji-picker", store.clone(), move |pick, window, cx| {
                    weak.update(cx, |this, cx| this.insert_emoji(&pick, window, cx))
                        .ok();
                    popover.update(cx, |state, cx| state.dismiss(window, cx));
                })
            })
            .into_any_element()
    }

    fn send_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.scheduled_count(cx);
        let can_schedule = self.can_schedule(cx);
        let weak = cx.weak_entity();
        let list_label = if count > 0 {
            tn("scheduled.sendLaterWithCount", count as u64)
        } else {
            t("scheduled.sendLater")
        };
        Popover::new("send-menu")
            .anchor(Anchor::BottomRight)
            .trigger(
                Button::new("send-menu-button")
                    .ghost()
                    .icon(IconName::ChevronDown)
                    .tooltip(list_label.clone()),
            )
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let (w1, p1) = (weak.clone(), popover.clone());
                let (w2, p2) = (weak.clone(), popover.clone());
                v_flex()
                    .gap_1()
                    .min_w(px(200.))
                    .child(
                        Button::new("schedule-send")
                            .ghost()
                            .icon(IconName::Calendar)
                            .label(t("scheduled.schedule"))
                            .disabled(!can_schedule)
                            .on_click(move |_, window, cx| {
                                p1.update(cx, |state, cx| state.dismiss(window, cx));
                                w1.update(cx, |this, cx| this.open_schedule(window, cx))
                                    .ok();
                            }),
                    )
                    .child(
                        Button::new("scheduled-list")
                            .ghost()
                            .icon(IconName::Inbox)
                            .label(list_label.clone())
                            .on_click(move |_, window, cx| {
                                p2.update(cx, |state, cx| state.dismiss(window, cx));
                                w2.update(cx, |this, cx| this.open_scheduled_list(window, cx))
                                    .ok();
                            }),
                    )
            })
            .into_any_element()
    }
}

impl Render for Composer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let admitted = self.send_admitted(cx);
        let can_send = self.can_send(cx) && self.preview.is_none();
        let status: Option<(SharedString, bool)> = if let Some(notice) = &self.notice {
            Some((notice.clone(), true))
        } else if !admitted {
            Some((t("composer.sendBlockedSecureBackup"), true))
        } else {
            self.typing_line(cx).map(|line| (line.into(), false))
        };
        let (danger, muted) = (cx.theme().danger, cx.theme().muted_foreground);
        let status_color = move |warn: bool| if warn { danger } else { muted };
        let weak = cx.weak_entity();
        let mode_bar = self.mode_bar(cx);
        let attachments = self.attachment_row(cx);
        let suggestions = self.suggestion_list(cx);
        let previewing = self.preview.is_some();
        let editing = self.editing();
        let polls = admitted && matches!(self.key.kind, TimelineKind::Room { .. }) && !editing;
        let emoji = self.emoji_button(cx);
        let plus = self.plus_menu(polls, cx);
        let send_menu = (!editing).then(|| self.send_menu(cx));
        let editor = if previewing {
            self.preview_pane(cx)
        } else {
            div()
                .flex_1()
                .min_w_0()
                .child(Textarea::new(&self.input).on_paste(move |item, _, cx| {
                    weak.update(cx, |this, cx| this.paste(item, cx))
                        .unwrap_or(false)
                }))
                .into_any_element()
        };
        let theme = cx.theme();
        v_flex()
            .id("composer")
            .relative()
            .w_full()
            .flex_none()
            .px_3()
            .pb_3()
            .gap_2()
            .border_t_1()
            .border_color(theme.border)
            .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().accent))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_paths(paths.paths().to_vec(), false, cx);
            }))
            .children(suggestions)
            .child(
                div()
                    .h(px(STATUS_HEIGHT))
                    .w_full()
                    .flex_none()
                    .pt_1()
                    .text_xs()
                    .truncate()
                    .when_some(status, |d, (text, warn)| {
                        d.text_color(status_color(warn)).child(text)
                    }),
            )
            .children(mode_bar)
            .children(attachments)
            .child(
                h_flex()
                    .items_end()
                    .gap_1()
                    .child(plus)
                    .child(editor)
                    .child(emoji)
                    .child(
                        Button::new("send")
                            .primary()
                            .icon(IconName::ArrowUp)
                            .tooltip(t("action.send"))
                            .disabled(!can_send)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    )
                    .children(send_menu),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::after_sent;

    #[core::prelude::v1::test]
    fn text_typed_during_an_upload_is_kept() {
        assert_eq!(after_sent("caption", "caption"), "");
        assert_eq!(after_sent("caption and more", "caption"), " and more");
        assert_eq!(after_sent("something else", "caption"), "something else");
    }
}
