//! How many messages a room we are not looking at keeps in memory. Core owns
//! the value and its range; the number shown as current is always Core's, so
//! a refused change never looks saved.

use gpui_kit::{
    component::{
        Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::state::{
    RoomHistorySettings, SettingsPatch, SettingsPatchScope, SettingsPersistenceState,
};

use super::ui;
use crate::{
    i18n::{t, tf},
    store::Store,
};

const MIN: u32 = RoomHistorySettings::MIN_INACTIVE_ROOM_CAPACITY;
const MAX: u32 = RoomHistorySettings::MAX_INACTIVE_ROOM_CAPACITY;
const DEFAULT: u32 = RoomHistorySettings::DEFAULT_INACTIVE_ROOM_CAPACITY;

/// The capacity a draft stands for, if it is a whole number in range.
pub(crate) fn parse_capacity(draft: &str) -> Option<u32> {
    let draft = draft.trim();
    if draft.is_empty() || !draft.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    draft.parse().ok().filter(|n| (MIN..=MAX).contains(n))
}

/// A save in flight, and whether Core has been seen working on it.
struct Pending {
    target: u32,
    saw_saving: bool,
}

pub struct RoomHistory {
    store: Entity<Store>,
    input: Entity<InputState>,
    invalid: bool,
    pending: Option<Pending>,
    failed: Option<u32>,
    _subscriptions: Vec<Subscription>,
}

impl RoomHistory {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let saved = Self::saved(&store, cx);
        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(saved.to_string(), window, cx);
            input
        });
        let observe = cx.observe(&store, |this, _, cx| {
            this.settle(cx);
            cx.notify();
        });
        let typing = ui::watch_input(
            &input,
            window,
            cx,
            |this, _| {
                this.invalid = false;
                this.failed = None;
            },
            |this, _, cx| this.submit(cx),
        );
        Self {
            store,
            input,
            invalid: false,
            pending: None,
            failed: None,
            _subscriptions: vec![observe, typing],
        }
    }

    fn saved(store: &Entity<Store>, cx: &App) -> u32 {
        store
            .read(cx)
            .state()
            .settings
            .values
            .room_history
            .inactive_room_capacity
    }

    /// Decides a pending save from what Core's state now says.
    fn settle(&mut self, cx: &App) {
        let saved = Self::saved(&self.store, cx);
        let saving = matches!(
            self.store.read(cx).state().settings.persistence,
            SettingsPersistenceState::Saving { .. }
        );
        let Some(pending) = &mut self.pending else {
            return;
        };
        if saved == pending.target {
            self.pending = None;
        } else if saving {
            pending.saw_saving = true;
        } else if pending.saw_saving {
            self.failed = Some(pending.target);
            self.pending = None;
        }
    }

    fn commit(&mut self, target: u32, cx: &mut Context<Self>) {
        self.invalid = false;
        self.failed = None;
        if target == Self::saved(&self.store, cx) {
            return;
        }
        self.pending = Some(Pending {
            target,
            saw_saving: false,
        });
        ui::update_settings(
            &self.store,
            cx,
            SettingsPatch {
                scope: Some(SettingsPatchScope::App),
                room_history: Some(RoomHistorySettings {
                    inactive_room_capacity: target,
                }),
                ..Default::default()
            },
        );
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let draft = self.input.read(cx).value().to_string();
        match parse_capacity(&draft) {
            Some(target) => self.commit(target, cx),
            None => self.invalid = true,
        }
    }
}

impl Render for RoomHistory {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let saved = Self::saved(&self.store, cx);
        let range = tf(
            "settings.roomHistoryRange",
            &[("min", &MIN.to_string()), ("max", &MAX.to_string())],
        );
        let busy = self.pending.is_some();
        v_flex().gap_2().child(
            crate::ui::section(t("settings.roomHistory"), cx)
                .gap_2()
                .child(crate::ui::muted(t("settings.roomHistoryDescription"), cx))
                .child(
                    v_flex()
                        .child(div().text_sm().child(tf(
                            "settings.roomHistoryEffective",
                            &[("count", &saved.to_string())],
                        )))
                        .child(crate::ui::muted(
                            tf(
                                "settings.roomHistoryDefault",
                                &[("count", &DEFAULT.to_string())],
                            ),
                            cx,
                        )),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(t("settings.roomHistoryInputLabel")),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .w(rems(6.))
                                        .child(Input::new(&self.input).disabled(busy)),
                                )
                                .child(crate::ui::muted(t("settings.roomHistoryUnit"), cx)),
                        ),
                )
                .child(crate::ui::muted(range.clone(), cx))
                .child(crate::ui::muted(t("settings.roomHistoryZeroNote"), cx))
                .child(crate::ui::muted(t("settings.roomHistoryEffectsNote"), cx))
                .when(self.invalid, |this| {
                    this.child(crate::ui::problem(range, cx))
                })
                .when(self.failed.is_some(), |this| {
                    this.child(crate::ui::problem(t("settings.roomHistorySaveFailed"), cx))
                })
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            Button::new("room-history-save")
                                .small()
                                .disabled(busy)
                                .label(t("settings.propertySave"))
                                .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                        )
                        .when_some(self.failed, |this, target| {
                            this.child(
                                Button::new("room-history-retry")
                                    .small()
                                    .outline()
                                    .disabled(busy)
                                    .label(t("settings.roomHistoryRetry"))
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.commit(target, cx)),
                                    ),
                            )
                        })
                        .child(
                            Button::new("room-history-reset")
                                .small()
                                .ghost()
                                .disabled(busy || saved == DEFAULT)
                                .label(t("settings.quickReactionsReset"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.input.update(cx, |input, cx| {
                                        input.set_value(DEFAULT.to_string(), window, cx)
                                    });
                                    this.commit(DEFAULT, cx);
                                })),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_capacity_is_a_whole_number_in_range() {
        assert_eq!(parse_capacity(" 20 "), Some(20));
        assert_eq!(parse_capacity("0"), Some(0));
        assert_eq!(parse_capacity("200"), Some(200));
        assert_eq!(parse_capacity("201"), None);
        assert_eq!(parse_capacity("-1"), None);
        assert_eq!(parse_capacity("2.5"), None);
        assert_eq!(parse_capacity(""), None);
    }
}
