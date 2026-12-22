//! Quick room switching and message search in one dialog.

use std::time::Duration;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand, SearchCommand, SearchScope},
    state::{SearchResult, SearchRoomFilter, SearchState, TextRange, search_query_too_short},
};

use crate::{avatar, i18n::t, sidebar::dispatch, store::Store};

const DEBOUNCE: Duration = Duration::from_millis(250);
const QUICK_SWITCH_ROWS: usize = 12;

pub enum SearchEvent {
    OpenRoom(String),
    OpenEvent { room_id: String, event_id: String },
}

enum Hit {
    Room(String),
    Message(SearchResult),
}

pub struct SearchDialog {
    store: Entity<Store>,
    input: Entity<InputState>,
    current_room_only: bool,
    /// The room a search is limited to; the open room when `None`.
    room: Option<String>,
    selected: usize,
    submitted: bool,
    focus_pending: bool,
    debounce: Option<Task<()>>,
    scroll: ScrollHandle,
    /// The scroll container's child index of each hit, from the last render.
    child_of_hit: Vec<usize>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SearchEvent> for SearchDialog {}

impl SearchDialog {
    /// Opens the dialog and returns the view, whose events the caller handles.
    pub fn open(
        store: Entity<Store>,
        room_id: Option<String>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let view = cx.new(|cx| Self::new(store, room_id, window, cx));
        let content = view.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(t("workspace.search"))
                .w(px(560.))
                .margin_top(px(72.))
                .child(content.clone())
        });
        view
    }

    pub fn new(
        store: Entity<Store>,
        room_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("workspace.searchEverywhere")));
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let typing = cx.subscribe_in(
            &input,
            window,
            |this, input, event, window, cx| match event {
                InputEvent::Change => {
                    this.selected = 0;
                    this.schedule_query(cx);
                    cx.notify();
                }
                InputEvent::PressEnter { .. }
                    if !input.update(cx, |input, _| input.is_composing()) =>
                {
                    this.activate(this.selected, window, cx);
                }
                _ => {}
            },
        );
        // The input keeps Up and Down for itself, so they are taken before it.
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let step = match event.keystroke.key.as_str() {
                "up" => -1,
                "down" => 1,
                _ => return,
            };
            let modifiers = event.keystroke.modifiers;
            if modifiers.alt || modifiers.platform || modifiers.control || modifiers.shift {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                if this.input.read(cx).focus_handle(cx).is_focused(window) {
                    this.step(step, cx);
                    cx.stop_propagation();
                }
            });
        });
        // Dismissal by any route (Escape, overlay, picking) ends here.
        let release = cx.on_release(|this, cx| {
            if this.submitted {
                dispatch(&this.store, cx, "close the search", |request_id| {
                    CoreCommand::App(AppCommand::CloseSearch { request_id })
                });
            }
        });
        Self {
            store,
            input,
            current_room_only: room_id.is_some(),
            room: room_id,
            selected: 0,
            submitted: false,
            focus_pending: true,
            debounce: None,
            scroll: ScrollHandle::new(),
            child_of_hit: Vec::new(),
            _subscriptions: vec![observe, typing, keys, release],
        }
    }

    fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_owned()
    }

    fn schedule_query(&mut self, cx: &mut Context<Self>) {
        self.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| this.run_query(cx));
        }));
    }

    fn run_query(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx);
        if query.is_empty() || search_query_too_short(&query).is_some() {
            return;
        }
        let scope = match (
            self.current_room_only,
            self.room.clone().or_else(|| {
                self.store
                    .read(cx)
                    .state()
                    .navigation
                    .active_room_id
                    .clone()
            }),
        ) {
            (true, Some(room_id)) => SearchScope::CurrentRoom { room_id },
            _ => SearchScope::AllRooms,
        };
        self.submitted = true;
        dispatch(&self.store, cx, "search", |request_id| {
            CoreCommand::Search(SearchCommand::Query {
                request_id,
                query,
                scope,
                room_filter: SearchRoomFilter::AllRooms,
            })
        });
    }

    fn hits(&self, cx: &App) -> Vec<Hit> {
        let state = self.store.read(cx).state();
        let query = self.query(cx);
        let needle = query.to_lowercase();
        let rooms = state
            .rooms
            .iter()
            .filter(|room| needle.is_empty() || room.display_label.to_lowercase().contains(&needle))
            .take(QUICK_SWITCH_ROWS)
            .map(|room| Hit::Room(room.room_id.clone()));
        let messages = match &state.search {
            SearchState::Results {
                query: answered,
                results,
                ..
            } if *answered == query => results.clone(),
            _ => Vec::new(),
        };
        rooms
            .chain(messages.into_iter().map(Hit::Message))
            .collect()
    }

    fn step(&mut self, step: isize, cx: &mut Context<Self>) {
        let count = self.hits(cx).len();
        if count == 0 {
            return;
        }
        self.selected = (self.selected as isize + step).rem_euclid(count as isize) as usize;
        if let Some(child) = self.child_of_hit.get(self.selected) {
            self.scroll.scroll_to_item(*child);
        }
        cx.notify();
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hit) = self.hits(cx).into_iter().nth(index) else {
            return;
        };
        let event = match hit {
            Hit::Room(room_id) => SearchEvent::OpenRoom(room_id),
            Hit::Message(result) => SearchEvent::OpenEvent {
                room_id: result.room_id,
                event_id: result.event_id,
            },
        };
        // In-room search keeps its hits open while you step through them.
        if !(self.current_room_only && matches!(event, SearchEvent::OpenEvent { .. })) {
            window.close_dialog(cx);
        }
        cx.emit(event);
    }

    fn room_name(&self, room_id: &str, cx: &App) -> String {
        self.store
            .read(cx)
            .state()
            .rooms
            .iter()
            .find(|room| room.room_id == room_id)
            .map(|room| room.display_label.clone())
            .unwrap_or_default()
    }

    /// The member's name as Core knows it, else the id's localpart.
    fn sender_name(&self, room_id: &str, user_id: &str, cx: &App) -> String {
        let state = self.store.read(cx).state();
        let known = state
            .profile
            .room_users
            .get(room_id)
            .and_then(|users| users.get(user_id))
            .into_iter()
            .chain(state.profile.users.get(user_id))
            .map(|profile| profile.display_label.trim())
            .find(|label| !label.is_empty());
        match known {
            Some(label) => label.to_owned(),
            None => {
                let id = user_id.trim_start_matches('@');
                id.split(':').next().unwrap_or(id).to_owned()
            }
        }
    }

    fn status(&self, cx: &App) -> Option<SharedString> {
        let query = self.query(cx);
        if query.is_empty() {
            return None;
        }
        if search_query_too_short(&query).is_some() {
            return Some(t("search.tooShort"));
        }
        match &self.store.read(cx).state().search {
            SearchState::Searching { .. } => Some(t("search.searching")),
            SearchState::Failed { .. } => Some("Message search failed".into()),
            _ => None,
        }
    }
}

/// The byte range of a UTF-16 range of `text`, clamped to the text.
fn byte_range(text: &str, range: &TextRange) -> Option<std::ops::Range<usize>> {
    let mut units = 0u32;
    let (mut start, mut end) = (None, None);
    for (index, ch) in text.char_indices() {
        if start.is_none() && units >= range.start_utf16 {
            start = Some(index);
        }
        if end.is_none() && units >= range.end_utf16 {
            end = Some(index);
            break;
        }
        units += ch.len_utf16() as u32;
    }
    let start = start.or((units >= range.start_utf16).then_some(text.len()))?;
    let end = end.unwrap_or(text.len());
    (start < end).then_some(start..end)
}

/// Local time: minutes while fresh, then the clock today, then the date.
fn relative_time(timestamp_ms: u64) -> String {
    let zone = jiff::tz::TimeZone::system();
    let Some(then) = i64::try_from(timestamp_ms)
        .ok()
        .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
    else {
        return String::new();
    };
    let minutes = (jiff::Timestamp::now().as_second() - then.as_second()).max(0) / 60;
    if minutes < 1 {
        return "now".to_owned();
    }
    if minutes < 60 {
        return format!("{minutes}m");
    }
    let (then, today) = (
        then.to_zoned_datetime(zone.clone()),
        jiff::Timestamp::now().to_zoned_datetime(zone),
    );
    if then.date() == today.date() {
        then.strftime("%H:%M").to_string()
    } else if then.year() == today.year() {
        then.strftime("%b %-d %H:%M").to_string()
    } else {
        then.strftime("%Y-%m-%d").to_string()
    }
}

fn label(text: SharedString, cx: &App) -> AnyElement {
    div()
        .px_3()
        .pt_2()
        .pb_1()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}

impl Render for SearchDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            self.input.update(cx, |input, cx| input.focus(window, cx));
        }
        let hits = self.hits(cx);
        let selected = self.selected.min(hits.len().saturating_sub(1));
        let has_room = self
            .store
            .read(cx)
            .state()
            .navigation
            .active_room_id
            .is_some();
        let accent = cx.theme().accent;
        let hover = cx.theme().list_hover;
        let muted = cx.theme().muted_foreground;
        let highlight = HighlightStyle {
            background_color: Some(cx.theme().warning.opacity(0.35)),
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        };

        let mut list = v_flex()
            .id("search-results")
            .w_full()
            .max_h(px(380.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .pb_1();
        let mut children = 0usize;
        self.child_of_hit.clear();
        let mut seen_rooms = false;
        let mut seen_messages = false;
        for (index, hit) in hits.iter().enumerate() {
            let row = div()
                .id(SharedString::from(format!("search-hit-{index}")))
                .mx_1()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .when(index == selected, |this| this.bg(accent))
                .when(index != selected, |this| this.hover(|this| this.bg(hover)))
                .on_click(cx.listener(move |this, _, window, cx| this.activate(index, window, cx)));
            match hit {
                Hit::Room(room_id) => {
                    if !std::mem::replace(&mut seen_rooms, true) {
                        list = list.child(label(t("workspace.rooms"), cx));
                        children += 1;
                    }
                    let name = self.room_name(room_id, cx);
                    let picture = self
                        .store
                        .read(cx)
                        .state()
                        .rooms
                        .iter()
                        .find(|room| room.room_id == *room_id)
                        .and_then(|room| room.avatar.clone());
                    self.child_of_hit.push(children);
                    children += 1;
                    list = list.child(
                        row.child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .h(px(28.))
                                .child(avatar::avatar(
                                    &self.store,
                                    picture.as_ref(),
                                    &name,
                                    22.,
                                    cx,
                                ))
                                .child(div().flex_1().min_w_0().truncate().child(name)),
                        ),
                    );
                }
                Hit::Message(result) => {
                    if !std::mem::replace(&mut seen_messages, true) {
                        list = list.child(label(t("search.matchMessage"), cx));
                        children += 1;
                    }
                    let room = result
                        .context_label
                        .clone()
                        .unwrap_or_else(|| self.room_name(&result.room_id, cx));
                    let sender = self.sender_name(&result.room_id, &result.sender, cx);
                    let highlights: Vec<_> = result
                        .highlights
                        .iter()
                        .filter_map(|range| byte_range(&result.snippet, range))
                        .map(|range| (range, highlight))
                        .collect();
                    self.child_of_hit.push(children);
                    children += 1;
                    list = list.child(
                        row.child(
                            v_flex()
                                .w_full()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    h_flex()
                                        .gap_1()
                                        .items_baseline()
                                        .text_xs()
                                        .child(
                                            div()
                                                .flex_none()
                                                .max_w(px(160.))
                                                .truncate()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(sender),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(muted)
                                                .child(format!("in {room}")),
                                        )
                                        .child(
                                            div()
                                                .flex_none()
                                                .text_color(muted)
                                                .child(relative_time(result.timestamp_ms)),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .text_sm()
                                        .text_ellipsis()
                                        .line_clamp(2)
                                        .child(
                                            StyledText::new(result.snippet.clone())
                                                .with_highlights(highlights),
                                        ),
                                ),
                        ),
                    );
                }
            }
        }
        if hits.is_empty() {
            list = list.child(
                div()
                    .px_3()
                    .py_4()
                    .text_sm()
                    .text_color(muted)
                    .child(t("search.noExactMatches")),
            );
        }
        let status = self.status(cx);

        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(
                Input::new(&self.input)
                    .prefix(Icon::new(IconName::Search).small())
                    .cleanable(true),
            )
            .when(has_room, |this| {
                this.child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(t("workspace.searchScope")),
                        )
                        .child(
                            Button::new("scope-all")
                                .ghost()
                                .xsmall()
                                .label(t("search.scopeAll"))
                                .selected(!self.current_room_only)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.current_room_only = false;
                                    this.run_query(cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("scope-room")
                                .ghost()
                                .xsmall()
                                .label(t("search.scopeRoom"))
                                .selected(self.current_room_only)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.current_room_only = true;
                                    this.run_query(cx);
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(list)
            .when_some(status, |this, text| {
                this.child(div().px_1().text_xs().text_color(muted).child(text))
            })
    }
}
