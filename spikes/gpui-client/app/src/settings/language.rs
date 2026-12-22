//! The interface language. Core stores the tag; the window follows it through
//! `i18n::set_locale`.

use gpui_kit::{component::radio::RadioGroup, component::v_flex, *};
use koushi_gpui_bridge::state::{LocaleSettings, SettingsPatch};

use super::ui;
use crate::{i18n, i18n::t, store::Store};

/// (tag, catalogue id of its own name). Names stay in their own language.
const LANGUAGES: [(&str, &str); 5] = [
    ("en", "settings.languageEnglish"),
    ("ja", "settings.languageJapanese"),
    ("zh-Hans", "settings.languageSimplifiedChinese"),
    ("zh-Hant", "settings.languageTraditionalChinese"),
    ("ko", "settings.languageKorean"),
];

fn index_of(tag: &str) -> Option<usize> {
    LANGUAGES.iter().position(|(own, _)| *own == tag)
}

pub struct LanguagePage {
    store: Entity<Store>,
    _observe: Subscription,
}

impl LanguagePage {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            _observe: observe,
        }
    }

    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        let mut locale: LocaleSettings = self.store.read(cx).state().settings.values.locale.clone();
        locale.language_tag = Some(LANGUAGES[index].0.to_owned());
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
            ui::section(t("settings.language"), cx).child(
                RadioGroup::new("language")
                    .children(LANGUAGES.map(|(_, id)| t(id)))
                    .selected_index(index_of(i18n::language_tag()))
                    .on_change(
                        cx.listener(|this, index: &usize, _, cx| this.choose(*index, cx)),
                    ),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn every_catalogue_language_is_offered() {
        for tag in ["en", "ja", "zh-Hans", "zh-Hant", "ko"] {
            assert!(index_of(tag).is_some(), "{tag}");
        }
    }
}
