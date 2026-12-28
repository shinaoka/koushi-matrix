//! The warning about this account's other sessions that are not verified.
//! Core decides when it is due; this shows it and tells Core when it is
//! dismissed. It is a strip above the conversation, not a dialog, so a message
//! being typed keeps the keyboard.

use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        scroll::ScrollableElement as _,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand},
    state::{
        AppState, DeviceTrustSummary, OtherSessionsSignOutCapability, SessionState,
        UnverifiedOwnSessionsAlert,
    },
};

use crate::{
    i18n::{t, tf},
    settings::{Page, SettingsDialog, device_title, unverified_others},
    store::Store,
};

pub struct OwnSessionsAlert {
    store: Entity<Store>,
    /// The alert the user already answered. Core clears it a moment later; this
    /// keeps the strip from showing again in between.
    answered: Option<UnverifiedOwnSessionsAlert>,
    _observe: Subscription,
}

/// What `answered` should be after Core's state changed: an answered alert is
/// forgotten once Core no longer has it, so a later alert shows again.
fn answered_after(
    answered: Option<UnverifiedOwnSessionsAlert>,
    current: Option<UnverifiedOwnSessionsAlert>,
) -> Option<UnverifiedOwnSessionsAlert> {
    answered.filter(|_| current.is_some())
}

/// The alert to show: only for a signed-in account, and not one already answered.
fn due(
    state: &AppState,
    answered: Option<UnverifiedOwnSessionsAlert>,
) -> Option<UnverifiedOwnSessionsAlert> {
    if !matches!(state.session, SessionState::Ready(_)) {
        return None;
    }
    state
        .e2ee_trust
        .unverified_own_sessions_alert
        .filter(|alert| Some(*alert) != answered)
}

/// Where the other sessions can be signed out, as the explanation names it.
fn explanation(state: &AppState) -> &'static str {
    if crate::settings::account_url(state).is_some() {
        "ownSessions.explain"
    } else if matches!(
        state
            .account_management_capabilities
            .sign_out_other_sessions,
        OtherSessionsSignOutCapability::Enabled { .. }
    ) {
        "ownSessions.explainInKoushi"
    } else {
        "ownSessions.explainOtherClient"
    }
}

/// The unverified sessions, the most recently seen first.
fn listed(devices: &[DeviceTrustSummary]) -> Vec<&DeviceTrustSummary> {
    let mut list = unverified_others(devices);
    list.sort_by_key(|d| std::cmp::Reverse(d.last_seen_ts.unwrap_or(0)));
    list
}

impl OwnSessionsAlert {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |this, store, cx| {
            let current = store
                .read(cx)
                .state()
                .e2ee_trust
                .unverified_own_sessions_alert;
            this.answered = answered_after(this.answered, current);
            cx.notify();
        });
        Self {
            store,
            answered: None,
            _observe: observe,
        }
    }

    fn answer(&mut self, alert: UnverifiedOwnSessionsAlert, cx: &mut Context<Self>) {
        self.answered = Some(alert);
        crate::settings::ui::send(&self.store, cx, t("ownSessions.later"), |request_id| {
            CoreCommand::App(AppCommand::DismissUnverifiedOwnSessionsAlert { request_id })
        });
        cx.notify();
    }
}

impl Render for OwnSessionsAlert {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let Some(alert) = due(&state, self.answered) else {
            return div().into_any_element();
        };
        let SessionState::Ready(info) = &state.session else {
            return div().into_any_element();
        };
        let account = state
            .profile
            .own
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(&info.user_id)
            .to_owned();
        let sessions = listed(&state.e2ee_trust.devices);
        v_flex()
            .id("own-sessions-alert")
            .test_support()
            .flex_none()
            .w_full()
            .gap_2()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted)
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(tf("ownSessions.title", &[("account", &account)])),
            )
            .child(crate::ui::muted(
                tf(
                    "ownSessions.account",
                    &[("userId", &info.user_id), ("homeserver", &info.homeserver)],
                ),
                cx,
            ))
            .child(div().text_sm().child(tf(
                "ownSessions.counts",
                &[
                    ("total", &alert.total_sessions.to_string()),
                    ("unverified", &alert.unverified_sessions.to_string()),
                ],
            )))
            .child(
                // Many sessions scroll here; the conversation keeps its place.
                v_flex()
                    .id("own-sessions-list")
                    .gap_1()
                    .max_h(rems(8.))
                    .overflow_y_scrollbar()
                    .children(sessions.iter().enumerate().map(|(index, device)| {
                        div()
                            .id(("own-session", index))
                            .flex_none()
                            .text_sm()
                            .truncate()
                            .child(format!("• {}", device_title(device)))
                    })),
            )
            .child(crate::ui::muted(t(explanation(&state)), cx))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("own-sessions-review")
                            .primary()
                            .small()
                            .label(t("ownSessions.review"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.answer(alert, cx);
                                SettingsDialog::open_page(
                                    this.store.clone(),
                                    Page::Sessions,
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("own-sessions-later")
                            .ghost()
                            .small()
                            .label(t("ownSessions.later"))
                            .on_click(cx.listener(move |this, _, _, cx| this.answer(alert, cx))),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use koushi_gpui_bridge::state::SessionInfo;

    fn alert(unverified: u32) -> UnverifiedOwnSessionsAlert {
        UnverifiedOwnSessionsAlert {
            total_sessions: 4,
            unverified_sessions: unverified,
        }
    }

    #[test]
    fn an_answered_alert_stays_hidden_until_core_clears_it() {
        let answered = Some(alert(2));
        assert_eq!(answered_after(answered, Some(alert(2))), answered);
        assert_eq!(answered_after(answered, None), None);
    }

    #[test]
    fn the_same_alert_is_not_shown_twice() {
        let mut state = AppState::default();
        state.e2ee_trust.unverified_own_sessions_alert = Some(alert(2));
        // Only a signed-in account is warned.
        assert_eq!(due(&state, None), None);
        state.session = SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: "@member:example.invalid".into(),
            device_id: "DEVICE".into(),
            authentication_method: Default::default(),
        });
        assert_eq!(due(&state, None), Some(alert(2)));
        assert_eq!(due(&state, Some(alert(2))), None);
        // A different alert is a new one.
        assert_eq!(due(&state, Some(alert(1))), Some(alert(2)));
    }

    #[test]
    fn the_most_recently_seen_session_comes_first() {
        let device = |id: &str, seen: Option<u64>| DeviceTrustSummary {
            user_id: "@member:example.invalid".into(),
            device_id: id.into(),
            trust_level: koushi_gpui_bridge::state::DeviceTrustLevel::Unverified,
            display_name: None,
            last_seen_ts: seen,
            is_current: false,
        };
        let devices = [
            device("OLD", Some(1)),
            device("NEW", Some(9)),
            device("NEVER", None),
        ];
        let ids: Vec<_> = listed(&devices)
            .iter()
            .map(|d| d.device_id.as_str())
            .collect();
        assert_eq!(ids, ["NEW", "OLD", "NEVER"]);
    }
}
