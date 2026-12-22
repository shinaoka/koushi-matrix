//! Theme, text size, what the timeline shows, link previews and quick
//! reactions. Core owns the values; this page reads them back each frame.

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        radio::RadioGroup,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::state::{
    DisplayDensity, DisplaySettings, MAX_QUICK_REACTIONS, QuickReactionsSettings, SettingsPatch,
    ThemePreference,
};

use super::{apply_theme, ui, zoom_in, zoom_out, zoom_reset};
use crate::{
    i18n::{t, tf},
    store::Store,
};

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

/// The list after adding `reaction`, or why it cannot be added.
pub(crate) fn with_reaction(list: &[String], reaction: &str) -> Result<Vec<String>, &'static str> {
    let reaction = reaction.trim();
    if reaction.is_empty() {
        return Err("");
    }
    if list.iter().any(|existing| existing == reaction) {
        return Err("settings.quickReactionsDuplicate");
    }
    if list.len() >= MAX_QUICK_REACTIONS {
        return Err("settings.quickReactionsLimitReached");
    }
    let mut next = list.to_vec();
    next.push(reaction.to_owned());
    Ok(next)
}

pub struct AppearancePage {
    store: Entity<Store>,
    reaction: Entity<InputState>,
    reaction_error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl AppearancePage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let reaction = ui::text_input(t("settings.quickReactionsPlaceholder"), window, cx);
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let typing = ui::watch_input(
            &reaction,
            window,
            cx,
            |this, _| this.reaction_error = None,
            |this, window, cx| this.add_reaction(window, cx),
        );
        Self {
            store,
            reaction,
            reaction_error: None,
            _subscriptions: vec![observe, typing],
        }
    }

    fn display(&self, cx: &App) -> DisplaySettings {
        self.store.read(cx).state().settings.values.display.clone()
    }

    fn save_display(&self, display: DisplaySettings, cx: &mut App) {
        ui::update_settings(
            &self.store,
            cx,
            SettingsPatch {
                display: Some(display),
                ..Default::default()
            },
        );
    }

    fn set_theme(
        &mut self,
        preference: ThemePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let density = self
            .store
            .read(cx)
            .state()
            .settings
            .values
            .appearance
            .density;
        apply_theme(preference.clone(), window, cx);
        ui::update_settings(
            &self.store,
            cx,
            SettingsPatch {
                appearance: Some(koushi_gpui_bridge::state::AppearanceSettings {
                    theme: preference,
                    density,
                }),
                ..Default::default()
            },
        );
    }

    fn set_density(&mut self, density: DisplayDensity, cx: &mut Context<Self>) {
        let theme = self
            .store
            .read(cx)
            .state()
            .settings
            .values
            .appearance
            .theme
            .clone();
        ui::update_settings(
            &self.store,
            cx,
            SettingsPatch {
                appearance: Some(koushi_gpui_bridge::state::AppearanceSettings { theme, density }),
                ..Default::default()
            },
        );
    }

    fn reactions(&self, cx: &App) -> Option<Vec<String>> {
        self.store
            .read(cx)
            .state()
            .settings
            .values
            .quick_reactions
            .reactions
            .clone()
    }

    fn save_reactions(&self, reactions: Option<Vec<String>>, cx: &mut App) {
        ui::update_settings(
            &self.store,
            cx,
            SettingsPatch {
                quick_reactions: Some(QuickReactionsSettings { reactions }),
                ..Default::default()
            },
        );
    }

    fn add_reaction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.reaction.read(cx).value().to_string();
        let current = self.reactions(cx).unwrap_or_default();
        match with_reaction(&current, &text) {
            Ok(next) => {
                self.save_reactions(Some(next), cx);
                self.reaction
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.reaction_error = None;
            }
            Err("") => {}
            Err(id) => {
                let text = if id == "settings.quickReactionsLimitReached" {
                    tf(id, &[("max", &MAX_QUICK_REACTIONS.to_string())])
                } else {
                    t(id)
                };
                self.reaction_error = Some(text);
            }
        }
        cx.notify();
    }
}

impl Render for AppearancePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let values = &state.settings.values;
        let theme = THEMES
            .iter()
            .position(|(p, _)| *p == values.appearance.theme);
        let density = DENSITIES
            .iter()
            .position(|(d, _)| *d == values.appearance.density);
        let display = values.display.clone();
        let reactions = values.quick_reactions.reactions.clone();
        let custom = reactions.is_some();
        let list = reactions.unwrap_or_default();

        let toggle = |id: &'static str,
                      label: &'static str,
                      description: Option<&'static str>,
                      checked: bool,
                      change: fn(&mut DisplaySettings, bool),
                      cx: &mut Context<Self>| {
            let this = cx.entity();
            ui::switch_row(
                id,
                t(label),
                description.map(t),
                checked,
                move |value, _, cx| {
                    this.update(cx, |this, cx| {
                        let mut next = this.display(cx);
                        change(&mut next, value);
                        this.save_display(next, cx);
                    })
                },
                cx,
            )
        };
        let chips = list
            .iter()
            .enumerate()
            .map(|(index, reaction)| {
                let label = reaction.clone();
                Button::new(("quick-reaction", index))
                    .outline()
                    .small()
                    .label(format!("{label} ×"))
                    .accessibility_label(tf(
                        "settings.quickReactionsRemove",
                        &[("reaction", &label)],
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut next = this.reactions(cx).unwrap_or_default();
                        if index < next.len() {
                            next.remove(index);
                        }
                        this.save_reactions(Some(next), cx);
                    }))
            })
            .collect::<Vec<_>>();

        v_flex()
            .gap_5()
            .child(
                crate::ui::section(t("settings.theme"), cx).child(
                    RadioGroup::new("theme")
                        .children(THEMES.map(|(_, id)| t(id)))
                        .selected_index(theme)
                        .on_change(cx.listener(|this, index: &usize, window, cx| {
                            this.set_theme(THEMES[*index].0.clone(), window, cx)
                        })),
                ),
            )
            .child(
                crate::ui::section(t("settings.displayDensity"), cx).child(
                    RadioGroup::new("density")
                        .children(DENSITIES.map(|(_, id)| t(id)))
                        .selected_index(density)
                        .on_change(cx.listener(|this, index: &usize, _, cx| {
                            this.set_density(DENSITIES[*index].0, cx)
                        })),
                ),
            )
            .child(
                crate::ui::section(t("settings.typography"), cx).child(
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
            .child(
                crate::ui::section(t("settings.timeline"), cx)
                    .gap_3()
                    .child(toggle(
                        "show-room-changes",
                        "settings.showRoomAndMemberChanges",
                        Some("settings.showRoomAndMemberChangesDescription"),
                        display.show_room_and_member_changes,
                        |d, v| d.show_room_and_member_changes = v,
                        cx,
                    ))
                    .child(toggle(
                        "hide-redacted",
                        "settings.hideRedacted",
                        None,
                        display.hide_redacted,
                        |d, v| d.hide_redacted = v,
                        cx,
                    ))
                    .child(toggle(
                        "code-wrap",
                        "settings.codeBlockWrap",
                        None,
                        display.code_block_wrap,
                        |d, v| d.code_block_wrap = v,
                        cx,
                    )),
            )
            .child(
                crate::ui::section(t("settings.urlPreviews"), cx)
                    .gap_3()
                    .child(toggle(
                        "url-previews",
                        "settings.urlPreviewsUnencrypted",
                        Some("settings.urlPreviewsUnencryptedDescription"),
                        display.url_previews_enabled,
                        |d, v| d.url_previews_enabled = v,
                        cx,
                    ))
                    .child(toggle(
                        "url-previews-encrypted",
                        "settings.urlPreviewsEncrypted",
                        Some("settings.urlPreviewsEncryptedDescription"),
                        display.encrypted_url_previews_enabled,
                        |d, v| d.encrypted_url_previews_enabled = v,
                        cx,
                    ))
                    .when(display.encrypted_url_previews_enabled, |this| {
                        this.child(crate::ui::muted(
                            t("settings.urlPreviewsEncryptedNotice"),
                            cx,
                        ))
                    }),
            )
            .child(
                crate::ui::section(t("settings.quickReactions"), cx)
                    .child(crate::ui::muted(
                        t("settings.quickReactionsDescription"),
                        cx,
                    ))
                    .child(crate::ui::muted(
                        t(if custom {
                            "settings.quickReactionsStatusCustom"
                        } else {
                            "settings.quickReactionsStatusDefault"
                        }),
                        cx,
                    ))
                    .when(custom && list.is_empty(), |this| {
                        this.child(crate::ui::muted(t("settings.quickReactionsEmpty"), cx))
                    })
                    .child(h_flex().flex_wrap().gap_1().children(chips))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(Input::new(&self.reaction)))
                            .child(
                                Button::new("add-reaction")
                                    .small()
                                    .label(t("settings.quickReactionsAdd"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_reaction(window, cx)
                                    })),
                            ),
                    )
                    .when_some(self.reaction_error.clone(), |this, text| {
                        this.child(crate::ui::problem(text, cx))
                    })
                    .when(custom, |this| {
                        this.child(
                            h_flex().child(
                                Button::new("reset-reactions")
                                    .ghost()
                                    .small()
                                    .label(t("settings.quickReactionsReset"))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.save_reactions(None, cx)),
                                    ),
                            ),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_reaction_is_added_once_and_up_to_the_limit() {
        let list = vec!["👍".to_owned()];
        assert_eq!(with_reaction(&list, " 🎉 ").unwrap(), ["👍", "🎉"]);
        assert_eq!(
            with_reaction(&list, "👍"),
            Err("settings.quickReactionsDuplicate")
        );
        assert_eq!(with_reaction(&list, "  "), Err(""));
        let full: Vec<String> = (0..MAX_QUICK_REACTIONS).map(|n| n.to_string()).collect();
        assert_eq!(
            with_reaction(&full, "x"),
            Err("settings.quickReactionsLimitReached")
        );
    }
}
