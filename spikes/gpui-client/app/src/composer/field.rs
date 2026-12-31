//! The one field a message is written in, wherever that is: the message
//! itself, the caption of a file, a message that waits to be sent. It holds
//! the text with its mentions, the formatting marks, math and preview, and
//! completes `@` names and `:shortcode` emoji.
//!
//! What the text is for (drafts, typing notices, sending) is its owner's.

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Icon, IconName,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{InlineToken, InputContent, InputEvent, Textarea, TextareaState},
        popover::Popover,
        scroll::ScrollableElement as _,
        tooltip::Tooltip,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    account_key,
    protocol::{
        AccountCommand, AppCommand, CoreCommand, ImagePacksRequest, event::ComposerPreview,
    },
    state::{
        ComposerDocument, ComposerSettings, ImagePacksLoadState, MentionCandidatesCompleteness,
        MentionSurface, MentionTarget, RoomMentionPermission, SettingsPatch, SettingsPatchScope,
        normalize_cjk_search_text,
    },
};

use super::{document, shortcode};
use crate::{
    emoji_picker::{PickedEmoji, emoji_picker_anchored},
    i18n::t,
    store::Store,
};

const MAX_SUGGESTIONS: usize = 6;
/// The height the completion list needs above the field.
const LIST_ROOM: f32 = 210.;

/// The inline and block marks of the formatting shortcuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Bold,
    Italic,
    Code,
    Link,
    Quote,
    List,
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

/// What a field is told by its owner.
pub struct FieldOptions {
    /// Tells the controls of several fields in one window apart; the message
    /// itself is 0.
    pub index: usize,
    pub room_id: String,
    pub surface: MentionSurface,
    pub placeholder: SharedString,
    /// The fewest and the most lines it is high.
    pub rows: (usize, usize),
    /// Pasted files and pictures are the owner's to attach.
    pub files: bool,
    /// Escape and Up that mean nothing here are reported to the owner instead
    /// of being left to whatever is around the field.
    pub report_keys: bool,
}

pub enum FieldEvent {
    Changed,
    /// Enter: send, or save.
    Submit,
    /// Files were pasted; `temporary` ones are ours to delete.
    Files {
        paths: Vec<std::path::PathBuf>,
        temporary: bool,
    },
    /// A file or picture was pasted into a field that cannot hold
    /// attachments; nothing was inserted and the draft is unchanged.
    FilesRefused,
    Escape,
    /// Up in an empty field.
    Up,
}

pub struct MessageField {
    store: Entity<Store>,
    index: usize,
    room_id: String,
    surface: MentionSurface,
    rows: (usize, usize),
    files: bool,
    report_keys: bool,
    input: Entity<TextareaState>,
    /// The completion list: mentions, or `:shortcode` emoji when
    /// `completing_emoji`.
    mention: Option<MentionState>,
    completing_emoji: bool,
    mention_asked: Option<String>,
    /// The room's image packs were asked of Core for the `:shortcode` list.
    packs_asked: bool,
    /// The text as the timeline will draw it, while the preview is shown.
    preview: Option<ComposerPreview>,
    /// Whether Core rendered `preview` with math on; a change re-renders it.
    preview_math: bool,
    /// Keys (Escape) reach the preview through this.
    preview_focus: FocusHandle,
    /// Where the field's card was drawn, to place the list where it fits.
    card: Rc<Cell<Bounds<Pixels>>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<FieldEvent> for MessageField {}

/// The field the keyboard was last put in.
#[derive(Default)]
struct LastFocused(Option<WeakEntity<MessageField>>);

impl Global for LastFocused {}

/// The field the keyboard is in, for the shortcuts that format.
pub fn focused(window: &Window, cx: &App) -> Option<Entity<MessageField>> {
    let field = cx.try_global::<LastFocused>()?.0.as_ref()?.upgrade()?;
    let this = field.read(cx);
    (this.is_focused(window, cx) || this.preview_focus.is_focused(window)).then_some(field)
}

impl MessageField {
    pub fn new(
        store: Entity<Store>,
        options: FieldOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let FieldOptions {
            index,
            room_id,
            surface,
            placeholder,
            rows,
            files,
            report_keys,
        } = options;
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(rows.0, rows.1)
                .submit_on_enter(true)
                .placeholder(placeholder)
        });
        if let Some(checker) = crate::spelling::checker() {
            input.update(cx, |input, cx| input.set_spell_checker(Some(checker), cx));
        }
        let typed = cx.subscribe(&input, |this, input, event, cx| match event {
            // Enter that confirms an IME candidate must never send.
            InputEvent::PressEnter { shift: false, .. }
                if !input.update(cx, |input, _| input.is_composing()) =>
            {
                cx.emit(FieldEvent::Submit)
            }
            InputEvent::Change => this.changed(cx),
            InputEvent::Focus => this.remember_focus(cx),
            _ => {}
        });
        let stored = cx.observe(&store, |this, _, cx| {
            if this.preview.is_some() && this.preview_math != this.math_on(cx) {
                this.render_preview(cx);
            }
            cx.notify();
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
        Self {
            store,
            index,
            room_id,
            surface,
            rows,
            files,
            report_keys,
            input,
            mention: None,
            completing_emoji: false,
            mention_asked: None,
            packs_asked: false,
            preview: None,
            preview_math: false,
            preview_focus: cx.focus_handle(),
            card: Rc::default(),
            _subscriptions: vec![typed, stored, keys],
        }
    }

    fn remember_focus(&self, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        cx.default_global::<LastFocused>().0 = Some(weak);
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_focus(cx);
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.input.focus_handle(cx).is_focused(window)
    }

    /// Whether an IME composition is open: its keys belong to the IME.
    pub fn is_composing(&self, cx: &App) -> bool {
        self.input.read(cx).is_composing()
    }

    pub fn input(&self) -> &Entity<TextareaState> {
        &self.input
    }

    pub fn text(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    pub fn is_empty(&self, cx: &App) -> bool {
        self.input.read(cx).value().is_empty()
    }

    pub fn content(&self, cx: &App) -> InputContent {
        self.input.read(cx).content()
    }

    pub fn document(&self, cx: &App) -> ComposerDocument {
        document::to_document(&self.content(cx))
    }

    /// Replaces what is written, with the caret at its end.
    pub fn set_content(
        &mut self,
        content: InputContent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let end = content.text().len();
        self.input.update(cx, |input, cx| {
            input.set_value(content, window, cx);
            input.set_selected_range(end..end, cx);
        });
        self.close_suggestions(cx);
    }

    /// Types text at the caret, as if the user had.
    pub fn insert(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.insert(text, window, cx));
        self.changed(cx);
        self.focus(window, cx);
    }

    /// Whose names `@` offers: an edit asks apart from the message.
    pub fn set_surface(&mut self, surface: MentionSurface) {
        self.surface = surface;
    }

    pub fn close_suggestions(&mut self, cx: &mut Context<Self>) {
        self.mention = None;
        self.mention_asked = None;
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.update_mention(&self.content(cx), cx);
        cx.emit(FieldEvent::Changed);
        cx.notify();
    }

    fn paste(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        if !self.files {
            // A field that cannot hold attachments refuses a copied file rather
            // than typing its name (or bytes) into the message (#2825).
            if item
                .entries()
                .iter()
                .any(|entry| !matches!(entry, ClipboardEntry::String(_)))
            {
                cx.emit(FieldEvent::FilesRefused);
                return true;
            }
            return false;
        }
        let mut consumed = false;
        for entry in item.entries() {
            let (paths, temporary) = match entry {
                ClipboardEntry::Image(image) => {
                    let extension = match image.format {
                        ImageFormat::Png => "png",
                        ImageFormat::Jpeg => "jpg",
                        ImageFormat::Webp => "webp",
                        ImageFormat::Gif => "gif",
                        _ => continue,
                    };
                    let drafts = self.store.read(cx).bridge().drafts();
                    let Some(path) =
                        drafts.and_then(|d| d.stash_image(&image.bytes, extension).ok())
                    else {
                        continue;
                    };
                    (vec![path], true)
                }
                ClipboardEntry::ExternalPaths(paths) => (paths.paths().to_vec(), false),
                ClipboardEntry::String(_) => continue,
            };
            cx.emit(FieldEvent::Files { paths, temporary });
            consumed = true;
        }
        consumed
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
            self.ask_image_packs(cx);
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
                    self.room_id.clone(),
                    self.surface,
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

    /// Custom emoji can only be offered once Core has listed the packs, which
    /// the pickers and the settings page otherwise do; ask once, the first
    /// time a `:shortcode` is typed, so completion does not depend on having
    /// opened one of them first.
    fn ask_image_packs(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.packs_asked, true) {
            return;
        }
        let store = self.store.read(cx);
        if matches!(
            store.state().image_packs.load,
            ImagePacksLoadState::Idle | ImagePacksLoadState::Failed { .. }
        ) {
            let room_id = Some(self.room_id.clone());
            store.bridge().send(|request_id| {
                CoreCommand::Account(AccountCommand::ImagePacks {
                    request_id,
                    request: ImagePacksRequest::List { room_id },
                })
            });
        }
    }

    /// Whether the packs were asked of Core for completion.
    pub fn asked_image_packs(&self) -> bool {
        self.packs_asked
    }

    /// The custom emoji (shortcode, body) the room's packs offer.
    fn custom_emoji(&self, cx: &App) -> Vec<(String, String)> {
        self.custom_emoji_items(cx)
            .into_iter()
            .map(|(shortcode, body, _)| (shortcode, body))
            .collect()
    }

    /// (shortcode, body, image url) of the room's custom emoji.
    fn custom_emoji_items(&self, cx: &App) -> Vec<(String, String, String)> {
        let state = self.store.read(cx).state();
        let view = koushi_gpui_bridge::state::resolve_image_packs_view(&state.image_packs);
        let packs = view
            .by_room
            .get(&self.room_id)
            .cloned()
            .unwrap_or(view.default);
        packs
            .emoticon_sections
            .iter()
            .flat_map(|section| section.items.iter())
            .map(|item| (item.shortcode.clone(), item.body.clone(), item.url.clone()))
            .collect()
    }

    fn mention_loading(&self, cx: &App) -> bool {
        if self.completing_emoji || self.mention.is_none() {
            return false;
        }
        self.store
            .read(cx)
            .state()
            .mention_candidates
            .target(&self.room_id, self.surface)
            .is_some_and(|target| {
                matches!(
                    target.completeness,
                    MentionCandidatesCompleteness::Loading | MentionCandidatesCompleteness::Partial
                )
            })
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
        let Some(target) = state.mention_candidates.target(&self.room_id, self.surface) else {
            return Vec::new();
        };
        let include_room = target.room_mention_allowed == RoomMentionPermission::Allowed
            && room_mention_matches(&mention.query);
        let user_limit = MAX_SUGGESTIONS.saturating_sub(usize::from(include_room));
        let mut out = Vec::new();
        for candidate in target.candidates.iter().take(user_limit) {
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
        if include_room {
            out.push(Suggestion {
                kind: SuggestionKind::Mention(MentionTarget::RoomMention {
                    display_label: "room".into(),
                }),
                label: "@room".into(),
                detail: t("composer.mentionRoomNotificationDescription"),
            });
        }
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

    /// Keys that mean something here before the input sees them.
    fn intercept(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.preview.is_some()
            && self.preview_focus.is_focused(window)
            && keystroke.key == "escape"
            && keystroke.modifiers == Modifiers::default()
        {
            self.toggle_preview(window, cx);
            return true;
        }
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
            if self.report_keys {
                cx.emit(FieldEvent::Escape);
                return true;
            }
        }
        if key == "up" && plain && self.report_keys && self.is_empty(cx) {
            cx.emit(FieldEvent::Up);
            return true;
        }
        false
    }

    /// Wraps the selection in Markdown, or removes the marks again when they
    /// already surround it. Only the marks are inserted, so mentions inside
    /// the selection stay tokens, and every step is an undoable edit.
    pub fn format(&mut self, format: Format, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview.is_some() || self.is_composing(cx) {
            return;
        }
        // One command is one undo step, however many edits it makes.
        self.input.update(cx, |input, _| input.begin_undo_group());
        apply_format(&self.input, format, window, cx);
        self.input.update(cx, |input, _| input.end_undo_group());
        self.changed(cx);
        self.focus(window, cx);
    }

    /// Puts a picked emoji at the caret. A custom emoji goes in as `:name:`,
    /// which Core resolves against the image packs when the message is sent.
    pub fn insert_emoji(
        &mut self,
        pick: &PickedEmoji,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preview.is_none() {
            let text = match pick {
                PickedEmoji::Unicode(text) => text.clone(),
                PickedEmoji::Custom { shortcode, .. } => format!(":{shortcode}:"),
            };
            self.insert(text, window, cx);
        }
    }

    fn insert_mention_trigger(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview.is_none() && !self.is_composing(cx) {
            self.insert("@".to_owned(), window, cx);
        }
    }

    /// The HTML Core made for the preview, as the preview pane hands it on.
    pub fn preview_html(&self) -> Option<String> {
        match self.preview.as_ref()? {
            ComposerPreview::Message { formatted, .. } => {
                formatted.as_ref().map(|formatted| formatted.html.clone())
            }
            _ => None,
        }
    }

    /// Shortcodes of custom emoji in the draft that the room's packs resolve.
    pub fn resolved_emoji_codes(&self, cx: &App) -> Vec<String> {
        let text = self.text(cx);
        let items = self.custom_emoji_items(cx);
        let mut found: Vec<String> = Vec::new();
        for piece in text.split(':') {
            if items.iter().any(|(code, ..)| code == piece) && !found.iter().any(|f| f == piece) {
                found.push(piece.to_owned());
            }
        }
        found
    }

    /// Whether the preview of the draft is shown instead of the input.
    pub fn previewing(&self) -> bool {
        self.preview.is_some()
    }

    /// Shows the draft as the timeline will draw it, or goes back to writing.
    /// Core renders it with the send path's own builder, so it cannot differ
    /// from the sent message. The input keeps its text, selection and undo.
    pub fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview.take().is_some() {
            self.focus(window, cx);
            cx.notify();
            return;
        }
        if self.is_composing(cx) {
            return;
        }
        self.render_preview(cx);
        self.mention = None;
        window.focus(&self.preview_focus, cx);
        cx.notify();
    }

    fn render_preview(&mut self, cx: &App) {
        let document = document::to_document(&self.input.read(cx).content());
        let state = self.store.read(cx).state().clone();
        self.preview_math = state.settings.values.composer.math_mode;
        self.preview = Some(if document.is_empty() {
            ComposerPreview::Empty
        } else {
            koushi_gpui_bridge::drafts::render_preview(document, &state, &self.room_id)
        });
    }

    fn math_on(&self, cx: &App) -> bool {
        self.store
            .read(cx)
            .state()
            .settings
            .values
            .composer
            .math_mode
    }

    /// Math mode is an app setting Core keeps; the patch carries the account's
    /// recent emoji unchanged, as the shipped client's does.
    fn set_math(&mut self, on: bool, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let next = ComposerSettings {
            math_mode: on,
            recent_emojis: store.state().settings.values.composer.recent_emojis.clone(),
        };
        store.bridge().send(|request_id| {
            CoreCommand::App(AppCommand::UpdateSettings {
                request_id,
                patch: SettingsPatch {
                    scope: Some(SettingsPatchScope::App),
                    composer: Some(next),
                    ..Default::default()
                },
            })
        });
    }

    /// The completion list, placed on the card around this field.
    pub fn suggestion_list(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let suggestions = self.suggestions(cx);
        let loading = self.mention_loading(cx);
        if suggestions.is_empty() && !loading {
            return None;
        }
        let selected = self.mention.as_ref().map_or(0, |m| m.selected);
        let theme = cx.theme().clone();
        let make_row = |index: usize, s: Suggestion, cx: &mut Context<Self>| -> AnyElement {
            crate::ui::list_row(("mention-option", index), index == selected, cx)
                .child(div().flex_none().child(s.label))
                .child(
                    crate::ui::label(s.detail)
                        .text_xs()
                        .text_color(theme.muted_foreground),
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| this.pick_mention(index, window, cx)),
                )
                .into_any_element()
        };
        let section_heading = |id: &'static str, title: SharedString| -> AnyElement {
            div()
                .id(id)
                .test_support()
                .px_2()
                .pt_1()
                .pb_0p5()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.muted_foreground)
                .child(title.clone())
                .test_text(title)
                .into_any_element()
        };
        let mut items: Vec<AnyElement> = Vec::new();
        if self.completing_emoji {
            for (index, s) in suggestions.into_iter().enumerate() {
                items.push(make_row(index, s, cx));
            }
        } else {
            let mut users = Vec::new();
            let mut room_mentions = Vec::new();
            for (index, s) in suggestions.into_iter().enumerate() {
                match s.kind {
                    SuggestionKind::Mention(MentionTarget::RoomMention { .. }) => {
                        room_mentions.push((index, s));
                    }
                    _ => users.push((index, s)),
                }
            }
            if !users.is_empty() {
                items.push(section_heading(
                    "mention-section-users",
                    t("composer.mentionUsers"),
                ));
                for (index, s) in users {
                    items.push(make_row(index, s, cx));
                }
            }
            if !room_mentions.is_empty() {
                items.push(section_heading(
                    "mention-section-room",
                    t("composer.mentionRoomNotification"),
                ));
                for (index, s) in room_mentions {
                    items.push(make_row(index, s, cx));
                }
            }
            if loading {
                let text = t("composer.mentionLoading");
                items.push(
                    div()
                        .id("mention-loading")
                        .test_support()
                        .px_2()
                        .py_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(text.clone())
                        .test_text(text)
                        .into_any_element(),
                );
            }
        }
        // Above the text, unless the window ends there.
        let above = self.card.get().top() >= px(LIST_ROOM);
        let list = v_flex()
            .id("mention-list")
            .test_support()
            .absolute()
            .map(|this| {
                if above {
                    this.bottom_full()
                } else {
                    this.top_full()
                }
            })
            .left_3()
            .my_1()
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
            .children(items);
        // Clear of whatever the field scrolls in, above the dialog it is in and
        // below any other.
        Some(
            deferred(list)
                .with_priority(base::layer_priority(base::POPUP_PRIORITY))
                .into_any_element(),
        )
    }

    /// The draft as a sent message is drawn: Core's formatted body through the
    /// timeline's sanitiser. Escape, the toggle, or a click goes back.
    fn preview_pane(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let ring = self.focus_ring(self.preview_focus.is_focused(window), cx);
        let note = |text: SharedString| {
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(text)
                .into_any_element()
        };
        let body = match &self.preview {
            Some(ComposerPreview::Message {
                body, formatted, ..
            }) => {
                let html = match (formatted, body) {
                    (Some(formatted), _) => formatted.html.clone(),
                    (None, Some(body)) => crate::row::body::escape(body).replace('\n', "<br>"),
                    (None, None) => String::new(),
                };
                crate::row::message_text(
                    "composer-preview-text",
                    &html,
                    false,
                    16.,
                    &self.store,
                    cx,
                )
                .selectable(true)
                .into_any_element()
            }
            Some(ComposerPreview::NotPreviewable) => note(t("composer.previewNotAvailable")),
            _ => note(t("composer.previewEmpty")),
        };
        let scroll = div()
            .w_full()
            .min_w_0()
            .max_h(px(240.))
            .overflow_y_scrollbar()
            .id(numbered("composer-preview-scroll", self.index))
            .px(px(10.))
            .py(px(12.))
            .child(body);
        div()
            .id(numbered("composer-preview", self.index))
            .test_support()
            .track_focus(&self.preview_focus)
            .w_full()
            .min_w_0()
            .min_h(px(24. * self.rows.0 as f32 + 10.))
            .cursor_text()
            .border_2()
            .border_color(ring)
            // A click means "edit this", as in the shipped client, unless it
            // ended a text selection (the pointer moved between down and up).
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                let moved = match event {
                    ClickEvent::Mouse(m) => {
                        (m.up.position.x - m.down.position.x).abs() > px(3.)
                            || (m.up.position.y - m.down.position.y).abs() > px(3.)
                    }
                    _ => false,
                };
                if !moved {
                    this.toggle_preview(window, cx);
                }
            }))
            .child(scroll)
            .into_any_element()
    }

    /// The shipped editor's focus style: an inset 2pt ring, brand at 45%.
    fn focus_ring(&self, focused: bool, cx: &App) -> Hsla {
        if focused {
            cx.theme().primary.opacity(0.45)
        } else {
            gpui_kit::transparent_black()
        }
    }

    /// Bold, italic, link, list, quote, code.
    fn format_buttons(&self, disabled: bool, cx: &mut Context<Self>) -> Vec<Button> {
        [
            (
                "format-bold",
                "icons/bold.svg",
                "composer.bold",
                Format::Bold,
            ),
            (
                "format-italic",
                "icons/italic.svg",
                "composer.italic",
                Format::Italic,
            ),
            (
                "format-link",
                "icons/link-2.svg",
                "composer.link",
                Format::Link,
            ),
            (
                "format-list",
                "icons/list.svg",
                "composer.list",
                Format::List,
            ),
            (
                "format-quote",
                "icons/text-quote.svg",
                "composer.quote",
                Format::Quote,
            ),
            (
                "format-code",
                "icons/code-xml.svg",
                "composer.code",
                Format::Code,
            ),
        ]
        .map(|(id, path, label, format)| {
            Button::new(numbered(id, self.index))
                .ghost()
                .icon(Icon::empty().path(path))
                .tooltip(t(label))
                .disabled(disabled)
                .on_click(cx.listener(move |this, _, window, cx| this.format(format, window, cx)))
        })
        .into()
    }

    fn math_chip(&self, cx: &mut Context<Self>) -> AnyElement {
        let math = self.math_on(cx);
        let theme = cx.theme().clone();
        let brand_weak: Hsla = rgb(crate::theme::tokens(cx).brand_weak).into();
        // The switch: a 26x15 track with a 9pt thumb that moves 11pt.
        let track = {
            let on_colour = theme.primary;
            div()
                .relative()
                .flex_none()
                .w(px(26.))
                .h(px(15.))
                .rounded_full()
                .border_1()
                .border_color(if math { on_colour } else { theme.border })
                .bg(if math { brand_weak } else { theme.muted })
                .child(
                    div()
                        .absolute()
                        .top(px(2.))
                        .left(px(if math { 13. } else { 2. }))
                        .size(px(9.))
                        .rounded_full()
                        .bg(if math {
                            on_colour
                        } else {
                            theme.muted_foreground
                        }),
                )
        };
        let math_label = if math {
            t("composer.mathModeOn")
        } else {
            t("composer.mathModeOff")
        };
        tool_chip(
            numbered("composer-math", self.index),
            Role::Switch,
            math_label.clone(),
            math,
            cx,
        )
        .ml_auto()
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                this.set_math(!math, cx);
            }
        }))
        .tooltip({
            let label = math_label.clone();
            move |window, cx| Tooltip::new(label.clone()).build(window, cx)
        })
        .child(Icon::empty().path("icons/sigma.svg").size_4())
        .child(t("composer.mathMode"))
        .child(track)
        .on_click(cx.listener(move |this, _, _, cx| this.set_math(!math, cx)))
        .test_support()
        .into_any_element()
    }

    /// Bold, italic, link, list, quote, code; `sender`; Math; Preview.
    pub fn tools(&self, sender: Option<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        let previewing = self.preview.is_some();
        let theme = cx.theme().clone();
        let faint = crate::theme::tokens(cx).faint;
        let preview_chip = tool_chip(
            numbered("composer-preview-toggle", self.index),
            Role::Button,
            t("composer.preview"),
            previewing,
            cx,
        )
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                this.toggle_preview(window, cx);
            }
        }))
        .child(Icon::new(IconName::Eye).size_4())
        .child(t("composer.preview"))
        .on_click(cx.listener(|this, _, window, cx| this.toggle_preview(window, cx)))
        .test_support();
        h_flex()
            .id(numbered("composer-tools", self.index))
            .w_full()
            .min_h(px(36.))
            .px_2()
            .gap_1()
            .flex_wrap()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .text_color(rgb(faint))
            .children(self.format_buttons(previewing, cx))
            .children(sender)
            .child(self.math_chip(cx))
            .child(preview_chip)
            .into_any_element()
    }

    fn emoji_button(&self, disabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.clone();
        let weak = cx.weak_entity();
        Popover::new(numbered("emoji-popover", self.index))
            .anchor(Anchor::BottomLeft)
            .trigger(
                Button::new(numbered("emoji", self.index))
                    .ghost()
                    .icon(Icon::empty().path("icons/face-slightly-smiling.svg"))
                    .disabled(disabled)
                    .tooltip(t("composer.emoji")),
            )
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let weak = weak.clone();
                emoji_picker_anchored(
                    "emoji-picker",
                    store.clone(),
                    Anchor::BottomLeft,
                    move |pick, window, cx| {
                        weak.update(cx, |this, cx| this.insert_emoji(&pick, window, cx))
                            .ok();
                        popover.update(cx, |state, cx| state.dismiss(window, cx));
                    },
                )
            })
            .into_any_element()
    }

    /// The custom emoji the draft names, as the shipped client lists them
    /// above the footer: each once, with its picture.
    pub fn resolved_emoji(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.preview.is_some() {
            return None;
        }
        let text = self.input.read(cx).value().to_string();
        if !text.contains(':') {
            return None;
        }
        let known = self.custom_emoji_items(cx);
        let mut seen: Vec<(String, String)> = Vec::new();
        for piece in text.split(':').skip(1) {
            if let Some((code, _, url)) = known.iter().find(|(code, ..)| code == piece)
                && !seen.iter().any(|(seen_code, _)| seen_code == code)
            {
                seen.push((code.clone(), url.clone()));
            }
        }
        if seen.is_empty() {
            return None;
        }
        let theme = cx.theme().clone();
        let chips: Vec<AnyElement> = seen
            .into_iter()
            .map(|(code, url)| {
                let picture = crate::avatar::emoji_image(&self.store, &url, cx);
                h_flex()
                    .gap(px(4.))
                    .items_center()
                    .px(px(7.))
                    .py(px(2.))
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.muted)
                    .text_xs()
                    .children(picture.map(|picture| {
                        img(ImageSource::Render(picture))
                            .size(px(18.))
                            .object_fit(ObjectFit::Contain)
                    }))
                    .child(format!(":{code}:"))
                    .into_any_element()
            })
            .collect();
        Some(
            h_flex()
                .id(numbered("composer-resolved-emojis", self.index))
                .test_support()
                .w_full()
                .flex_wrap()
                .gap(px(6.))
                .px(px(10.))
                .py(px(4.))
                .border_t_1()
                .border_color(theme.border)
                .children(chips)
                .into_any_element(),
        )
    }

    /// The text, or its preview.
    pub fn editor(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.preview.is_some() {
            return self.preview_pane(window, cx);
        }
        let weak = cx.weak_entity();
        let ring = self.focus_ring(self.is_focused(window, cx), cx);
        div()
            .w_full()
            .min_w_0()
            .border_2()
            .border_color(ring)
            .child(
                Textarea::new(&self.input)
                    .appearance(false)
                    .bordered(false)
                    .on_paste(move |item, _, cx| {
                        weak.update(cx, |this, cx| this.paste(item, cx))
                            .unwrap_or(false)
                    }),
            )
            .into_any_element()
    }

    /// The buttons that put something at the caret: a mention, an emoji.
    pub fn insert_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let previewing = self.preview.is_some();
        vec![
            Button::new(numbered("mention", self.index))
                .ghost()
                .icon(Icon::empty().path("icons/at-sign.svg"))
                .tooltip(t("composer.mention"))
                .disabled(previewing)
                .on_click(
                    cx.listener(|this, _, window, cx| this.insert_mention_trigger(window, cx)),
                )
                .into_any_element(),
            self.emoji_button(previewing, cx),
        ]
    }

    /// Goes into the card around the field; it notes where the card is.
    pub fn card_probe(&self) -> impl IntoElement + use<> {
        let card = self.card.clone();
        canvas(move |bounds, _, _| card.set(bounds), |_, _, _, _| {})
            .absolute()
            .size_full()
    }
}

/// The field in a card of its own. The message composer puts the same parts
/// into its larger card instead.
impl Render for MessageField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        v_flex()
            .id(numbered("message-field", self.index))
            .test_support()
            .relative()
            .w_full()
            .flex_none()
            .border_1()
            .border_color(theme.border)
            .rounded(px(8.))
            .bg(theme.background)
            .child(self.card_probe())
            .children(self.suggestion_list(cx))
            .child(self.tools(None, cx))
            .child(
                h_flex()
                    .w_full()
                    .items_end()
                    .child(div().flex_1().min_w_0().child(self.editor(window, cx)))
                    .child(h_flex().flex_none().p_1().children(self.insert_buttons(cx))),
            )
            .children(self.resolved_emoji(cx))
    }
}

/// The id of a control that every input has: the message's is 0.
fn numbered(id: &'static str, n: usize) -> ElementId {
    if n == 0 { id.into() } else { (id, n).into() }
}

/// One labelled button of the tool bar.
fn tool_chip(
    id: impl Into<ElementId>,
    role: Role,
    label: SharedString,
    on: bool,
    cx: &App,
) -> Stateful<Div> {
    let brand_weak: Hsla = rgb(crate::theme::tokens(cx).brand_weak).into();
    let on_colour = cx.theme().primary;
    let (fg, border) = if on {
        (on_colour, on_colour)
    } else {
        (cx.theme().muted_foreground, cx.theme().border)
    };
    let back = if on {
        brand_weak
    } else {
        cx.theme().background
    };
    h_flex()
        .id(id)
        .role(role)
        .aria_label(label)
        .focusable()
        .flex_none()
        .h(px(28.))
        .px_2()
        .gap(px(6.))
        .items_center()
        .rounded(px(6.))
        .border_1()
        .border_color(border)
        .bg(back)
        .text_color(fg)
        .text_xs()
        .font_weight(FontWeight::BOLD)
        .cursor_pointer()
        .hover(move |d| d.border_color(on_colour))
}

fn room_mention_matches(query: &str) -> bool {
    "room".starts_with(&normalize_cjk_search_text(query))
}

/// The edits of one formatting command.
fn apply_format(input: &Entity<TextareaState>, format: Format, window: &mut Window, cx: &mut App) {
    let (range, text) = {
        let input = input.read(cx);
        (input.selected_range(), input.value().to_string())
    };
    let (start, end) = (range.start.min(range.end), range.start.max(range.end));
    let selected = &text[start..end];
    let edit =
        |this: &Entity<TextareaState>, at: usize, text: &str, window: &mut Window, cx: &mut App| {
            this.update(cx, |input, cx| {
                input.set_selected_range(at..at, cx);
                input.insert(text.to_owned(), window, cx);
            });
        };
    let remove = |this: &Entity<TextareaState>,
                  range: std::ops::Range<usize>,
                  window: &mut Window,
                  cx: &mut App| {
        this.update(cx, |input, cx| {
            input.set_selected_range(range, cx);
            input.replace("", window, cx);
        });
    };
    let select = |this: &Entity<TextareaState>, range: std::ops::Range<usize>, cx: &mut App| {
        this.update(cx, |input, cx| input.set_selected_range(range, cx));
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
                    input,
                    start,
                    &format!("{mark}{placeholder}{mark}"),
                    window,
                    cx,
                );
                select(input, start + marks..start + marks + placeholder.len(), cx);
            } else if start >= marks
                && text[..start].ends_with(mark)
                && text[end..].starts_with(mark)
            {
                remove(input, end..end + marks, window, cx);
                remove(input, start - marks..start, window, cx);
                select(input, start - marks..end - marks, cx);
            } else {
                edit(input, end, mark, window, cx);
                edit(input, start, mark, window, cx);
                select(input, start + marks..end + marks, cx);
            }
        }
        Format::Code if !selected.contains('\n') => {
            if start == end {
                edit(input, start, "`code`", window, cx);
                select(input, start + 1..start + 5, cx);
            } else if start >= 1 && text[..start].ends_with('`') && text[end..].starts_with('`') {
                remove(input, end..end + 1, window, cx);
                remove(input, start - 1..start, window, cx);
                select(input, start - 1..end - 1, cx);
            } else {
                edit(input, end, "`", window, cx);
                edit(input, start, "`", window, cx);
                select(input, start + 1..end + 1, cx);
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
            edit(input, end, &format!("\n{fence}{close}"), window, cx);
            let opening = format!("{lead}{fence}\n");
            edit(input, start, &opening, window, cx);
            select(input, start + opening.len()..end + opening.len(), cx);
        }
        Format::Link => {
            if start == end {
                edit(input, start, "[link](https://)", window, cx);
                select(input, start + 1..start + 5, cx);
            } else {
                edit(input, end, "](https://)", window, cx);
                edit(input, start, "[", window, cx);
                let caret = end + 1 + "](https://".len();
                select(input, caret..caret, cx);
            }
        }
        Format::Quote | Format::List => {
            // What the formatter already reads as marked: a bare `>`
            // is a quote, `- ` and `* ` are list items; spaces only
            // are skipped (the shipped client's rule).
            let prefix = if format == Format::Quote { "> " } else { "- " };
            let marked = |line: &str| {
                let line = line.trim_start_matches(' ');
                if format == Format::Quote {
                    line.starts_with('>')
                } else {
                    line.starts_with("- ") || line.starts_with("* ")
                }
            };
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
            let added = at.len() * prefix.len();
            for position in at.into_iter().rev() {
                edit(input, position, prefix, window, cx);
            }
            select(input, start + added.min(prefix.len())..end + added, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn room_mention_suggestion_matches_either_width() {
        assert!(room_mention_matches("room"));
        assert!(room_mention_matches("ｒｏｏｍ"));
        assert!(room_mention_matches("ｒｏ"));
        assert!(!room_mention_matches("person"));
    }
}
