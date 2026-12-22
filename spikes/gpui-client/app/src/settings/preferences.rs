//! What the timeline shows, how much history an inactive room keeps, quick
//! reactions and the GIF picker. Core owns the values; this page reads them
//! back each frame.

use gpui_kit::{
    component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::state::{
    DisplaySettings, MAX_QUICK_REACTIONS, QuickReactionsSettings, SettingsPatch, WindowSettings,
};

use super::{gif::GifPage, history::RoomHistory, ui};
use crate::{
    i18n::{t, tf},
    store::Store,
};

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

pub struct PreferencesPage {
    store: Entity<Store>,
    reaction: Entity<InputState>,
    reaction_error: Option<SharedString>,
    history: Entity<RoomHistory>,
    gif: Entity<GifPage>,
    _subscriptions: Vec<Subscription>,
}

impl PreferencesPage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let reaction = ui::text_input("settings.quickReactionsPlaceholder", window, cx);
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let typing = ui::watch_input(
            &reaction,
            window,
            cx,
            |this, _| this.reaction_error = None,
            |this, window, cx| this.add_reaction(window, cx),
        );
        let history = cx.new(|cx| RoomHistory::new(store.clone(), window, cx));
        let gif = cx.new(|cx| GifPage::new(store.clone(), window, cx));
        Self {
            store,
            reaction,
            reaction_error: None,
            history,
            gif,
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

    fn close_to_tray(&self, window: WindowSettings, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.clone();
        ui::switch_card(
            "close-to-tray",
            Some("icons/minus.svg"),
            t("settings.closeToTray"),
            Some(t("settings.closeToTrayDescription")),
            window.close_to_tray,
            false,
            move |close_to_tray, _, cx| {
                ui::update_settings(
                    &store,
                    cx,
                    SettingsPatch {
                        window: Some(WindowSettings {
                            close_to_tray,
                            ..window
                        }),
                        ..Default::default()
                    },
                )
            },
            cx,
        )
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

impl Render for PreferencesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let values = self.store.read(cx).state().settings.values.clone();
        let display = values.display;
        let reactions = values.quick_reactions.reactions;
        let custom = reactions.is_some();
        let list = reactions.unwrap_or_default();

        let toggle = |id: &'static str,
                      icon: &'static str,
                      label: &'static str,
                      description: Option<&'static str>,
                      checked: bool,
                      change: fn(&mut DisplaySettings, bool),
                      cx: &mut Context<Self>| {
            let this = cx.entity();
            ui::switch_card(
                id,
                Some(icon),
                t(label),
                description.map(t),
                checked,
                false,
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
                ui::section(t("settings.display"), cx)
                    .child(toggle(
                        "code-wrap",
                        "icons/code-xml.svg",
                        "settings.codeBlockWrap",
                        None,
                        display.code_block_wrap,
                        |d, v| d.code_block_wrap = v,
                        cx,
                    ))
                    .child(toggle(
                        "hide-redacted",
                        "icons/eye-off.svg",
                        "settings.hideRedacted",
                        None,
                        display.hide_redacted,
                        |d, v| d.hide_redacted = v,
                        cx,
                    ))
                    // macOS always keeps the app in the Dock.
                    .when(cfg!(not(target_os = "macos")), |this| {
                        this.child(self.close_to_tray(values.window, cx))
                    }),
            )
            .child(ui::section(t("settings.timeline"), cx).child(toggle(
                "show-room-changes",
                "icons/users.svg",
                "settings.showRoomAndMemberChanges",
                Some("settings.showRoomAndMemberChangesDescription"),
                display.show_room_and_member_changes,
                |d, v| d.show_room_and_member_changes = v,
                cx,
            )))
            .child(self.history.clone())
            .child(
                ui::section(t("settings.quickReactions"), cx)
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
            .child(self.gif.clone())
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
