//! The interface language. Core stores the tag; the window follows it through
//! `i18n::set_locale`.
//!
//! One field that is searched, not a list on the page: it stays the same size
//! whatever the number of languages.

use gpui_kit::{
    component::{
        IndexPath, h_flex,
        select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::state::{LocaleSettings, SettingsPatch, normalize_cjk_search_text};

use super::ui;
use crate::{
    i18n::{self, LANGUAGES, Language, t},
    store::Store,
};

#[derive(Clone)]
struct Choice(&'static Language);

impl SelectItem for Choice {
    type Value = &'static str;

    fn title(&self) -> SharedString {
        self.0.name.into()
    }

    /// Both names: its own for who reads it, the English one for who helps.
    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let english = (self.0.english != self.0.name).then_some(self.0.english);
        h_flex()
            .w_full()
            .gap_2()
            .child(crate::ui::label(self.0.name))
            .children(english.map(|name| crate::ui::muted(name, cx).flex_none()))
    }

    fn value(&self) -> &Self::Value {
        &self.0.tag
    }

    fn matches(&self, query: &str) -> bool {
        let query = normalize_cjk_search_text(query.trim());
        [self.0.name, self.0.english, self.0.tag]
            .iter()
            .any(|text| normalize_cjk_search_text(text).contains(&query))
    }
}

/// In the order of their own names, so the order does not depend on who reads.
fn choices() -> Vec<Choice> {
    let mut all: Vec<_> = LANGUAGES.iter().map(Choice).collect();
    all.sort_by_key(|choice| choice.0.name.to_lowercase());
    all
}

pub struct LanguagePage {
    store: Entity<Store>,
    select: Entity<SelectState<SearchableVec<Choice>>>,
    _subscriptions: [Subscription; 2],
}

impl LanguagePage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let choices = choices();
        let now = choices
            .iter()
            .position(|choice| choice.0.tag == i18n::language_tag())
            .map(IndexPath::new);
        let select = cx.new(|cx| {
            SelectState::new(SearchableVec::new(choices), now, window, cx).searchable(true)
        });
        let observe = cx.observe_in(&store, window, |this, _, window, cx| {
            // The setting may change elsewhere.
            let tag = i18n::language_tag();
            if this.select.read(cx).selected_value() != Some(&tag) {
                this.select
                    .update(cx, |select, cx| select.set_selected_value(&tag, window, cx));
            }
            cx.notify();
        });
        let chosen = cx.subscribe(&select, |this, _, event, cx| {
            if let SelectEvent::Confirm(Some(tag)) = event {
                this.choose(tag, cx);
            }
        });
        Self {
            store,
            select,
            _subscriptions: [observe, chosen],
        }
    }

    fn choose(&mut self, tag: &str, cx: &mut Context<Self>) {
        let mut locale: LocaleSettings = self.store.read(cx).state().settings.values.locale.clone();
        locale.language_tag = Some(tag.to_owned());
        // The window follows at once; Core's snapshot confirms it a moment later.
        i18n::set_locale(&locale);
        cx.refresh_windows();
        ui::update_settings(
            &self.store,
            cx,
            SettingsPatch {
                locale: Some(locale),
                ..Default::default()
            },
        );
        cx.notify();
    }
}

impl Render for LanguagePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().gap_5().child(
            v_flex()
                .gap_1()
                .child(ui::field_name(t("settings.language"), cx))
                .child(
                    div().w_full().child(
                        Select::new(&self.select)
                            .id("language")
                            .accessibility_label(t("settings.language"))
                            .search_placeholder(t("workspace.search")),
                    ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_language_is_found_by_either_name_and_by_its_tag() {
        let found = |query: &str| -> Vec<&str> {
            choices()
                .into_iter()
                .filter(|choice| choice.matches(query))
                .map(|choice| choice.0.tag)
                .collect()
        };
        assert_eq!(found("日本"), ["ja"]);
        assert_eq!(found("japan"), ["ja"]);
        assert_eq!(found(" KO"), ["ko"]);
        assert_eq!(found("chinese").len(), 2);
        assert_eq!(found("").len(), LANGUAGES.len());
    }

    #[core::prelude::v1::test]
    fn language_list_matches_full_width_query() {
        let found = |query: &str| -> Vec<&str> {
            choices()
                .into_iter()
                .filter(|choice| choice.matches(query))
                .map(|choice| choice.0.tag)
                .collect()
        };
        assert_eq!(found("ｊａｐａｎｅｓｅ"), ["ja"]);
        assert_eq!(found("Japanese"), ["ja"]);
        assert_eq!(found("ｊａｐａｎ"), ["ja"]);
    }
}
