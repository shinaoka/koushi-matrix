//! Language, theme, text density and typography. Core owns the values; this
//! page reads them back each frame, so a choice Core refused never looks set.

use gpui_kit::{
    component::{Sizable as _, button::Button, h_flex, radio::RadioGroup, v_flex},
    *,
};
use koushi_gpui_bridge::state::{
    AppearanceSettings, DisplayDensity, EmojiPreference, FontPreference, SettingsPatch,
    ThemePreference, TypographySettings,
};

use super::{
    apply_theme, apply_typography, language::LanguagePage, ui, zoom_in, zoom_out, zoom_reset,
};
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

        v_flex()
            .gap_5()
            .child(self.language.clone())
            .child(
                crate::ui::section(t("settings.theme"), cx).child(
                    RadioGroup::new("theme")
                        .children(THEMES.map(|(_, id)| t(id)))
                        .selected_index(theme)
                        .on_change(cx.listener(|this, index: &usize, window, cx| {
                            let preference = THEMES[*index].0.clone();
                            apply_theme(preference.clone(), window, cx);
                            let mut next = this.appearance(cx);
                            next.theme = preference;
                            this.save_appearance(next, cx);
                        })),
                ),
            )
            .child(
                crate::ui::section(t("settings.displayDensity"), cx).child(
                    RadioGroup::new("density")
                        .children(DENSITIES.map(|(_, id)| t(id)))
                        .selected_index(density)
                        .on_change(cx.listener(|this, index: &usize, _, cx| {
                            let mut next = this.appearance(cx);
                            next.density = DENSITIES[*index].0;
                            this.save_appearance(next, cx);
                        })),
                ),
            )
            .child(
                crate::ui::section(t("settings.typography"), cx)
                    .gap_3()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(div().text_sm().child(t("settings.uiFont")))
                            .child(
                                RadioGroup::new("ui-font")
                                    .children(FONTS.map(|(_, id)| t(id)))
                                    .selected_index(font)
                                    .on_change(cx.listener(|this, index: &usize, _, cx| {
                                        let mut next = this.typography(cx);
                                        next.font = FONTS[*index].0.clone();
                                        this.save_typography(next, cx);
                                    })),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(div().text_sm().child(t("settings.emojiFont")))
                            .child(
                                RadioGroup::new("emoji-font")
                                    .children(EMOJI.map(|(_, id)| t(id)))
                                    .selected_index(emoji)
                                    .on_change(cx.listener(|this, index: &usize, _, cx| {
                                        let mut next = this.typography(cx);
                                        next.emoji = EMOJI[*index].0.clone();
                                        this.save_typography(next, cx);
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("zoom-out")
                                    .outline()
                                    .small()
                                    .label("A−")
                                    .on_click(|_, _, cx| zoom_out(cx)),
                            )
                            .child(
                                Button::new("zoom-reset")
                                    .outline()
                                    .small()
                                    .label("100%")
                                    .on_click(|_, _, cx| zoom_reset(cx)),
                            )
                            .child(
                                Button::new("zoom-in")
                                    .outline()
                                    .small()
                                    .label("A+")
                                    .on_click(|_, _, cx| zoom_in(cx)),
                            ),
                    ),
            )
    }
}
