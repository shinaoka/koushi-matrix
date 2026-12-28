//! The GIF picker of the composer, and the GIF that waits to be sent. Core
//! queries the provider and fetches the pictures; this dialog shows what
//! `state.gif_picker` holds and asks. A chosen GIF waits in the composer, as in
//! the shipped client, and goes out as its link at the end of the message.

use std::{collections::HashSet, time::Duration};

use gpui_kit::{
    component::{
        ActiveTheme as _, Icon, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand},
    state::{
        ComposerDocument, ComposerInline, GifPickerFailureKind, GifPickerSearchState, GifQueryKind,
        GifRemoteMediaState, GifSearchResult,
    },
};

use super::Composer;
use crate::{
    gif_media::{self, GifImages, GifPicture},
    i18n::{t, tf},
    store::Store,
};

/// Results asked for at once.
pub const PAGE_LIMIT: u32 = 24;
/// How long typing may rest before the query is sent.
const DEBOUNCE: Duration = Duration::from_millis(250);
const COLUMNS: usize = 2;
const TILE_HEIGHT: f32 = 112.;
/// Decoded previews kept by the dialog: a few screens.
const PREVIEWS_KEPT: usize = 40;

/// The message id of what went wrong.
pub fn failure_text(kind: GifPickerFailureKind) -> &'static str {
    match kind {
        GifPickerFailureKind::MissingApiKey => "composer.gifErrorMissingKey",
        GifPickerFailureKind::InvalidApiKey => "composer.gifErrorInvalidKey",
        GifPickerFailureKind::RateLimited => "composer.gifErrorRateLimited",
        GifPickerFailureKind::OfflineOrUnreachable | GifPickerFailureKind::Timeout => {
            "composer.gifErrorOffline"
        }
        _ => "composer.gifErrorGeneric",
    }
}

/// What the text in the search field asks for.
pub fn query_of(text: &str) -> (GifQueryKind, String) {
    let text = text.trim();
    if text.is_empty() {
        (GifQueryKind::Trending, String::new())
    } else {
        (GifQueryKind::Search, text.to_owned())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    Left,
    Right,
    Up,
    Down,
}

/// Where the selection goes in a grid of `count` tiles in two columns. Nothing
/// is selected until a key asks for the first; the ends hold.
pub fn step(selected: Option<usize>, count: usize, step: Step) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let Some(at) = selected.filter(|at| *at < count) else {
        return Some(0);
    };
    Some(match step {
        Step::Left => at.saturating_sub(1),
        Step::Right => (at + 1).min(count - 1),
        Step::Up => {
            if at >= COLUMNS {
                at - COLUMNS
            } else {
                at
            }
        }
        Step::Down => {
            if at + COLUMNS < count {
                at + COLUMNS
            } else {
                at
            }
        }
    })
}

/// The next page of the shown results: the kind, the query that made them and
/// the offset. Nothing while another page is coming, while a changed query has
/// not been answered, or when the shown page is not the one the field asks for.
pub fn load_more(
    search: &GifPickerSearchState,
    asked: (GifQueryKind, &str),
    shown_query: &str,
    changing: bool,
) -> Option<(GifQueryKind, String, u32)> {
    let GifPickerSearchState::Ready {
        query_kind,
        has_more: true,
        next_offset,
        ..
    } = search
    else {
        return None;
    };
    (!changing && *query_kind == asked.0 && shown_query == asked.1)
        .then(|| (*query_kind, shown_query.to_owned(), *next_offset))
}

/// The document of a message that carries `gif_url` after what was written.
pub fn document_with_gif(document: &ComposerDocument, gif_url: &str) -> ComposerDocument {
    let blank = document.is_empty() || document.plain_body().trim().is_empty();
    let mut inlines = if blank {
        Vec::new()
    } else {
        document.inlines.clone()
    };
    inlines.push(ComposerInline::Text {
        text: if blank {
            gif_url.to_owned()
        } else {
            format!("\n{gif_url}")
        },
    });
    ComposerDocument::new(inlines)
}

/// A GIF chosen and waiting to be sent.
pub struct Pending {
    pub gif: GifSearchResult,
    pub images: Entity<GifImages>,
    /// Redraws the composer once the picture is decoded.
    _decoded: Subscription,
}

impl Pending {
    pub fn new(gif: GifSearchResult, cx: &mut Context<Composer>) -> Self {
        let images = GifImages::new(2, cx);
        let decoded = cx.observe(&images, |_, _, cx| cx.notify());
        Self {
            gif,
            images,
            _decoded: decoded,
        }
    }

    /// Gives the picture back.
    pub fn release(self, cx: &mut App) {
        self.images.update(cx, |images, cx| images.clear(cx));
    }
}

/// The strip above the input that shows the waiting GIF.
pub fn chip(composer: &Composer, cx: &mut Context<Composer>) -> Option<AnyElement> {
    let pending = composer.pending_gif()?;
    let (gif, images) = (pending.gif.clone(), pending.images.clone());
    let theme = cx.theme().clone();
    let media = {
        let cache = &composer.store.read(cx).state().gif_picker.media_cache;
        cache
            .get(&gif.media_url)
            .filter(|s| matches!(s, GifRemoteMediaState::Ready { .. }))
            .or_else(|| cache.get(&gif.preview_url))
            .cloned()
    };
    let picture = match media {
        Some(GifRemoteMediaState::Ready {
            source_ref,
            width,
            height,
            ..
        }) if !gif_media::is_oversize(width, height) => {
            match images.update(cx, |images, cx| images.get(&source_ref, cx)) {
                GifPicture::Ready(image) => Some(image),
                _ => None,
            }
        }
        _ => None,
    };
    let title = if gif.title.trim().is_empty() {
        t("composer.gifPendingLabel")
    } else {
        SharedString::from(gif.title.clone())
    };
    Some(
        h_flex()
            .id("composer-pending-gif")
            .test_support()
            .role(Role::Group)
            .aria_label(t("composer.gifPendingLabel"))
            .w_full()
            .gap_2()
            .px_2()
            .py_1()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .w(px(96.))
                    .h(px(64.))
                    .flex_none()
                    .rounded(px(4.))
                    .overflow_hidden()
                    .bg(theme.muted)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .map(|frame| match picture {
                        Some(image) => frame.child(
                            img(ImageSource::Render(image))
                                .size_full()
                                .object_fit(ObjectFit::Cover),
                        ),
                        None => frame.child(t("timeline.gifRemoteLoading")),
                    }),
            )
            .child(crate::ui::label(title).text_sm())
            .child(
                Button::new("composer-pending-gif-remove")
                    .xsmall()
                    .ghost()
                    .icon(Icon::empty().path("icons/x.svg"))
                    .tooltip(t("composer.gifPendingRemove"))
                    .on_click(cx.listener(|this, _, _, cx| this.clear_gif(cx))),
            )
            .into_any_element(),
    )
}

pub fn open(
    store: Entity<Store>,
    composer: WeakEntity<Composer>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| GifDialog::new(store, composer, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(t("composer.gifPicker"))
            .w(px(380.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

struct GifDialog {
    store: Entity<Store>,
    composer: WeakEntity<Composer>,
    search: Entity<InputState>,
    images: Entity<GifImages>,
    scroll: ScrollHandle,
    selected: Option<usize>,
    /// Previews Core was asked for.
    asked: HashSet<String>,
    /// The query the shown results answer.
    shown_query: String,
    /// A changed query is waiting for its turn or for Core's answer.
    changing: bool,
    /// The request id the shown results had when the last query was sent.
    answered_before: Option<u64>,
    debounce: Option<Task<()>>,
    /// The search field has been given the focus (once the dialog is drawn).
    focused: bool,
    _subscriptions: Vec<Subscription>,
}

fn request_id_of(search: &GifPickerSearchState) -> Option<u64> {
    match search {
        GifPickerSearchState::Idle => None,
        GifPickerSearchState::Loading { request_id, .. }
        | GifPickerSearchState::LoadingMore { request_id, .. }
        | GifPickerSearchState::Ready { request_id, .. }
        | GifPickerSearchState::Failed { request_id, .. } => Some(*request_id),
    }
}

impl GifDialog {
    fn new(
        store: Entity<Store>,
        composer: WeakEntity<Composer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = crate::ui::text_input("composer.gifSearch", window, cx);
        let typing = cx.subscribe_in(
            &search,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.selected = None;
                    this.query_later(cx);
                    cx.notify();
                }
                // The field has ruled out a key that confirms an IME candidate.
                InputEvent::PressEnter { .. } => this.choose_selected(window, cx),
                _ => {}
            },
        );
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let images = GifImages::new(PREVIEWS_KEPT, cx);
        let decoded = cx.observe(&images, |_, _, cx| cx.notify());
        let mut this = Self {
            store,
            composer,
            search,
            images,
            scroll: ScrollHandle::new(),
            selected: None,
            asked: HashSet::new(),
            shown_query: String::new(),
            changing: false,
            answered_before: None,
            debounce: None,
            focused: false,
            _subscriptions: vec![typing, observe, decoded],
        };
        if this.store.read(cx).state().gif_picker.api_key_configured {
            this.send_query(0, cx);
        }
        this
    }

    fn text(&self, cx: &App) -> String {
        self.search.read(cx).value().to_string()
    }

    /// Sends the query the field asks for after typing has rested.
    fn query_later(&mut self, cx: &mut Context<Self>) {
        if !self.store.read(cx).state().gif_picker.api_key_configured {
            return;
        }
        self.changing = true;
        self.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            this.update(cx, |this, cx| {
                this.debounce = None;
                this.send_query(0, cx);
            })
            .ok();
        }));
    }

    fn send_query(&mut self, offset: u32, cx: &mut Context<Self>) {
        let text = self.text(cx);
        let (kind, query) = query_of(&text);
        self.ask(kind, query, offset, cx);
    }

    fn ask(&mut self, kind: GifQueryKind, query: String, offset: u32, cx: &mut Context<Self>) {
        if offset == 0 {
            self.shown_query = query.clone();
            self.changing = true;
            self.answered_before = request_id_of(&self.store.read(cx).state().gif_picker.search);
        }
        self.store.read(cx).bridge().send(|request_id| {
            CoreCommand::App(AppCommand::QueryGifPicker {
                request_id,
                kind,
                query,
                offset,
                limit: PAGE_LIMIT,
            })
        });
    }

    /// Whether Core has answered the query that was sent last.
    fn settle(&mut self, cx: &App) {
        if self.changing
            && self.debounce.is_none()
            && request_id_of(&self.store.read(cx).state().gif_picker.search) != self.answered_before
        {
            self.changing = false;
        }
    }

    fn more(&mut self, cx: &mut Context<Self>) {
        self.settle(cx);
        let text = self.text(cx);
        let (kind, query) = query_of(&text);
        let search = self.store.read(cx).state().gif_picker.search.clone();
        if let Some((kind, query, offset)) =
            load_more(&search, (kind, &query), &self.shown_query, self.changing)
        {
            self.ask(kind, query, offset, cx);
            // The page being asked for is the same query.
            self.changing = false;
        }
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        self.send_query(0, cx);
    }

    fn settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::ui::close_dialog(window, cx);
        crate::settings::SettingsDialog::open_page(
            self.store.clone(),
            crate::settings::Page::Preferences,
            window,
            cx,
        );
    }

    fn pick(&mut self, gif: GifSearchResult, window: &mut Window, cx: &mut Context<Self>) {
        let composer = self.composer.clone();
        composer
            .update(cx, |composer, cx| composer.set_gif(gif, window, cx))
            .ok();
        crate::ui::close_dialog(window, cx);
    }

    fn results(&self, cx: &App) -> Vec<GifSearchResult> {
        match &self.store.read(cx).state().gif_picker.search {
            GifPickerSearchState::Ready { results, .. }
            | GifPickerSearchState::LoadingMore { results, .. } => results.clone(),
            _ => Vec::new(),
        }
    }

    fn choose_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let results = self.results(cx);
        if let Some(gif) = self.selected.and_then(|at| results.get(at)).cloned() {
            self.pick(gif, window, cx);
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let m = &event.keystroke.modifiers;
        if m.shift || m.control || m.alt || m.platform || self.search.read(cx).is_composing() {
            return;
        }
        let results = self.results(cx);
        let empty = self.text(cx).is_empty();
        let moved = match event.keystroke.key.as_str() {
            "left" if empty || self.selected.is_some() => Some(Step::Left),
            "right" if empty || self.selected.is_some() => Some(Step::Right),
            "up" => Some(Step::Up),
            "down" => Some(Step::Down),
            _ => None,
        };
        let Some(moved) = moved else { return };
        let before = self.selected;
        self.selected = step(self.selected, results.len(), moved);
        // Down at the last row asks for the next page.
        if moved == Step::Down && before == self.selected && before.is_some() {
            self.more(cx);
        }
        if let Some(at) = self.selected {
            // The rows follow the "Trending" title when it is shown.
            let title = matches!(
                self.store.read(cx).state().gif_picker.search,
                GifPickerSearchState::Ready {
                    query_kind: GifQueryKind::Trending,
                    ..
                } | GifPickerSearchState::LoadingMore {
                    query_kind: GifQueryKind::Trending,
                    ..
                }
            );
            self.scroll
                .scroll_to_item(at / COLUMNS + usize::from(title));
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn tile(&mut self, index: usize, gif: &GifSearchResult, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let media = self
            .store
            .read(cx)
            .state()
            .gif_picker
            .media_cache
            .get(&gif.preview_url)
            .cloned();
        let mut picture = None;
        match media {
            None => self.fetch(&gif.preview_url, cx),
            Some(GifRemoteMediaState::Ready {
                source_ref,
                width,
                height,
                ..
            }) if !gif_media::is_oversize(width, height) => {
                match self
                    .images
                    .update(cx, |images, cx| images.get(&source_ref, cx))
                {
                    GifPicture::Ready(image) => picture = Some(image),
                    GifPicture::Missing => self.fetch(&gif.preview_url, cx),
                    _ => {}
                }
            }
            _ => {}
        }
        let title = if gif.title.trim().is_empty() {
            gif.id.clone()
        } else {
            gif.title.trim().to_owned()
        };
        let label = tf("composer.gifSelect", &[("title", title.as_str())]);
        let chosen = gif.clone();
        let selected = self.selected == Some(index);
        div()
            .id(("gif", index))
            .test_support()
            .role(Role::Button)
            .aria_label(label)
            .flex_1()
            .min_w_0()
            .h(px(TILE_HEIGHT))
            .rounded(px(6.))
            .border_1()
            .border_color(if selected {
                theme.primary
            } else {
                gpui::transparent_black()
            })
            .bg(theme.muted)
            .overflow_hidden()
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .hover(move |tile| tile.border_color(theme.primary))
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .map(|tile| match picture {
                Some(image) => tile.child(
                    img(ImageSource::Render(image))
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                ),
                None => tile.child(t("timeline.gifRemoteLabel")),
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.pick(chosen.clone(), window, cx);
            }))
            .into_any_element()
    }

    /// Asks Core for a picture once.
    fn fetch(&mut self, url: &str, cx: &mut Context<Self>) {
        if self.asked.insert(url.to_owned()) {
            let url = url.to_owned();
            self.store.read(cx).bridge().send(|request_id| {
                CoreCommand::App(AppCommand::FetchRemoteGifMedia { request_id, url })
            });
        }
    }

    fn message(&self, id: &'static str, cx: &App) -> Div {
        v_flex()
            .w_full()
            .items_center()
            .gap_2()
            .py_6()
            .px_4()
            .text_center()
            .child(crate::ui::muted(t(id), cx))
    }

    fn settings_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("gif-open-settings")
            .small()
            .outline()
            .label(t("composer.gifErrorOpenSettings"))
            .on_click(cx.listener(|this, _, window, cx| this.settings(window, cx)))
    }

    fn body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let gif = self.store.read(cx).state().gif_picker.clone();
        let missing_key = !gif.api_key_configured
            || matches!(
                gif.search,
                GifPickerSearchState::Failed {
                    failure_kind: GifPickerFailureKind::MissingApiKey,
                    ..
                }
            );
        if missing_key {
            return self
                .message("composer.gifErrorMissingKey", cx)
                .child(self.settings_button(cx))
                .into_any_element();
        }
        match gif.search {
            GifPickerSearchState::Idle | GifPickerSearchState::Loading { .. } => {
                self.message("composer.gifLoading", cx).into_any_element()
            }
            GifPickerSearchState::Failed { failure_kind, .. } => {
                let action = if failure_kind == GifPickerFailureKind::InvalidApiKey {
                    self.settings_button(cx)
                } else {
                    Button::new("gif-retry")
                        .small()
                        .outline()
                        .label(t("composer.gifRetry"))
                        .on_click(cx.listener(|this, _, _, cx| this.retry(cx)))
                };
                self.message(failure_text(failure_kind), cx)
                    .child(action)
                    .into_any_element()
            }
            GifPickerSearchState::Ready {
                results,
                query_kind,
                has_more,
                ..
            } => self.grid(results, query_kind, Some(has_more), cx),
            GifPickerSearchState::LoadingMore {
                results,
                query_kind,
                ..
            } => self.grid(results, query_kind, None, cx),
        }
    }

    /// `more`: whether another page can be asked for; `None` while it comes.
    fn grid(
        &mut self,
        results: Vec<GifSearchResult>,
        kind: GifQueryKind,
        more: Option<bool>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if results.is_empty() {
            return self.message("composer.gifNoResults", cx).into_any_element();
        }
        let mut rows: Vec<AnyElement> = Vec::new();
        for (row, chunk) in results.chunks(COLUMNS).enumerate() {
            let mut line = h_flex().w_full().gap_1p5().flex_none();
            for (column, gif) in chunk.iter().enumerate() {
                line = line.child(self.tile(row * COLUMNS + column, gif, cx));
            }
            // A short last row keeps the width of a tile.
            for _ in chunk.len()..COLUMNS {
                line = line.child(div().flex_1());
            }
            rows.push(line.into_any_element());
        }
        let tail = match more {
            Some(true) => Some(
                h_flex()
                    .w_full()
                    .justify_center()
                    .flex_none()
                    .child(
                        Button::new("gif-more")
                            .small()
                            .outline()
                            .label(t("composer.gifLoadMore"))
                            .on_click(cx.listener(|this, _, _, cx| this.more(cx))),
                    )
                    .into_any_element(),
            ),
            None => Some(
                h_flex()
                    .w_full()
                    .justify_center()
                    .flex_none()
                    .child(crate::ui::muted(t("composer.gifLoading"), cx))
                    .into_any_element(),
            ),
            Some(false) => None,
        };
        let grid = v_flex()
            .id("gif-grid")
            .test_support()
            .track_scroll(&self.scroll)
            .w_full()
            .max_h(px(300.))
            .overflow_y_scroll()
            .gap_1p5()
            .p_2()
            .when(kind == GifQueryKind::Trending, |grid| {
                grid.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t("composer.gifTrending")),
                )
            })
            .children(rows)
            .children(tail);
        div()
            .relative()
            .w_full()
            .child(grid)
            .vertical_scrollbar(&self.scroll)
            .into_any_element()
    }
}

impl Render for GifDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focused {
            self.focused = true;
            self.search.update(cx, |input, cx| input.focus(window, cx));
        }
        self.settle(cx);
        let body = self.body(cx);
        v_flex()
            .id("gif-picker")
            .test_support()
            .w_full()
            .min_w_0()
            .gap_2()
            .capture_key_down(
                cx.listener(|this, event: &KeyDownEvent, _, cx| this.on_key(event, cx)),
            )
            .child(Input::new(&self.search))
            .child(body)
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .child(crate::ui::muted(t("composer.gifPoweredByGiphy"), cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready(kind: GifQueryKind, has_more: bool) -> GifPickerSearchState {
        GifPickerSearchState::Ready {
            request_id: 2,
            query_kind: kind,
            results: Vec::new(),
            has_more,
            next_offset: 24,
        }
    }

    #[core::prelude::v1::test]
    fn an_empty_field_asks_for_trending_and_text_for_a_search() {
        assert_eq!(query_of("  "), (GifQueryKind::Trending, String::new()));
        assert_eq!(query_of(" cat "), (GifQueryKind::Search, "cat".into()));
    }

    #[core::prelude::v1::test]
    fn failures_have_their_own_sentences() {
        assert_eq!(
            failure_text(GifPickerFailureKind::RateLimited),
            "composer.gifErrorRateLimited"
        );
        assert_eq!(
            failure_text(GifPickerFailureKind::Timeout),
            failure_text(GifPickerFailureKind::OfflineOrUnreachable)
        );
        assert_eq!(
            failure_text(GifPickerFailureKind::TooLarge),
            "composer.gifErrorGeneric"
        );
    }

    #[core::prelude::v1::test]
    fn the_selection_moves_over_the_grid_and_holds_at_the_ends() {
        assert_eq!(step(None, 0, Step::Down), None);
        assert_eq!(step(None, 5, Step::Down), Some(0));
        assert_eq!(step(Some(0), 5, Step::Right), Some(1));
        assert_eq!(step(Some(1), 5, Step::Down), Some(3));
        assert_eq!(step(Some(3), 5, Step::Down), Some(3));
        assert_eq!(step(Some(4), 5, Step::Right), Some(4));
        assert_eq!(step(Some(1), 5, Step::Up), Some(1));
        assert_eq!(step(Some(3), 5, Step::Up), Some(1));
        assert_eq!(step(Some(0), 5, Step::Left), Some(0));
        assert_eq!(step(Some(9), 5, Step::Left), Some(0));
    }

    #[core::prelude::v1::test]
    fn the_next_page_continues_the_query_that_made_the_shown_one() {
        let trending = (GifQueryKind::Trending, "");
        assert_eq!(
            load_more(&ready(GifQueryKind::Trending, true), trending, "", false),
            Some((GifQueryKind::Trending, String::new(), 24))
        );
        // Nothing more, or a page coming.
        assert_eq!(
            load_more(&ready(GifQueryKind::Trending, false), trending, "", false),
            None
        );
        let coming = GifPickerSearchState::LoadingMore {
            request_id: 3,
            query_kind: GifQueryKind::Trending,
            results: Vec::new(),
            has_more: true,
            next_offset: 24,
            requested_offset: 24,
        };
        assert_eq!(load_more(&coming, trending, "", false), None);
        // The field changed and the answer has not come.
        assert_eq!(
            load_more(&ready(GifQueryKind::Trending, true), trending, "", true),
            None
        );
        assert_eq!(
            load_more(
                &ready(GifQueryKind::Trending, true),
                (GifQueryKind::Search, "cat"),
                "",
                false
            ),
            None
        );
        assert_eq!(
            load_more(
                &ready(GifQueryKind::Search, true),
                (GifQueryKind::Search, "dog"),
                "cat",
                false
            ),
            None
        );
    }

    #[core::prelude::v1::test]
    fn a_gif_goes_after_the_text_or_alone() {
        let url = "https://media.example.invalid/a.gif";
        let alone = document_with_gif(&ComposerDocument::from_plain_text(" "), url);
        assert_eq!(alone.plain_body(), url);
        assert_eq!(
            document_with_gif(&ComposerDocument::new(Vec::new()), url).plain_body(),
            url
        );
        let after = document_with_gif(&ComposerDocument::from_plain_text("look"), url);
        assert_eq!(after.plain_body(), format!("look\n{url}"));
    }
}
