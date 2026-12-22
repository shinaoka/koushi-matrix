//! The send shortcut and the list of keyboard shortcuts.

use gpui_kit::{component::v_flex, *};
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
            "Cmd+Enter"
        } else {
            "Ctrl+Enter"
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
        let labels: Vec<_> = choices.iter().map(|(_, label)| label.clone()).collect();
        let this = cx.entity();
        v_flex()
            .gap_5()
            .child(
                ui::section(t("settings.keyboard"), cx)
                    .child(crate::ui::muted(t("settings.keyboardDescription"), cx)),
            )
            .child(
                ui::section(t("shortcut.composerSendShortcut"), cx).child(ui::segmented(
                    "send-shortcut",
                    labels,
                    selected,
                    move |index, _, cx| {
                        let composer_send_shortcut = choices[index].0;
                        let store = this.read(cx).store.clone();
                        ui::update_settings(
                            &store,
                            cx,
                            SettingsPatch {
                                keyboard: Some(KeyboardSettings {
                                    composer_send_shortcut,
                                }),
                                ..Default::default()
                            },
                        );
                    },
                    cx,
                )),
            )
            .children(
                shortcuts::keyboard_tables(cx)
                    .into_iter()
                    .map(|(title, table)| ui::section(title, cx).child(table)),
            )
    }
}
