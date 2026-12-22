//! The send shortcut and the list of keyboard shortcuts.

use gpui_kit::{component::radio::RadioGroup, component::v_flex, *};
use koushi_gpui_bridge::state::{ComposerSendShortcut, KeyboardSettings, SettingsPatch};

use super::ui;
use crate::{
    i18n::{t, tf},
    shortcuts,
    store::Store,
};

pub struct KeyboardPage {
    store: Entity<Store>,
    _observe: Subscription,
}

impl KeyboardPage {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            _observe: observe,
        }
    }
}

impl Render for KeyboardPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self
            .store
            .read(cx)
            .state()
            .settings
            .values
            .keyboard
            .composer_send_shortcut;
        let modifier = if cfg!(target_os = "macos") {
            "⌘ Enter"
        } else {
            "Ctrl Enter"
        };
        let choices = [
            (ComposerSendShortcut::Enter, t("shortcut.enterSends")),
            (
                ComposerSendShortcut::ModEnter,
                tf("shortcut.modEnterSends", &[("shortcut", modifier)]),
            ),
        ];
        let selected = choices
            .iter()
            .position(|(shortcut, _)| *shortcut == current);
        v_flex()
            .gap_5()
            .child(
                crate::ui::section(t("shortcut.composerSendShortcut"), cx).child(
                    RadioGroup::new("send-shortcut")
                        .children(choices.iter().map(|(_, label)| label.clone()))
                        .selected_index(selected)
                        .on_change(cx.listener(move |this, index: &usize, _, cx| {
                            let composer_send_shortcut = choices[*index].0;
                            ui::update_settings(
                                &this.store,
                                cx,
                                SettingsPatch {
                                    keyboard: Some(KeyboardSettings {
                                        composer_send_shortcut,
                                    }),
                                    ..Default::default()
                                },
                            );
                        })),
                ),
            )
            .child(
                crate::ui::section(t("settings.keyboard"), cx)
                    .child(crate::ui::muted(t("settings.keyboardDescription"), cx))
                    .child(shortcuts::keyboard_list(cx)),
            )
    }
}
