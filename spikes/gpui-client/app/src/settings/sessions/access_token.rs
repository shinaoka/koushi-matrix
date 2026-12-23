//! The access token of this session: shown only while the user asks to see it,
//! hidden again after a while, when the page is left and when the session
//! changes. It is read from Core for each Reveal or Copy and kept nowhere else:
//! not in a log, not in `Debug` output, not after it is hidden.

use std::time::Duration;

use gpui_kit::{
    component::{ActiveTheme as _, Disableable as _, Sizable as _, button::Button, h_flex},
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::state::{AuthSecret, SessionInfo, SessionState};

use crate::{i18n::t, settings::ui, store::Store};

/// A revealed token hides itself after this long.
const SHOWN_FOR: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Action {
    Reveal,
    Copy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Status {
    Loading,
    Copied,
    Failed,
}

/// What is shown and which request may still change it. Pure, so that the
/// rules can be tested without a window.
#[derive(Default)]
struct Disclosure {
    token: Option<AuthSecret>,
    /// A request is out: its answer is accepted only while this is its number.
    waiting: Option<(u64, Action)>,
    last: u64,
    status: Option<Status>,
}

impl std::fmt::Debug for Disclosure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Disclosure")
            .field("revealed", &self.token.is_some())
            .field("status", &self.status)
            .finish()
    }
}

impl Disclosure {
    fn busy(&self) -> bool {
        self.waiting.is_some()
    }

    fn revealed(&self) -> bool {
        self.token.is_some()
    }

    /// Starts a request; its number goes with the request.
    fn begin(&mut self, action: Action) -> Option<u64> {
        if self.busy() {
            return None;
        }
        self.last += 1;
        self.waiting = Some((self.last, action));
        self.status = Some(Status::Loading);
        Some(self.last)
    }

    /// Takes the answer of request `number`. Returns what to do with it: the
    /// secret to put on the clipboard, if that is what was asked.
    fn arrived(&mut self, number: u64, token: Option<AuthSecret>) -> Option<AuthSecret> {
        let (waiting, action) = self.waiting?;
        if waiting != number {
            // A hidden or superseded request: the secret is dropped here.
            return None;
        }
        self.waiting = None;
        match (token.filter(|t| !t.expose_secret().is_empty()), action) {
            (None, _) => {
                self.token = None;
                self.status = Some(Status::Failed);
                None
            }
            (Some(token), Action::Reveal) => {
                self.token = Some(token);
                self.status = None;
                None
            }
            (Some(token), Action::Copy) => {
                self.status = Some(Status::Copied);
                Some(token)
            }
        }
    }

    /// Forgets the token and any request in flight.
    fn hide(&mut self) {
        self.token = None;
        self.waiting = None;
        self.status = None;
        self.last += 1;
    }
}

pub struct AccessTokenSection {
    store: Entity<Store>,
    shown: Disclosure,
    /// Hides the token after [`SHOWN_FOR`].
    timer: Option<Task<()>>,
    /// The session the token belongs to.
    session: Option<(String, String)>,
    _observe: Subscription,
}

fn ready(store: &Entity<Store>, cx: &App) -> Option<SessionInfo> {
    match &store.read(cx).state().session {
        SessionState::Ready(info) => Some(info.clone()),
        _ => None,
    }
}

fn identity(info: &Option<SessionInfo>) -> Option<(String, String)> {
    info.as_ref()
        .map(|i| (i.user_id.clone(), i.device_id.clone()))
}

impl AccessTokenSection {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |this, store, cx| {
            // Another session, or none, must not keep showing this token.
            let now = identity(&ready(&store, cx));
            if now != this.session {
                this.session = now;
                this.hide(cx);
            }
            cx.notify();
        });
        let session = identity(&ready(&store, cx));
        Self {
            store,
            shown: Disclosure::default(),
            timer: None,
            session,
            _observe: observe,
        }
    }

    /// Also called when the page is left.
    pub fn hide(&mut self, cx: &mut Context<Self>) {
        self.shown.hide();
        self.timer = None;
        cx.notify();
    }

    fn ask(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(info) = ready(&self.store, cx) else {
            return;
        };
        let Some(number) = self.shown.begin(action) else {
            return;
        };
        cx.notify();
        let (tx, rx) = futures::channel::oneshot::channel();
        self.store
            .read(cx)
            .bridge()
            .session_access_token(info, move |token| {
                let _ = tx.send(token);
            });
        cx.spawn(async move |this, cx| {
            let token = rx.await.ok().flatten();
            let _ = this.update(cx, |this, cx| this.arrived(number, token, cx));
        })
        .detach();
    }

    fn arrived(&mut self, number: u64, token: Option<AuthSecret>, cx: &mut Context<Self>) {
        if let Some(token) = self.shown.arrived(number, token) {
            // The user's own click asked for this.
            cx.write_to_clipboard(ClipboardItem::new_string(token.expose_secret().to_owned()));
        }
        if self.shown.revealed() {
            self.timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SHOWN_FOR).await;
                let _ = this.update(cx, |this, cx| this.hide(cx));
            }));
        }
        cx.notify();
    }
}

impl Render for AccessTokenSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let available = self.session.is_some();
        let revealed = self.shown.revealed();
        let busy = self.shown.busy();
        let status = if !available {
            Some(t("accessToken.unavailable"))
        } else {
            self.shown.status.map(|status| {
                t(match status {
                    Status::Loading => "accessToken.loading",
                    Status::Copied => "accessToken.copied",
                    Status::Failed => "accessToken.failed",
                })
            })
        };
        ui::section(t("accessToken.title"), cx)
            .gap_2()
            .child(crate::ui::muted(t("accessToken.explanation"), cx))
            .child(crate::ui::muted(t("accessToken.clipboardWarning"), cx))
            .child(
                div()
                    .id("access-token-value")
                    .test_support()
                    .w_full()
                    .min_w_0()
                    .text_sm()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(match &self.shown.token {
                        Some(token) => token.expose_secret().to_owned(),
                        None => "••••••••".to_owned(),
                    }),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("access-token-reveal")
                            .outline()
                            .small()
                            .label(t(if revealed {
                                "accessToken.hide"
                            } else {
                                "accessToken.reveal"
                            }))
                            .disabled(!available || (!revealed && busy))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.shown.revealed() {
                                    this.hide(cx);
                                } else {
                                    this.ask(Action::Reveal, cx);
                                }
                            })),
                    )
                    .child(
                        Button::new("access-token-copy")
                            .outline()
                            .small()
                            .label(t("accessToken.copy"))
                            .disabled(!available || busy)
                            .on_click(cx.listener(|this, _, _, cx| this.ask(Action::Copy, cx))),
                    ),
            )
            .when_some(status, |this, text| this.child(crate::ui::muted(text, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn secret() -> Option<AuthSecret> {
        Some(AuthSecret::new("synthetic-token"))
    }

    #[test]
    fn reveal_shows_the_token_and_hide_forgets_it() {
        let mut d = Disclosure::default();
        let n = d.begin(Action::Reveal).unwrap();
        assert!(d.arrived(n, secret()).is_none());
        assert!(d.revealed());
        d.hide();
        assert!(!d.revealed());
    }

    #[test]
    fn copy_hands_the_token_over_and_keeps_none() {
        let mut d = Disclosure::default();
        let n = d.begin(Action::Copy).unwrap();
        assert!(d.arrived(n, secret()).is_some());
        assert!(!d.revealed());
        assert_eq!(d.status, Some(Status::Copied));
    }

    #[test]
    fn an_answer_after_hiding_is_dropped() {
        let mut d = Disclosure::default();
        let n = d.begin(Action::Reveal).unwrap();
        d.hide();
        assert!(d.arrived(n, secret()).is_none());
        assert!(!d.revealed());
        assert!(!d.busy());
    }

    #[test]
    fn a_failure_or_an_empty_token_shows_nothing() {
        let mut d = Disclosure::default();
        let n = d.begin(Action::Reveal).unwrap();
        d.arrived(n, None);
        assert!(!d.revealed());
        assert_eq!(d.status, Some(Status::Failed));
        let n = d.begin(Action::Reveal).unwrap();
        d.arrived(n, Some(AuthSecret::new("")));
        assert!(!d.revealed());
    }

    #[test]
    fn only_one_request_runs_at_a_time() {
        let mut d = Disclosure::default();
        assert!(d.begin(Action::Reveal).is_some());
        assert!(d.begin(Action::Copy).is_none());
    }

    #[test]
    fn debug_output_never_has_the_token() {
        let mut d = Disclosure::default();
        let n = d.begin(Action::Reveal).unwrap();
        d.arrived(n, secret());
        assert!(!format!("{d:?}").contains("synthetic-token"));
    }
}
