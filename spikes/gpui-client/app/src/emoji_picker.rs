//! The emoji picker: search, categories, keyboard navigation, the emojis the
//! user picked lately (kept by Core in the account settings), and the custom
//! emoji of image packs (Core lists them in `image_packs`).
//!
//! The Unicode data is the `emojis` crate (the same data set family as the
//! shipping client's emojibase), not a hand-written table. The grid is
//! virtualised by rows.
//!
//! Put it inside a kit `Popover`; the popover's owner closes it from `on_pick`.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::{Arc, LazyLock},
};

use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _, h_flex,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        tooltip::Tooltip,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::lookup_renderable_thumbnail;
use koushi_gpui_bridge::{
    protocol::{AccountCommand, AppCommand, CoreCommand, ImagePacksRequest},
    state::{
        ComposerSettings, ImagePackScope, ImagePacksLoadState, SettingsPatch, SettingsPatchScope,
    },
};
use koushi_state::{AvatarThumbnailState, normalize_cjk_search_text, resolve_image_packs_view};

use crate::{i18n::t, store::Store};

const CELL: f32 = 32.;
const DEFAULT_WIDTH: f32 = 284.;
/// Core keeps this many recent emojis.
pub const MAX_RECENT: usize = 24;

/// What the user picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickedEmoji {
    Unicode(String),
    Custom { shortcode: String, mxc_uri: String },
}

/// The picker, to be placed in a popover's content. `id` keys its state, so it
/// starts fresh each time the popover opens.
pub fn emoji_picker(
    id: impl Into<ElementId>,
    store: Entity<Store>,
    on_pick: impl Fn(PickedEmoji, &mut Window, &mut App) + 'static,
) -> AnyElement {
    EmojiPicker {
        id: id.into(),
        store,
        on_pick: Rc::new(on_pick),
    }
    .into_any_element()
}

#[derive(IntoElement)]
struct EmojiPicker {
    id: ElementId,
    store: Entity<Store>,
    on_pick: Rc<dyn Fn(PickedEmoji, &mut Window, &mut App)>,
}

impl RenderOnce for EmojiPicker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let store = self.store;
        let state = window.use_keyed_state(self.id, cx, move |window, cx| {
            EmojiPickerState::new(store, window, cx)
        });
        state.update(cx, |state, _| state.on_pick = self.on_pick);
        state
    }
}

// ---------------------------------------------------------------- data

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Category {
    Recent,
    Custom,
    People,
    Nature,
    Foods,
    Activity,
    Places,
    Objects,
    Symbols,
    Flags,
}

impl Category {
    const UNICODE: [Category; 8] = [
        Category::People,
        Category::Nature,
        Category::Foods,
        Category::Activity,
        Category::Places,
        Category::Objects,
        Category::Symbols,
        Category::Flags,
    ];

    fn label(self) -> SharedString {
        t(match self {
            Category::Recent => "composer.emojiRecent",
            Category::Custom => "emoji.customPacks",
            Category::People => "emoji.category.people",
            Category::Nature => "emoji.category.nature",
            Category::Foods => "emoji.category.foods",
            Category::Activity => "emoji.category.activity",
            Category::Places => "emoji.category.places",
            Category::Objects => "emoji.category.objects",
            Category::Symbols => "emoji.category.symbols",
            Category::Flags => "emoji.category.flags",
        })
    }

    /// The glyph on the category's jump button.
    fn glyph(self) -> &'static str {
        match self {
            Category::Recent => "🕘",
            Category::Custom => "⭐",
            Category::People => "😀",
            Category::Nature => "🐻",
            Category::Foods => "🍔",
            Category::Activity => "⚽",
            Category::Places => "🌍",
            Category::Objects => "💡",
            Category::Symbols => "🔣",
            Category::Flags => "🏁",
        }
    }
}

fn unicode_category(group: emojis::Group) -> Category {
    match group {
        emojis::Group::SmileysAndEmotion | emojis::Group::PeopleAndBody => Category::People,
        emojis::Group::AnimalsAndNature => Category::Nature,
        emojis::Group::FoodAndDrink => Category::Foods,
        emojis::Group::Activities => Category::Activity,
        emojis::Group::TravelAndPlaces => Category::Places,
        emojis::Group::Objects => Category::Objects,
        emojis::Group::Symbols => Category::Symbols,
        emojis::Group::Flags => Category::Flags,
    }
}

/// The default-skin emojis of each category, built once.
static CATALOG: LazyLock<Vec<(Category, Vec<&'static emojis::Emoji>)>> = LazyLock::new(|| {
    Category::UNICODE
        .iter()
        .map(|&category| {
            let list = emojis::iter()
                .filter(|e| unicode_category(e.group()) == category)
                .filter(|e| e.skin_tone().is_none_or(|t| t == emojis::SkinTone::Default))
                .collect();
            (category, list)
        })
        .collect()
});

#[derive(Clone, Debug, PartialEq, Eq)]
struct Cell {
    pick: PickedEmoji,
    /// Shown in the cell: the emoji itself, or the start of a custom shortcode.
    glyph: SharedString,
    /// The tooltip: the emoji's name or `:shortcode:`.
    label: SharedString,
}

struct Section {
    category: Category,
    /// A custom pack's own title, if it has one.
    title: Option<SharedString>,
    cells: Vec<Cell>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    Header { section: usize },
    Cells(std::ops::Range<usize>),
}

/// Flattens sections into one cell list and grid rows.
fn layout(sections: &[Section], columns: usize) -> (Vec<Cell>, Vec<Row>) {
    let mut cells = Vec::new();
    let mut rows = Vec::new();
    for (index, section) in sections.iter().enumerate() {
        if section.cells.is_empty() {
            continue;
        }
        rows.push(Row::Header { section: index });
        for chunk in section.cells.chunks(columns) {
            let start = cells.len();
            cells.extend(chunk.iter().cloned());
            rows.push(Row::Cells(start..cells.len()));
        }
    }
    (cells, rows)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Move {
    Left,
    Right,
    Up,
    Down,
}

/// Where the selection goes. Up and down keep the column where the other row
/// is long enough, else land on its last cell; at the ends nothing changes.
fn move_selection(rows: &[Row], count: usize, selected: usize, step: Move) -> usize {
    if count == 0 {
        return 0;
    }
    let selected = selected.min(count - 1);
    match step {
        Move::Left => selected.saturating_sub(1),
        Move::Right => (selected + 1).min(count - 1),
        Move::Up | Move::Down => {
            let cell_rows: Vec<&std::ops::Range<usize>> = rows
                .iter()
                .filter_map(|r| match r {
                    Row::Cells(range) => Some(range),
                    Row::Header { .. } => None,
                })
                .collect();
            let Some(at) = cell_rows.iter().position(|r| r.contains(&selected)) else {
                return selected;
            };
            let column = selected - cell_rows[at].start;
            let target = match step {
                Move::Up if at > 0 => at - 1,
                Move::Down if at + 1 < cell_rows.len() => at + 1,
                _ => return selected,
            };
            let range = cell_rows[target];
            (range.start + column).min(range.end - 1)
        }
    }
}

/// The recent list after picking `emoji`: newest first, no repeats, bounded.
fn push_recent(recent: &[String], emoji: &str) -> Vec<String> {
    let mut next = vec![emoji.to_owned()];
    next.extend(recent.iter().filter(|e| e.as_str() != emoji).cloned());
    next.truncate(MAX_RECENT);
    next
}

fn matches(query: &str, haystacks: &[&str]) -> bool {
    let query = normalize_cjk_search_text(query);
    haystacks
        .iter()
        .any(|h| normalize_cjk_search_text(h).contains(&query))
}

fn unicode_cell(emoji: &emojis::Emoji) -> Cell {
    Cell {
        pick: PickedEmoji::Unicode(emoji.as_str().to_owned()),
        glyph: emoji.as_str().to_owned().into(),
        label: emoji.name().to_owned().into(),
    }
}

/// The emojis whose name or shortcode contains `query`.
fn search_unicode(query: &str) -> Vec<Cell> {
    CATALOG
        .iter()
        .flat_map(|(_, list)| list.iter())
        .filter(|e| {
            let mut texts: Vec<&str> = vec![e.name()];
            texts.extend(e.shortcodes());
            matches(query, &texts)
        })
        .map(|e| unicode_cell(e))
        .collect()
}

fn custom_cell(shortcode: &str, url: &str, body: &str) -> Cell {
    let glyph: String = shortcode.chars().take(3).collect();
    Cell {
        pick: PickedEmoji::Custom {
            shortcode: shortcode.to_owned(),
            mxc_uri: url.to_owned(),
        },
        glyph: glyph.into(),
        label: if body.is_empty() {
            format!(":{shortcode}:").into()
        } else {
            format!(":{shortcode}: {body}").into()
        },
    }
}

// --------------------------------------------------------------- state

struct EmojiPickerState {
    store: Entity<Store>,
    input: Entity<InputState>,
    query: String,
    sections: Vec<Section>,
    cells: Vec<Cell>,
    rows: Vec<Row>,
    selected: usize,
    scroll: UniformListScrollHandle,
    on_pick: Rc<dyn Fn(PickedEmoji, &mut Window, &mut App)>,
    asked_packs: bool,
    focused: bool,
    /// What the grid was built from; a change rebuilds it.
    built_from: (ImagePacksLoadState, Vec<String>, usize),
    /// Decoded custom emoji, only for rows that were drawn; given back to the
    /// GPU atlas when the picker closes.
    images: HashMap<String, Arc<RenderImage>>,
    undecodable: HashSet<String>,
    asked_thumbnails: HashSet<String>,
    _subscriptions: Vec<Subscription>,
}

impl EmojiPickerState {
    fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = crate::ui::text_input("composer.emojiSearch", window, cx);
        let input_sub = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = input.read(cx).value().trim().to_owned();
                this.selected = 0;
                let (_, columns) = this.grid_size(window, cx);
                this.rebuild(columns, cx);
                cx.notify();
            }
        });
        let store_sub = cx.observe(&store, |_, _, cx| cx.notify());
        let release = cx.on_release(|this, cx| {
            for (_, image) in this.images.drain() {
                cx.drop_image(image, None);
            }
        });
        let mut this = Self {
            store,
            input,
            query: String::new(),
            sections: Vec::new(),
            cells: Vec::new(),
            rows: Vec::new(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            on_pick: Rc::new(|_, _, _| {}),
            asked_packs: false,
            focused: false,
            built_from: (ImagePacksLoadState::Idle, Vec::new(), 0),
            images: HashMap::new(),
            undecodable: HashSet::new(),
            asked_thumbnails: HashSet::new(),
            _subscriptions: vec![input_sub, store_sub, release],
        };
        this.ask_for_packs(cx);
        this
    }

    fn grid_size(&self, window: &Window, cx: &App) -> (Size<Pixels>, usize) {
        let saved = self
            .store
            .read(cx)
            .state()
            .settings
            .values
            .window
            .emoji_picker_size;
        let (width, height) = saved.map_or((DEFAULT_WIDTH, 340.), |[width, height]| {
            (
                f32::from(width).clamp(DEFAULT_WIDTH, 640.),
                f32::from(height).clamp(240., 600.),
            )
        });
        let viewport = window.viewport_size();
        // The enclosing Popover adds p_3 on each side and 8px window margins.
        let chrome = rems(1.5).to_pixels(window.rem_size()) + px(16.);
        let width = px(width).min((viewport.width - chrome).max(px(1.)));
        let height = px(height).min((viewport.height - chrome).max(px(1.)));
        let inset = rems(1.).to_pixels(window.rem_size());
        let columns = ((width - inset).as_f32() / CELL) as usize;
        (size(width, height), columns.max(1))
    }

    fn sources(&self, columns: usize, cx: &App) -> (ImagePacksLoadState, Vec<String>, usize) {
        let state = self.store.read(cx).state();
        (
            state.image_packs.load,
            state.settings.values.composer.recent_emojis.clone(),
            columns,
        )
    }

    /// The decoded picture of a custom emoji, once Core has its thumbnail;
    /// until then the thumbnail is asked for (once) and `None` is returned.
    fn image_for(&mut self, mxc_uri: &str, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        if let Some(image) = self.images.get(mxc_uri) {
            return Some(image.clone());
        }
        let thumbnail = self
            .store
            .read(cx)
            .state()
            .image_packs
            .thumbnails
            .get(mxc_uri)
            .cloned()
            .unwrap_or_default();
        match thumbnail {
            AvatarThumbnailState::Ready {
                source_ref,
                mime_type,
                ..
            } => {
                if self.undecodable.contains(mxc_uri) {
                    return None;
                }
                let content = lookup_renderable_thumbnail(&source_ref)?;
                let format = crate::format::image(mime_type.as_deref(), &content.bytes);
                match Image::from_bytes(format, content.bytes).to_image_data(cx.svg_renderer()) {
                    Ok(image) => {
                        if self.images.len() >= 128 {
                            for (_, old) in self.images.drain() {
                                cx.drop_image(old, None);
                            }
                        }
                        self.images.insert(mxc_uri.to_owned(), image.clone());
                        Some(image)
                    }
                    Err(_) => {
                        self.undecodable.insert(mxc_uri.to_owned());
                        None
                    }
                }
            }
            AvatarThumbnailState::NotRequested => {
                if self.asked_thumbnails.insert(mxc_uri.to_owned()) {
                    let mxc_uri = mxc_uri.to_owned();
                    self.store.read(cx).bridge().send(|request_id| {
                        CoreCommand::Account(AccountCommand::ImagePacks {
                            request_id,
                            request: ImagePacksRequest::DownloadThumbnail { mxc_uri },
                        })
                    });
                }
                None
            }
            _ => None,
        }
    }

    /// Image packs load on demand; the picker asks once if Core has not.
    fn ask_for_packs(&mut self, cx: &mut Context<Self>) {
        if self.asked_packs {
            return;
        }
        self.asked_packs = true;
        let store = self.store.read(cx);
        if matches!(
            store.state().image_packs.load,
            ImagePacksLoadState::Idle | ImagePacksLoadState::Failed { .. }
        ) {
            let room_id = store.state().navigation.active_room_id.clone();
            store.bridge().send(|request_id| {
                CoreCommand::Account(AccountCommand::ImagePacks {
                    request_id,
                    request: ImagePacksRequest::List { room_id },
                })
            });
        }
    }

    fn rebuild(&mut self, columns: usize, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state().clone();
        let mut sections = Vec::new();
        let packs = {
            let view = resolve_image_packs_view(&state.image_packs);
            match state
                .navigation
                .active_room_id
                .as_ref()
                .and_then(|room| view.by_room.get(room).cloned())
            {
                Some(room) => room,
                None => view.default,
            }
        };
        let query = self.query.clone();
        let searching = !query.is_empty();
        if !searching {
            let recent: Vec<Cell> = state
                .settings
                .values
                .composer
                .recent_emojis
                .iter()
                .map(|text| {
                    emojis::get(text).map_or_else(
                        || Cell {
                            pick: PickedEmoji::Unicode(text.clone()),
                            glyph: text.clone().into(),
                            label: text.clone().into(),
                        },
                        unicode_cell,
                    )
                })
                .collect();
            sections.push(Section {
                category: Category::Recent,
                title: None,
                cells: recent,
            });
        }
        for pack in &packs.emoticon_sections {
            let cells: Vec<Cell> = pack
                .items
                .iter()
                .filter(|item| {
                    !searching || matches(&query, &[item.shortcode.as_str(), item.body.as_str()])
                })
                .map(|item| custom_cell(&item.shortcode, &item.url, &item.body))
                .collect();
            let title = pack
                .display_name
                .clone()
                .map(SharedString::from)
                .or_else(|| {
                    Some(t(match pack.scope {
                        ImagePackScope::Account => "emoji.customPackPersonal",
                        ImagePackScope::Room { .. } => "emoji.customPackRoom",
                    }))
                });
            sections.push(Section {
                category: Category::Custom,
                title,
                cells,
            });
        }
        if searching {
            sections.push(Section {
                category: Category::People,
                title: None,
                cells: search_unicode(&query),
            });
        } else {
            for (category, list) in CATALOG.iter() {
                sections.push(Section {
                    category: *category,
                    title: None,
                    cells: list.iter().map(|e| unicode_cell(e)).collect(),
                });
            }
        }
        self.built_from = self.sources(columns, cx);
        let (cells, rows) = layout(&sections, columns);
        self.sections = sections;
        self.selected = self.selected.min(cells.len().saturating_sub(1));
        self.cells = cells;
        self.rows = rows;
    }

    fn pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cell) = self.cells.get(index) else {
            return;
        };
        let pick = cell.pick.clone();
        if let PickedEmoji::Unicode(text) = &pick {
            self.remember(text, cx);
        }
        let on_pick = self.on_pick.clone();
        on_pick(pick, window, cx);
    }

    /// Core keeps the recent list in the account settings.
    fn remember(&mut self, emoji: &str, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let composer = &store.state().settings.values.composer;
        let next = ComposerSettings {
            math_mode: composer.math_mode,
            recent_emojis: push_recent(&composer.recent_emojis, emoji),
        };
        store.bridge().send(|request_id| {
            CoreCommand::App(AppCommand::UpdateSettings {
                request_id,
                patch: SettingsPatch {
                    scope: Some(SettingsPatchScope::Account),
                    composer: Some(next),
                    ..Default::default()
                },
            })
        });
    }

    fn step(&mut self, step: Move, cx: &mut Context<Self>) {
        self.selected = move_selection(&self.rows, self.cells.len(), self.selected, step);
        let row = self
            .rows
            .iter()
            .position(|r| matches!(r, Row::Cells(range) if range.contains(&self.selected)));
        if let Some(row) = row {
            self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn jump(&mut self, category: Category, cx: &mut Context<Self>) {
        let target = self.rows.iter().position(|row| {
            matches!(row, Row::Header { section } if self.sections[*section].category == category)
        });
        if let Some(row) = target {
            self.scroll.scroll_to_item_strict(row, ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn categories(&self) -> Vec<Category> {
        let mut seen = Vec::new();
        for row in &self.rows {
            if let Row::Header { section } = row {
                let category = self.sections[*section].category;
                if !seen.contains(&category) {
                    seen.push(category);
                }
            }
        }
        seen
    }
}

impl Render for EmojiPickerState {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focused {
            self.focused = true;
            self.input.update(cx, |input, cx| input.focus(window, cx));
        }
        let (size, columns) = self.grid_size(window, cx);
        if self.built_from != self.sources(columns, cx) {
            self.rebuild(columns, cx);
        }
        let theme = cx.theme().clone();
        let categories = self.categories();
        let empty = self.cells.is_empty();
        let searching = !self.query.is_empty();
        let tabs = h_flex()
            .id("emoji-categories")
            .overflow_x_scroll()
            .gap_0p5()
            .children(categories.into_iter().map(|category| {
                div()
                    .id(("emoji-category", category as usize))
                    .flex_none()
                    .size(rems(1.75))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|d| d.bg(cx.theme().accent))
                    .tooltip({
                        let label = category.label();
                        move |window, cx| Tooltip::new(label.clone()).build(window, cx)
                    })
                    .child(category.glyph())
                    .on_click(cx.listener(move |this, _, _, cx| this.jump(category, cx)))
            }));
        v_flex()
            .id("emoji-picker")
            .debug_selector(|| "emoji-picker".to_owned())
            .w(size.width)
            .h(size.height)
            .gap_2()
            .p_2()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let m = &event.keystroke.modifiers;
                if m.shift || m.control || m.alt || m.platform {
                    return;
                }
                // Keys that confirm an IME candidate belong to the IME.
                let composing = this.input.read(cx).is_composing();
                let step = match event.keystroke.key.as_str() {
                    "left" if this.query.is_empty() => Some(Move::Left),
                    "right" if this.query.is_empty() => Some(Move::Right),
                    "up" => Some(Move::Up),
                    "down" => Some(Move::Down),
                    "enter" if !composing => {
                        this.pick(this.selected, window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    _ => None,
                };
                if let (Some(step), false) = (step, composing) {
                    this.step(step, cx);
                    cx.stop_propagation();
                }
            }))
            .child(Input::new(&self.input).small().cleanable(true))
            .when(!searching, |d| d.child(tabs))
            .child(if empty {
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(t("emoji.noResults"))
                    .into_any_element()
            } else {
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        uniform_list(
                            "emoji-grid",
                            self.rows.len(),
                            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                range.map(|ix| this.draw_row(ix, cx)).collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&self.scroll)
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.scroll)
                    .into_any_element()
            })
    }
}

impl EmojiPickerState {
    fn draw_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        match &self.rows[ix] {
            Row::Header { section } => {
                let section = &self.sections[*section];
                let title = section
                    .title
                    .clone()
                    .unwrap_or_else(|| section.category.label());
                h_flex()
                    .id(("emoji-header", ix))
                    .h(px(CELL))
                    .items_center()
                    .px_1()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child(title)
                    .into_any_element()
            }
            Row::Cells(range) => {
                let range = range.clone();
                let pictures: Vec<Option<Arc<RenderImage>>> = range
                    .clone()
                    .map(|index| match &self.cells[index].pick {
                        PickedEmoji::Custom { mxc_uri, .. } => {
                            let mxc_uri = mxc_uri.clone();
                            self.image_for(&mxc_uri, cx)
                        }
                        PickedEmoji::Unicode(_) => None,
                    })
                    .collect();
                h_flex()
                    .id(("emoji-row", ix))
                    .h(px(CELL))
                    .children(range.clone().zip(pictures).map(|(index, picture)| {
                        let cell = &self.cells[index];
                        let custom = matches!(cell.pick, PickedEmoji::Custom { .. });
                        div()
                            .id(("emoji", index))
                            .debug_selector(move || format!("emoji-{index}"))
                            .flex_none()
                            .size(px(CELL))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .cursor_pointer()
                            .overflow_hidden()
                            .when(custom, |d| d.text_xs())
                            .when(!custom, |d| d.text_xl())
                            .when(index == self.selected, |d| d.bg(theme.accent))
                            .hover(|d| d.bg(theme.accent))
                            .tooltip({
                                let label = cell.label.clone();
                                move |window, cx| Tooltip::new(label.clone()).build(window, cx)
                            })
                            .child(match picture {
                                Some(image) => img(ImageSource::Render(image))
                                    .size(px(24.))
                                    .object_fit(ObjectFit::Contain)
                                    .into_any_element(),
                                None => cell.glyph.clone().into_any_element(),
                            })
                            .on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.pick(index, window, cx)
                                }),
                            )
                    }))
                    .into_any_element()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    fn cells(n: usize) -> Vec<Cell> {
        (0..n)
            .map(|i| Cell {
                pick: PickedEmoji::Unicode(i.to_string()),
                glyph: i.to_string().into(),
                label: "".into(),
            })
            .collect()
    }

    fn section(n: usize) -> Section {
        Section {
            category: Category::People,
            title: None,
            cells: cells(n),
        }
    }

    #[core::prelude::v1::test]
    fn layout_chunks_by_columns_and_skips_empty_sections() {
        let (cells, rows) = layout(&[section(10), section(0), section(3)], 8);
        assert_eq!(cells.len(), 13);
        assert_eq!(
            rows,
            vec![
                Row::Header { section: 0 },
                Row::Cells(0..8),
                Row::Cells(8..10),
                Row::Header { section: 2 },
                Row::Cells(10..13),
            ]
        );
    }

    #[core::prelude::v1::test]
    fn vertical_moves_keep_the_column_or_land_on_the_last_cell() {
        let (cells, rows) = layout(&[section(10), section(3)], 8);
        let n = cells.len();
        assert_eq!(move_selection(&rows, n, 5, Move::Down), 9);
        assert_eq!(move_selection(&rows, n, 9, Move::Down), 11);
        assert_eq!(move_selection(&rows, n, 11, Move::Up), 9);
        assert_eq!(move_selection(&rows, n, 3, Move::Up), 3);
        assert_eq!(move_selection(&rows, n, 12, Move::Down), 12);
        assert_eq!(move_selection(&rows, n, 0, Move::Left), 0);
        assert_eq!(move_selection(&rows, n, 12, Move::Right), 12);
        assert_eq!(move_selection(&rows, 0, 0, Move::Down), 0);
    }

    #[core::prelude::v1::test]
    fn recent_is_newest_first_without_repeats_and_bounded() {
        let recent: Vec<String> = (0..MAX_RECENT).map(|i| i.to_string()).collect();
        let next = push_recent(&recent, "5");
        assert_eq!(next[0], "5");
        assert_eq!(next.iter().filter(|e| *e == "5").count(), 1);
        assert_eq!(next.len(), MAX_RECENT);
        let next = push_recent(&recent, "x");
        assert_eq!(next.len(), MAX_RECENT);
        assert!(!next.contains(&(MAX_RECENT - 1).to_string()));
    }

    #[core::prelude::v1::test]
    fn search_finds_by_name_and_shortcode() {
        assert!(search_unicode("thumbs").iter().any(|c| c.glyph == "👍"));
        assert!(search_unicode("tada").iter().any(|c| c.glyph == "🎉"));
        assert!(search_unicode("zzzzzz").is_empty());
    }

    #[core::prelude::v1::test]
    fn emoji_search_matches_full_width_smile_and_reverse() {
        let smile = search_unicode("smile");
        assert!(!smile.is_empty());
        assert_eq!(search_unicode("ｓｍｉｌｅ"), smile);
        assert!(matches("smile", &["ＳＭＩＬＥ"]));
        assert!(matches("ｓｍｉｌｅ", &["smile"]));
    }

    #[core::prelude::v1::test]
    fn catalog_has_every_category_without_skin_tone_variants() {
        assert_eq!(CATALOG.len(), 8);
        assert!(CATALOG.iter().all(|(_, list)| !list.is_empty()));
        assert!(
            CATALOG
                .iter()
                .flat_map(|(_, l)| l)
                .all(|e| e.skin_tone().is_none_or(|t| t == emojis::SkinTone::Default))
        );
    }

    #[gpui_kit::test]
    fn the_emoji_grid_has_a_scrollbar_that_drags(cx: &mut gpui_kit::TestAppContext) {
        use crate::store::Store;
        use gpui_kit::component::{
            Root, Theme,
            scroll::{ScrollbarHandle as _, ScrollbarMode},
        };
        use gpui_kit::{AppContext as _, MouseButton, point, px};
        use koushi_gpui_bridge::{Bridge, BridgeMsg, state::AppState};

        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let dir = std::env::temp_dir().join(format!("koushi-emoji-scroll-{}", std::process::id()));
        let (bridge, _) = Bridge::start(dir).unwrap();
        let state = AppState::default();
        let store = cx.new(|cx| {
            Store::new(
                bridge,
                futures::stream::iter([BridgeMsg::State(state.into())]),
                cx,
            )
        });
        let mut view = None;
        let (_, vcx) = cx.add_window_view(|window, cx| {
            Theme::set_scrollbar_mode(ScrollbarMode::Always, cx);
            let picker = cx.new(|cx| EmojiPickerState::new(store.clone(), window, cx));
            view = Some(picker.clone());
            Root::new(picker, window, cx)
        });
        let view = view.unwrap();
        let redraw = |vcx: &mut gpui_kit::VisualTestContext| {
            vcx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
            });
        };
        vcx.run_until_parked();
        redraw(vcx);
        let overlay = vcx
            .debug_bounds("scrollbar-overlay")
            .expect("emoji grid scrollbar overlay");
        assert!(overlay.size.height > px(100.), "not the grid: {overlay:?}");
        let start = point(overlay.right() - px(5.), overlay.top() + px(10.));
        let end = point(start.x, overlay.center().y);
        let before = vcx.read(|cx| view.read(cx).scroll.offset().y);
        let left = MouseButton::Left;
        vcx.simulate_mouse_move(start, None, Modifiers::default());
        redraw(vcx);
        vcx.simulate_mouse_down(start, left, Modifiers::default());
        vcx.simulate_mouse_move(end, left, Modifiers::default());
        vcx.simulate_mouse_up(end, left, Modifiers::default());
        redraw(vcx);
        assert!(vcx.read(|cx| view.read(cx).scroll.offset().y) < before);
    }
}
