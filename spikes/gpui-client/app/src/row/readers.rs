//! A dialog listing people: everyone who has read up to a message (the whole
//! list Core keeps, loaded as it is scrolled) or who reacted with one emoji.
//! Choosing a person opens their profile.

use futures::StreamExt as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        scroll::ScrollableElement as _,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::view::{ReaderRow, ReceiptSourceRef},
    receipts::{ReaderHandle, ReaderUpdate},
};

use crate::{
    avatar,
    i18n::{t, tf},
    store::Store,
};

/// One person in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Person {
    pub user_id: String,
    pub name: String,
    pub meta: Option<String>,
}

/// A person as every list shows them: picture, name, then what is known more.
/// `list` names the list the row is in, for tests.
fn person_line(
    store: &Entity<Store>,
    person: &Person,
    list: &'static str,
    size: f32,
    cx: &mut App,
) -> Div {
    let picture = avatar::user_avatar(store.read(cx).state(), &person.user_id);
    let muted = cx.theme().muted_foreground;
    h_flex()
        .debug_selector({
            let name = format!("{list}-person:{}", person.name);
            move || name.clone()
        })
        .w_full()
        .min_w_0()
        .gap_2()
        .items_center()
        .child(avatar::avatar(
            store,
            picture.as_ref(),
            &person.name,
            &person.user_id,
            size,
            cx,
        ))
        .child(crate::ui::label(person.name.clone()).text_sm())
        .children(
            person
                .meta
                .clone()
                .map(|meta| div().flex_none().text_xs().text_color(muted).child(meta)),
        )
}

/// How many people the hovered list names; it cannot be scrolled.
const HOVERED: usize = 10;

/// Who reacted with one emoji, while the pointer is on it. The rest of a long
/// list is a count: [`open_reactors`] has them all.
pub(crate) fn hovered_reactors(
    store: &Entity<Store>,
    key: &str,
    people: &[Person],
    total: u64,
    cx: &mut App,
) -> Div {
    let shown = &people[..people.len().min(HOVERED)];
    let missing = total.saturating_sub(shown.len() as u64);
    let rows: Vec<Div> = shown
        .iter()
        .map(|person| person_line(store, person, "reaction", 20., cx))
        .collect();
    v_flex()
        .debug_selector(|| "reaction-people-hover".to_owned())
        .w(px(260.))
        .py_1()
        .gap_1()
        .child(
            crate::ui::muted(tf("timeline.reactionSenders", &[("key", key)]), cx)
                .font_weight(FontWeight::BOLD),
        )
        .children(rows)
        .children((missing > 0).then(|| {
            crate::ui::muted(
                tf(
                    "timeline.reactionSenderOverflow",
                    &[("count", &missing.to_string())],
                ),
                cx,
            )
        }))
}

impl Person {
    fn from_row(row: &ReaderRow) -> Self {
        Self {
            user_id: row.user_id.clone(),
            name: row.display_label.clone(),
            meta: row
                .timestamp
                .map(|t| crate::format::moment(t.unix_ms.get())),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Load {
    Loading,
    Ready,
    Failed,
}

/// Rows as Core's windows put them: a window replaces what it covers and what
/// follows, and keeps what comes before.
fn merge(people: &mut Vec<Person>, start: usize, window: Vec<Person>) {
    if start > people.len() {
        people.clear();
    }
    people.truncate(start);
    people.extend(window);
}

fn wants_more(
    offset_y: Pixels,
    max_offset_y: Pixels,
    has_reader: bool,
    asked: bool,
    loaded: usize,
    total: u64,
) -> bool {
    has_reader
        && !asked
        && (loaded as u64) < total
        && offset_y < px(0.)
        && max_offset_y + offset_y < px(64.)
}

pub(crate) struct People {
    store: Entity<Store>,
    room_id: String,
    people: Vec<Person>,
    /// Core's count of everyone; the rest are not loaded.
    total: u64,
    /// What a count message says is missing when nothing more can be loaded.
    more_text: &'static str,
    /// Which list this is, for tests.
    list: &'static str,
    load: Load,
    reader: Option<ReaderHandle>,
    /// The next window was asked for; the answer is not here yet.
    asked: bool,
    scroll: ScrollHandle,
    _task: Option<Task<()>>,
}

fn show(view: Entity<People>, title: SharedString, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title.clone())
            .w(px(380.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

/// Who has read up to a message. `shown` is what the row's summary holds,
/// used while Core's own list is not at hand.
pub(crate) fn open_readers(
    store: Entity<Store>,
    room_id: String,
    source: Option<ReceiptSourceRef>,
    shown: Vec<Person>,
    total: u64,
    window: &mut Window,
    cx: &mut App,
) {
    let title = tf("timeline.readBy", &[("count", &total.to_string())]);
    let view = cx.new(|cx| {
        let opened = source.and_then(|source| store.read(cx).bridge().open_receipt_reader(source));
        let mut this = People {
            store,
            room_id,
            people: shown,
            total,
            more_text: "timeline.readReceiptOverflow",
            list: "reader",
            load: Load::Ready,
            reader: None,
            asked: false,
            scroll: ScrollHandle::new(),
            _task: None,
        };
        if let Some((handle, mut updates)) = opened {
            this.load = Load::Loading;
            this.people.clear();
            this.reader = Some(handle);
            this._task = Some(cx.spawn(async move |view: WeakEntity<People>, cx| {
                while let Some(update) = updates.next().await {
                    if view.update(cx, |this, cx| this.apply(update, cx)).is_err() {
                        return;
                    }
                }
            }));
        }
        this
    });
    show(view, title, window, cx);
}

/// Who reacted with one emoji, as far as Core names them.
pub(crate) fn open_reactors(
    store: Entity<Store>,
    room_id: String,
    key: &str,
    people: Vec<Person>,
    total: u64,
    window: &mut Window,
    cx: &mut App,
) {
    let title = tf("timeline.reactionSenders", &[("key", key)]);
    let view = cx.new(|_| People {
        store,
        room_id,
        people,
        total,
        more_text: "timeline.reactionSenderOverflow",
        list: "reaction",
        load: Load::Ready,
        reader: None,
        asked: false,
        scroll: ScrollHandle::new(),
        _task: None,
    });
    show(view, title, window, cx);
}

impl People {
    fn apply(&mut self, update: ReaderUpdate, cx: &mut Context<Self>) {
        match update {
            ReaderUpdate::Loading => self.load = Load::Loading,
            ReaderUpdate::Ready { start, total, rows } => {
                let window = rows.iter().map(Person::from_row).collect();
                merge(&mut self.people, start as usize, window);
                self.total = total;
                self.asked = false;
                self.load = Load::Ready;
            }
            ReaderUpdate::Failed => self.load = Load::Failed,
        }
        cx.notify();
    }

    fn wants_more(&self) -> bool {
        wants_more(
            self.scroll.offset().y,
            self.scroll.max_offset().y,
            self.reader.is_some(),
            self.asked,
            self.people.len(),
            self.total,
        )
    }

    fn ask_more(&mut self) {
        if self.asked || self.people.len() as u64 >= self.total {
            return;
        }
        if let Some(reader) = &self.reader {
            self.asked = true;
            reader.load_from(self.people.len() as u64);
        }
    }

    /// Asks for the rows after the loaded ones when the end is near.
    fn near_end(&mut self, cx: &mut Context<Self>) {
        if self.wants_more() {
            self.ask_more();
            cx.notify();
        }
    }

    fn row(&self, at: usize, person: &Person, cx: &mut Context<Self>) -> AnyElement {
        let (user_id, room_id) = (person.user_id.clone(), self.room_id.clone());
        let hover = cx.theme().accent;
        h_flex()
            .id(SharedString::from(format!("person:{at}")))
            .test_support()
            .role(Role::Button)
            .aria_label(tf("people.openProfile", &[("name", &person.name)]))
            .w_full()
            .min_w_0()
            .px_2()
            .py_1()
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .child(person_line(&self.store, person, self.list, 24., cx))
            .on_click(move |_, window, cx| {
                crate::ui::close_dialog(window, cx);
                super::links::open_profile(&room_id, &user_id, cx);
            })
            .into_any_element()
    }
}

impl Render for People {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A scrollbar drag changes the offset without a scroll event.
        if self.wants_more() {
            self.ask_more();
        }
        let missing = self.total.saturating_sub(self.people.len() as u64);
        let rows: Vec<AnyElement> = self
            .people
            .clone()
            .iter()
            .enumerate()
            .map(|(at, person)| self.row(at, person, cx))
            .collect();
        let status = match self.load {
            Load::Loading => Some(t("timeline.loading")),
            Load::Failed => Some(t("timeline.readReceiptFailed")),
            Load::Ready => None,
        };
        // Rows still to come are fetched while scrolling; only a list that
        // cannot grow says how many are not shown.
        let leftover = (missing > 0 && self.reader.is_none())
            .then(|| tf(self.more_text, &[("count", &missing.to_string())]));
        let list = self.list;
        v_flex()
            .debug_selector(move || format!("{list}-people-pinned"))
            .w_full()
            .min_w_0()
            .gap_2()
            .child(
                div()
                    .relative()
                    .w_full()
                    .child(
                        v_flex()
                            .id("people-list")
                            .w_full()
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .on_scroll(cx.listener(|this, _, _, cx| this.near_end(cx)))
                            .children(rows),
                    )
                    .vertical_scrollbar(&self.scroll),
            )
            .children(status.map(|text| crate::ui::note(text, cx)))
            .children(leftover.map(|text| crate::ui::muted(text, cx)))
            .child(
                h_flex().justify_end().child(
                    Button::new("people-done")
                        .primary()
                        .label(t("action.done"))
                        .on_click(|_, window, cx| crate::ui::close_dialog(window, cx)),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn people(names: &[&str]) -> Vec<Person> {
        names
            .iter()
            .map(|n| Person {
                user_id: format!("@{n}:example.invalid"),
                name: (*n).into(),
                meta: None,
            })
            .collect()
    }

    fn names(list: &[Person]) -> Vec<&str> {
        list.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn more_people_are_asked_only_after_scrolling_toward_the_end() {
        assert!(!wants_more(px(0.), px(100.), true, false, 10, 100));
        assert!(!wants_more(px(-10.), px(100.), true, false, 10, 100));
        assert!(wants_more(px(-50.), px(100.), true, false, 10, 100));
        assert!(!wants_more(px(-50.), px(100.), true, true, 10, 100));
        assert!(!wants_more(px(-50.), px(100.), false, false, 10, 100));
        assert!(!wants_more(px(-50.), px(100.), true, false, 100, 100));
    }

    #[test]
    fn a_window_replaces_its_place_and_keeps_what_is_before() {
        let mut list = people(&["a", "b"]);
        merge(&mut list, 2, people(&["c", "d"]));
        assert_eq!(names(&list), ["a", "b", "c", "d"]);
        merge(&mut list, 2, people(&["x"]));
        assert_eq!(names(&list), ["a", "b", "x"]);
        merge(&mut list, 9, people(&["y"]));
        assert_eq!(names(&list), ["y"]);
    }
}
