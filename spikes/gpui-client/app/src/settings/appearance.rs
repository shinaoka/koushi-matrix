//! Language, theme, text density and typography. Core owns the values; this
//! page reads them back each frame, so a choice Core refused never looks set.

use gpui_kit::{component::v_flex, *};
use koushi_gpui_bridge::state::{
    AppearanceSettings, DisplayDensity, EmojiPreference, FontPreference, SettingsPatch,
    ThemePreference, TypographySettings,
};

use super::{apply_theme, apply_typography, language::LanguagePage, ui};
use crate::{i18n::t, store::Store};

const THEMES: [(ThemePreference, &str); 3] = [
    (ThemePreference::System, "settings.themeSystem"),
    (ThemePreference::Light, "settings.themeLight"),
    (ThemePreference::Dark, "settings.themeDark"),
];

const DENSITIES: [(DisplayDensity, &str); 3] = [
    (DisplayDensity::Compact, "settings.densityCompact"),
    (DisplayDensity::Default, "settings.densityDefault"),
    (DisplayDensity::Comfortable, "settings.densityComfortable"),
];

const FONTS: [(FontPreference, &str); 2] = [
    (FontPreference::System, "settings.fontSystem"),
    (FontPreference::Inter, "settings.fontInter"),
];

const EMOJI: [(EmojiPreference, &str); 2] = [
    (EmojiPreference::System, "settings.fontSystem"),
    (EmojiPreference::TwemojiColr, "settings.twemojiColr"),
];

pub struct AppearancePage {
    store: Entity<Store>,
    language: Entity<LanguagePage>,
    _observe: Subscription,
}

impl AppearancePage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let language = cx.new(|cx| LanguagePage::new(store.clone(), window, cx));
        Self {
            store,
            language,
            _observe: observe,
        }
    }

    fn appearance(&self, cx: &App) -> AppearanceSettings {
        self.store
            .read(cx)
            .state()
            .settings
            .values
            .appearance
            .clone()
    }

    fn typography(&self, cx: &App) -> TypographySettings {
        self.store
            .read(cx)
            .state()
            .settings
            .values
            .typography
            .clone()
    }

    fn save_appearance(&self, appearance: AppearanceSettings, cx: &mut App) {
        ui::update_settings(
            &self.store,
            cx,
            SettingsPatch {
                appearance: Some(appearance),
                ..Default::default()
            },
        );
    }

    fn save_typography(&self, typography: TypographySettings, cx: &mut App) {
        apply_typography(&typography.font, cx);
        ui::update_settings(
            &self.store,
            cx,
            SettingsPatch {
                typography: Some(typography),
                ..Default::default()
            },
        );
    }
}

impl Render for AppearancePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let values = self.store.read(cx).state().settings.values.clone();
        let theme = THEMES
            .iter()
            .position(|(p, _)| *p == values.appearance.theme);
        let density = DENSITIES
            .iter()
            .position(|(d, _)| *d == values.appearance.density);
        let font = FONTS.iter().position(|(f, _)| *f == values.typography.font);
        let emoji = EMOJI
            .iter()
            .position(|(e, _)| *e == values.typography.emoji);

        v_flex().gap_4().child(self.language.clone()).child(
            ui::section(t("settings.appearance"), cx)
                .child(ui::segmented(
                    "theme",
                    THEMES.map(|(_, id)| t(id)),
                    theme,
                    {
                        let this = cx.entity();
                        move |index, window, cx| {
                            this.update(cx, |this, cx| {
                                let preference = THEMES[index].0.clone();
                                apply_theme(preference.clone(), window, cx);
                                let mut next = this.appearance(cx);
                                next.theme = preference;
                                this.save_appearance(next, cx);
                            })
                        }
                    },
                    cx,
                ))
                .child(ui::field_name(t("settings.displayDensity"), cx))
                .child(ui::segmented(
                    "density",
                    DENSITIES.map(|(_, id)| t(id)),
                    density,
                    {
                        let this = cx.entity();
                        move |index, _, cx| {
                            this.update(cx, |this, cx| {
                                let mut next = this.appearance(cx);
                                next.density = DENSITIES[index].0;
                                this.save_appearance(next, cx);
                            })
                        }
                    },
                    cx,
                ))
                .child(
                    div()
                        .pt_1()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .child(t("settings.typography")),
                )
                .child(ui::field_name(t("settings.uiFont"), cx))
                .child(ui::segmented(
                    "ui-font",
                    FONTS.map(|(_, id)| t(id)),
                    font,
                    {
                        let this = cx.entity();
                        move |index, _, cx| {
                            this.update(cx, |this, cx| {
                                let mut next = this.typography(cx);
                                next.font = FONTS[index].0.clone();
                                this.save_typography(next, cx);
                            })
                        }
                    },
                    cx,
                ))
                .child(ui::field_name(t("settings.emojiFont"), cx))
                .child(ui::segmented(
                    "emoji-font",
                    EMOJI.map(|(_, id)| t(id)),
                    emoji,
                    {
                        let this = cx.entity();
                        move |index, _, cx| {
                            this.update(cx, |this, cx| {
                                let mut next = this.typography(cx);
                                next.emoji = EMOJI[index].0.clone();
                                this.save_typography(next, cx);
                            })
                        }
                    },
                    cx,
                )),
        )
    }
}
