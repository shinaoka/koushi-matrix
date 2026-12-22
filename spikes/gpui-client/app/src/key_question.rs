//! Asks, now and then, whether the user still knows where the recovery key is:
//! on the day it is needed it is too late to find out. Core counts and decides
//! when; this shows the question above the conversation.

use std::time::Duration;

use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::command::RecoveryKeyQuestionStep,
    state::{RECOVERY_KEY_QUESTIONS, SecureBackupGateState, SessionState},
};

use crate::{
    i18n::{t, tf},
    settings::encryption::make_new_key,
    store::Store,
};

/// A client left open for days still asks.
const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);

pub struct KeyQuestion {
    store: Entity<Store>,
    /// Core was asked for this session.
    checking: Option<Task<()>>,
    /// The question the user put off until the next start.
    later: Option<u8>,
    _observe: Subscription,
}

impl KeyQuestion {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let _observe = cx.observe(&store, |this, _, cx| this.state_changed(cx));
        let mut this = Self {
            store,
            checking: None,
            later: None,
            _observe,
        };
        this.state_changed(cx);
        this
    }

    fn state_changed(&mut self, cx: &mut Context<Self>) {
        let state = self.store.read(cx).state();
        // Only an account whose key works has one to look for.
        let has_key = matches!(state.session, SessionState::Ready(_))
            && state.secure_backup_gate == SecureBackupGateState::Ready;
        if !has_key {
            self.checking = None;
        } else if self.checking.is_none() {
            self.checking = Some(cx.spawn(async move |this, cx| {
                while this
                    .update(cx, |this, cx| this.send(RecoveryKeyQuestionStep::Check, cx))
                    .is_ok()
                {
                    cx.background_executor().timer(CHECK_EVERY).await;
                }
            }));
        }
        cx.notify();
    }

    fn send(&self, step: RecoveryKeyQuestionStep, cx: &App) {
        self.store.read(cx).bridge().recovery_key_question(step);
    }

    fn due(&self, cx: &App) -> Option<u8> {
        self.checking.as_ref()?;
        // Nobody waits a week for a picture of it.
        #[cfg(feature = "driver")]
        if std::env::var_os("KOUSHI_GPUI_KEY_QUESTION").is_some() {
            return Some(1).filter(|due| self.later != Some(*due));
        }
        let state = self.store.read(cx).state();
        let due = state.e2ee_trust.key_management.recovery_key_question;
        due.filter(|due| self.later != Some(*due))
    }

    fn put_off(&mut self, cx: &mut Context<Self>) {
        self.later = self.due(cx);
        cx.notify();
    }
}

impl Render for KeyQuestion {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(number) = self.due(cx) else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        v_flex()
            .id("key-question")
            .test_support()
            .flex_none()
            .w_full()
            .gap_2()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .child(crate::ui::label(t("keyQuestion.title")))
            .child(crate::ui::muted(t("keyQuestion.copy"), cx))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("key-question-yes")
                            .primary()
                            .small()
                            .label(t("keyQuestion.yes"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.put_off(cx);
                                this.send(RecoveryKeyQuestionStep::Answered, cx);
                            })),
                    )
                    .child(
                        Button::new("key-question-no")
                            .outline()
                            .small()
                            .label(t("keyQuestion.no"))
                            // Making the new key starts the count again.
                            .on_click(cx.listener(|this, _, window, cx| {
                                let this_view = cx.weak_entity();
                                // The app then shows the new key by itself.
                                let agreed = move |_: &mut Window, cx: &mut App| {
                                    this_view.update(cx, |this, cx| this.put_off(cx)).ok();
                                };
                                make_new_key(&this.store, agreed, window, cx);
                            })),
                    )
                    .child(
                        Button::new("key-question-later")
                            .ghost()
                            .small()
                            .label(t("keyQuestion.later"))
                            .on_click(cx.listener(|this, _, _, cx| this.put_off(cx))),
                    )
                    .child(crate::ui::muted(
                        tf(
                            "keyQuestion.count",
                            &[
                                ("number", &number.to_string()),
                                ("total", &RECOVERY_KEY_QUESTIONS.to_string()),
                            ],
                        ),
                        cx,
                    )),
            )
            .into_any_element()
    }
}
