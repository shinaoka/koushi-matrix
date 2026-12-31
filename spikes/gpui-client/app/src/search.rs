//! Quick room switching and message search in one dialog.

use std::time::Duration;

use gpui_kit::base::TestTextExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand, SearchCommand, SearchScope},
    state::{
        RoomSummary, SearchCrawlerRoomState, SearchCrawlerState, SearchMatchField, SearchResult,
        SearchRoomFilter, SearchState, TextRange, normalize_cjk_search_text,
        search_query_too_short,
    },
};

use crate::{
    avatar, format,
    i18n::{t, tf},
    sidebar::dispatch,
    store::Store,
    ui,
};

const DEBOUNCE: Duration = Duration::from_millis(250);
const QUICK_SWITCH_ROWS: usize = 12;

pub enum SearchEvent {
    OpenRoom(String),
    OpenEvent { room_id: String, event_id: String },
}

/// The catalogue label for which part of a message matched a search hit.
pub fn match_field_label(field: &SearchMatchField) -> SharedString {
    t(match field {
        SearchMatchField::MessageBody => "search.matchMessage",
        SearchMatchField::AttachmentFileName => "search.matchAttachmentFileName",
    })
}

enum Hit {
    Room(String),
    Message(SearchResult),
}

fn matching_rooms<'a>(
    rooms: impl Iterator<Item = &'a RoomSummary> + 'a,
    query: &str,
) -> impl Iterator<Item = &'a RoomSummary> + 'a {
    let needle = normalize_cjk_search_text(query);
    rooms.filter(move |room| {
        needle.is_empty() || normalize_cjk_search_text(&room.display_label).contains(&needle)
    })
}

pub struct SearchDialog {
    store: Entity<Store>,
    input: Entity<InputState>,
    current_room_only: bool,
    /// The room a search is limited to; the open room when `None`.
    room: Option<String>,
    /// A space the search is limited to, unless the room or everything is chosen.
    space: Option<String>,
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
        Self::open_in(store, room_id, None, window, cx)
    }

    /// The same, limited to `space_id` when no room is named.
    pub fn open_in(
        store: Entity<Store>,
        room_id: Option<String>,
        space_id: Option<String>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let view = cx.new(|cx| Self::new(store, room_id, window, cx));
        view.update(cx, |this, _| this.space = space_id);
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

    /// Updates the search query text in the input field.
    pub fn set_query(&self, query: &str, window: &mut Window, cx: &mut App) {
        let query = query.to_owned();
        self.input
            .update(cx, |input, cx| input.set_value(query, window, cx));
    }

    pub fn new(
        store: Entity<Store>,
        room_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = crate::ui::text_input("workspace.searchEverywhere", window, cx);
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
            space: None,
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
            _ => match self.space.clone() {
                Some(space_id) => SearchScope::CurrentSpace { space_id },
                None => SearchScope::AllRooms,
            },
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
        let rooms = matching_rooms(state.rooms.iter(), &query)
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
            crate::ui::close_dialog(window, cx);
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

    /// The lines under the list: how it went, and what may still change it.
    fn status(&self, cx: &App) -> Vec<SharedString> {
        let query = self.query(cx);
        if query.is_empty() {
            return Vec::new();
        }
        if search_query_too_short(&query).is_some() {
            return vec![t("search.tooShort")];
        }
        let state = self.store.read(cx).state();
        match &state.search {
            SearchState::Searching { .. } => vec![t("search.searching")],
            SearchState::Failed { .. } => vec![t("search.failed")],
            SearchState::Results {
                query: answered,
                results,
                ..
            } if *answered == query => {
                let mut lines = vec![result_count(results.len(), &query)];
                if indexing_pending(&state.search, &state.search_crawler) {
                    lines.push(t("search.indexingPending"));
                }
                lines
            }
            _ => Vec::new(),
        }
    }
}

fn result_count(count: usize, query: &str) -> SharedString {
    if count == 1 {
        tf("search.resultCountOne", &[("query", query)])
    } else {
        tf(
            "search.resultCountMany",
            &[("count", &count.to_string()), ("query", query)],
        )
    }
}

/// An answer without a match may still come: the history is being indexed.
fn indexing_pending(search: &SearchState, crawler: &SearchCrawlerState) -> bool {
    matches!(search, SearchState::Results { results, .. } if results.is_empty())
        && crawler.rooms.values().any(|room| {
            matches!(
                room,
                SearchCrawlerRoomState::Queued
                    | SearchCrawlerRoomState::Running { .. }
                    | SearchCrawlerRoomState::WaitingForLiveSearch { .. }
            )
        })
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

fn label(text: SharedString, cx: &App) -> AnyElement {
    div()
        .flex_none()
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
        let muted = cx.theme().muted_foreground;
        let highlight_colour = cx.theme().warning.opacity(0.35);
        let highlight = HighlightStyle {
            background_color: Some(highlight_colour),
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        };

        let mut list = v_flex()
            .id("search-results")
            .w_full()
            .px_1()
            .max_h(px(380.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .pb_1();
        let mut children = 0usize;
        self.child_of_hit.clear();
        let mut seen_rooms = false;
        let mut seen_messages = false;
        for (index, hit) in hits.iter().enumerate() {
            let row = ui::list_row(
                SharedString::from(format!("search-hit-{index}")),
                index == selected,
                cx,
            )
            .py_1()
            // A scrolling column would otherwise squeeze the rows into each other.
            .flex_none()
            .on_click(cx.listener(move |this, _, window, cx| this.activate(index, window, cx)));
            match hit {
                Hit::Room(room_id) => {
                    if !std::mem::replace(&mut seen_rooms, true) {
                        list = list.child(label(t("workspace.rooms"), cx));
                        children += 1;
                    }
                    let name = self.room_name(room_id, cx);
                    let seed = avatar::room_seed(self.store.read(cx).state(), room_id);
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
                                    &seed,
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
                    let match_label = match_field_label(&result.match_field);
                    let snippet = if result.snippet_formulas.is_empty() {
                        let highlights: Vec<_> = result
                            .highlights
                            .iter()
                            .filter_map(|range| byte_range(&result.snippet, range))
                            .map(|range| (range, highlight))
                            .collect();
                        StyledText::new(result.snippet.clone())
                            .with_highlights(highlights)
                            .into_any_element()
                    } else {
                        let colour = u32::from(Rgba::from(highlight_colour));
                        crate::row::text::typeset(
                            &format!("search-hit-{index}:snippet"),
                            snippet_html(result, colour),
                            false,
                            14.,
                            &self.store,
                            cx,
                        )
                        .selectable(false)
                        // The line clamp of the box around it does not reach
                        // into a text view.
                        .max_lines(2)
                        .into_any_element()
                    };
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
                                        .child({
                                            let meta = format!(
                                                "{} · {}",
                                                format::moment(result.timestamp_ms),
                                                match_label
                                            );
                                            div()
                                                .flex_none()
                                                .text_color(muted)
                                                .child(meta.clone())
                                                .test_text(meta)
                                        }),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .text_sm()
                                        .text_ellipsis()
                                        .line_clamp(2)
                                        .debug_selector(move || format!("search-snippet-{index}"))
                                        .child(snippet),
                                ),
                        ),
                    );
                }
            }
        }
        // The line below says that the history is still being indexed.
        let indexing = indexing_pending(
            &self.store.read(cx).state().search,
            &self.store.read(cx).state().search_crawler,
        );
        if hits.is_empty() && !indexing {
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
                                .selected(!self.current_room_only && self.space.is_none())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.current_room_only = false;
                                    this.space = None;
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
                                    this.space = None;
                                    this.run_query(cx);
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(
                div()
                    .relative()
                    .w_full()
                    .child(list)
                    .vertical_scrollbar(&self.scroll),
            )
            .children(
                status
                    .into_iter()
                    .map(|text| div().px_1().text_xs().text_color(muted).child(text)),
            )
    }
}

fn snippet_html(result: &SearchResult, colour: u32) -> String {
    use crate::{
        preview::{Piece, pieces},
        row::body::escape,
    };

    let ranges: Vec<_> = result
        .highlights
        .iter()
        .filter_map(|range| byte_range(&result.snippet, range))
        .collect();
    let mark = format!("<mark color=\"#{colour:08x}\"><strong>");
    let mut at = 0;
    let mut html = String::new();
    for piece in pieces(&result.snippet, &result.snippet_formulas) {
        let (source, tex) = match piece {
            Piece::Text(source) => (source, None),
            Piece::Formula(source, tex) => (source, Some(tex)),
        };
        let end = at + source.len();
        if let Some(tex) = tex {
            let matched = ranges.iter().any(|r| r.start < end && at < r.end);
            if matched {
                html.push_str(&mark);
            }
            html.push_str(&format!(
                r#"<span data-mx-maths="{}">{}</span>"#,
                escape(tex),
                escape(source)
            ));
            if matched {
                html.push_str("</strong></mark>");
            }
        } else {
            let mut boundaries = vec![at, end];
            for range in &ranges {
                boundaries.extend(
                    [range.start, range.end]
                        .into_iter()
                        .filter(|&i| at < i && i < end),
                );
            }
            boundaries.sort_unstable();
            boundaries.dedup();
            for pair in boundaries.windows(2) {
                let matched = ranges.iter().any(|r| r.contains(&pair[0]));
                if matched {
                    html.push_str(&mark);
                }
                html.push_str(&escape(&result.snippet[pair[0]..pair[1]]).replace('\n', "<br>"));
                if matched {
                    html.push_str("</strong></mark>");
                }
            }
        }
        at = end;
    }
    html
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;
    use koushi_gpui_bridge::state::SearchScope as StateScope;

    fn answer(results: Vec<SearchResult>) -> SearchState {
        SearchState::Results {
            request_id: 1,
            query: "needle".into(),
            scope: StateScope::AllRooms,
            results,
        }
    }

    #[test]
    fn search_box_rooms_match_either_width() {
        let room = |id: &str, label: &str| -> RoomSummary {
            serde_json::from_value(serde_json::json!({
                "room_id": id,
                "display_name": label,
                "display_label": label,
                "is_dm": false,
                "unread_count": 0,
                "notification_count": 0,
                "highlight_count": 0,
                "parent_space_ids": [],
            }))
            .unwrap()
        };
        let rooms = [
            room("!full:example.invalid", "ＡＢＣ研究室"),
            room("!half:example.invalid", "ABC研究室"),
        ];
        let ids = |query: &str| -> Vec<&str> {
            matching_rooms(rooms.iter(), query)
                .map(|room| room.room_id.as_str())
                .collect()
        };
        assert_eq!(
            ids("abc"),
            ["!full:example.invalid", "!half:example.invalid"]
        );
        assert_eq!(
            ids("ａｂｃ"),
            ["!full:example.invalid", "!half:example.invalid"]
        );
    }

    #[test]
    fn result_snippet_typesets_formulas_and_keeps_text_highlights() {
        use koushi_gpui_bridge::state::{SearchMatchField, SearchMatchKind};
        let snippet = "式 $x^2$ here";
        let result = SearchResult {
            room_id: "!room:example.invalid".into(),
            event_id: "$formula".into(),
            context_label: None,
            sender: "@member:example.invalid".into(),
            timestamp_ms: 0,
            score_millis: 0,
            snippet: snippet.into(),
            snippet_formulas: koushi_gpui_bridge::preview_formulas(
                snippet,
                Some(r#"式 <span data-mx-maths="x^2">x^2</span> here"#),
            ),
            match_field: SearchMatchField::MessageBody,
            highlights: vec![TextRange {
                start_utf16: 2,
                end_utf16: 12,
            }],
            match_kind: SearchMatchKind::Exact,
        };
        let html = crate::math::formulas(&snippet_html(&result, 0xffaa0059), 14., 0);
        assert!(html.contains("<img src=\"koushi-tex:i:14:"), "{html}");
        assert!(!html.contains("$x^2$"), "{html}");
        assert!(
            html.contains("<mark color=\"#ffaa0059\"><strong> here</strong></mark>"),
            "{html}"
        );
    }

    #[gpui_kit::test]
    fn search_dialog_renders_formula_results_and_scrolls(cx: &mut TestAppContext) {
        const TEX: &str = "q_{307}";
        use gpui_kit::component::{Root, Theme, scroll::ScrollbarMode};
        use koushi_gpui_bridge::{
            Bridge, BridgeMsg,
            state::{AppState, SearchMatchField, SearchMatchKind},
        };

        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let dir = std::env::temp_dir().join(format!("koushi-search-scroll-{}", std::process::id()));
        let (bridge, _) = Bridge::start(dir).unwrap();
        let results = (0..60)
            .map(|index| SearchResult {
                room_id: "!room:example.invalid".into(),
                event_id: format!("$hit-{index}"),
                context_label: Some("Room".into()),
                sender: "@member:example.invalid".into(),
                timestamp_ms: 1_700_000_000_000,
                score_millis: 1000,
                snippet: if index == 0 {
                    format!("needle ${TEX}$ {}", "and more words ".repeat(40))
                } else {
                    "needle".into()
                },
                snippet_formulas: if index == 0 {
                    vec![koushi_gpui_bridge::state::PreviewFormula {
                        range: 7..9 + TEX.len(),
                        tex: TEX.into(),
                    }]
                } else {
                    Vec::new()
                },
                match_field: SearchMatchField::MessageBody,
                highlights: if index == 0 {
                    vec![TextRange {
                        start_utf16: 0,
                        end_utf16: 6,
                    }]
                } else {
                    vec![]
                },
                match_kind: SearchMatchKind::Exact,
            })
            .collect();
        let state = AppState {
            search: answer(results),
            ..Default::default()
        };
        let store = cx.new(|cx| {
            Store::new(
                bridge,
                futures::stream::iter([BridgeMsg::State(state.into())]),
                cx,
            )
        });
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let mut subscription = None;
        let mut view = None;
        let (_, vcx) = cx.add_window_view(|window, cx| {
            Theme::set_scrollbar_mode(ScrollbarMode::Always, cx);
            let dialog = cx.new(|cx| SearchDialog::new(store, None, window, cx));
            let opened = opened.clone();
            subscription = Some(cx.subscribe(&dialog, move |_, _, event: &SearchEvent, _| {
                if let SearchEvent::OpenEvent { room_id, event_id } = event {
                    opened
                        .borrow_mut()
                        .push((room_id.clone(), event_id.clone()));
                }
            }));
            dialog.read(cx).input.clone().update(cx, |input, cx| {
                input.set_value("needle", window, cx);
            });
            view = Some(dialog.clone());
            Root::new(dialog, window, cx)
        });
        std::mem::forget(subscription);
        let view = view.unwrap();
        let redraw = |vcx: &mut VisualTestContext| {
            vcx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
            });
        };
        vcx.run_until_parked();
        redraw(vcx);
        assert!(
            crate::math::has_rendered_formula(TEX),
            "SearchDialog did not rasterize the formula in its first result"
        );
        let snippet = vcx.debug_bounds("search-snippet-0").expect("first snippet");
        assert!(
            snippet.size.height < px(60.),
            "a long formula snippet is not clamped to two lines: {:?}",
            snippet.size.height
        );
        vcx.simulate_click(snippet.center(), Modifiers::default());
        redraw(vcx);
        assert_eq!(
            opened.borrow().as_slice(),
            [("!room:example.invalid".to_owned(), "$hit-0".to_owned())],
            "clicking a formula snippet must open the matching event"
        );
        let overlay = vcx
            .debug_bounds("scrollbar-overlay")
            .expect("search results scrollbar overlay");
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

    fn crawler(room: SearchCrawlerRoomState) -> SearchCrawlerState {
        let mut state = SearchCrawlerState::default();
        state.rooms.insert("!room:example.invalid".into(), room);
        state
    }

    #[test]
    fn an_empty_answer_waits_for_the_index_only_while_it_is_built() {
        let none = answer(Vec::new());
        let running = SearchCrawlerRoomState::Running {
            processed: 1,
            indexed: 0,
        };
        assert!(indexing_pending(&none, &crawler(running)));
        assert!(indexing_pending(
            &none,
            &crawler(SearchCrawlerRoomState::Queued)
        ));
        assert!(indexing_pending(
            &none,
            &crawler(SearchCrawlerRoomState::WaitingForLiveSearch { processed: 2 })
        ));
        assert!(!indexing_pending(
            &none,
            &crawler(SearchCrawlerRoomState::Completed { indexed: 3 })
        ));
        assert!(!indexing_pending(&none, &SearchCrawlerState::default()));
        assert!(!indexing_pending(
            &SearchState::Searching {
                request_id: 1,
                query: "needle".into(),
                scope: StateScope::AllRooms,
            },
            &crawler(SearchCrawlerRoomState::Queued)
        ));
    }

    #[test]
    fn results_are_counted_in_the_one_and_the_many_form() {
        assert_eq!(
            result_count(1, "needle"),
            tf("search.resultCountOne", &[("query", "needle")])
        );
        let many = result_count(0, "needle");
        assert!(many.contains('0') && many.contains("needle"));
    }
}
