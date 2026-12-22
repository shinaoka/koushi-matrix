//! Everything before a session is ready: sign-in, identity setup, recovery.
//! Secrets are read from their inputs or Core state at the moment of use and
//! are never kept in a field or formatted.

mod sign_in;

use std::time::Duration;

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        alert::Alert,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        spinner::Spinner,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    LoginRefusal,
    protocol::{AccountCommand, CoreCommand, CoreFailure, RequestId},
    state::{
        AppState, SecureBackupSetupState, SessionLockReason, SessionState,
        SlidingSyncCapabilityFailureKind, SoftLogoutReauthState, VerificationAccountKind,
        VerificationCancelReason, VerificationGateFailureKind, VerificationGateRejectReason,
    },
};

use crate::{
    Login,
    i18n::t,
    recovery_key::{KeySaved, RecoveryKeyView},
    settings::uia,
    store::{Store, StoreEvent},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Screen {
    SignIn,
    Connecting,
    /// Emoji from another of this account's sessions, to compare.
    Compare,
    Setup,
    Reveal,
    Verify,
    Locked,
    Blocked,
    Rejected,
}

fn screen_of(state: &AppState) -> Screen {
    match &state.session {
        SessionState::SignedOut => Screen::SignIn,
        SessionState::AwaitingVerification { gate, .. }
            if gate.account_kind == VerificationAccountKind::NewIdentity =>
        {
            Screen::Setup
        }
        SessionState::AwaitingVerification { .. } => Screen::Verify,
        SessionState::AwaitingBootstrapConfirmation { .. } => Screen::Reveal,
        SessionState::Locked(_) => Screen::Locked,
        SessionState::CapabilityBlocked { .. } => Screen::Blocked,
        SessionState::Rejecting { .. } => Screen::Rejected,
        SessionState::Verifying { sas_emojis, .. } if !sas_emojis.is_empty() => Screen::Compare,
        _ => Screen::Connecting,
    }
}

fn failure_message(failure: &CoreFailure) -> SharedString {
    match failure {
        CoreFailure::LoginFailed { .. }
        | CoreFailure::RecoveryFailed { .. }
        | CoreFailure::AccountOperationFailed { .. } => crate::failure::failure_text(failure),
        _ => t("gate.verificationCommandFailed"),
    }
}

pub struct SessionView {
    store: Entity<Store>,
    sign_in: sign_in::SignIn,
    password: Entity<InputState>,
    /// Protects the backup besides its recovery key, if the user wants one.
    passphrase: Entity<InputState>,
    /// Whether the user asked to set one.
    with_passphrase: bool,
    secret: Entity<InputState>,
    reauth: Entity<InputState>,
    error: Option<SharedString>,
    /// The request this screen is waiting on, while it runs.
    pending: Option<RequestId>,
    screen: Option<Screen>,
    recovery_key: Entity<RecoveryKeyView>,
    _subscriptions: Vec<Subscription>,
}

impl SessionView {
    pub fn new(
        store: Entity<Store>,
        login: Option<Login>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let login = login.unwrap_or_default();
        let sign_in =
            sign_in::SignIn::new(&login, store.read(cx).bridge().is_local_only(), window, cx);
        let mut field = |placeholder: SharedString, value: String, masked: bool| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
                    .masked(masked)
            })
        };
        let password = field(t("auth.password"), login.password, true);
        let passphrase = field(t("gate.passphrase"), String::new(), true);
        let secret = field(t("auth.recoverySecret"), String::new(), true);
        let reauth = field(t("auth.password"), String::new(), true);
        let mut subscriptions = vec![
            cx.observe_in(&store, window, |this, _, window, cx| {
                this.state_changed(window, cx)
            }),
            cx.subscribe(&store, |this, _, event, cx| {
                if let StoreEvent::Failed { request_id, .. } = event
                    && this.sign_in_failed(*request_id)
                {
                    cx.notify();
                    return;
                }
                if let StoreEvent::Failed {
                    request_id,
                    failure,
                } = event
                    && this.pending == Some(*request_id)
                {
                    this.pending = None;
                    this.error = Some(failure_message(failure));
                    cx.notify();
                }
                if let StoreEvent::Core(event) = event {
                    this.browser_event(event, cx);
                }
            }),
        ];
        for input in sign_in.inputs() {
            subscriptions.push(cx.subscribe(input, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.sign_in_edited(cx);
                }
            }));
        }
        let inputs = [&password, &passphrase, &secret, &reauth];
        for input in sign_in.inputs().into_iter().chain(inputs) {
            subscriptions.push(
                cx.subscribe_in(input, window, |this, input, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. })
                        && !input.update(cx, |input, _| input.is_composing())
                    {
                        this.submit(window, cx);
                    }
                }),
            );
        }
        for (input, id) in [
            (&password, "auth.password"),
            (&passphrase, "gate.passphrase"),
            (&secret, "auth.recoverySecret"),
            (&reauth, "auth.password"),
        ] {
            crate::ui::follow_language(input, id, cx);
        }
        let recovery_key = cx.new(|cx| RecoveryKeyView::new(store.clone(), cx));
        subscriptions.push(cx.subscribe_in(
            &recovery_key,
            window,
            |this, _, _: &KeySaved, window, cx| this.submit(window, cx),
        ));
        let mut this = Self {
            store,
            sign_in,
            password,
            passphrase,
            with_passphrase: false,
            secret,
            reauth,
            error: None,
            pending: None,
            screen: None,
            recovery_key,
            _subscriptions: subscriptions,
        };
        this.state_changed(window, cx);
        this
    }

    fn state(&self, cx: &App) -> std::sync::Arc<AppState> {
        self.store.read(cx).state().clone()
    }

    /// Moves focus to the first field of a new screen that needs input.
    fn state_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let screen = screen_of(&self.state(cx));
        if self.screen != Some(screen) {
            self.screen = Some(screen);
            self.error = None;
            self.pending = None;
            let empty = |input: &Entity<InputState>, cx: &App| input.read(cx).value().is_empty();
            let target = match screen {
                Screen::SignIn => [&self.sign_in.username, &self.password]
                    .into_iter()
                    .find(|input| empty(input, cx)),
                Screen::Verify => Some(&self.secret),
                Screen::Locked => Some(&self.reauth),
                _ => None,
            };
            if let Some(input) = target {
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            self.discover(Duration::ZERO, cx);
        }
        cx.notify();
    }

    fn value(input: &Entity<InputState>, cx: &App) -> String {
        input.read(cx).value().to_string()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        if self.pending.is_some() {
            return;
        }
        let state = self.state(cx);
        let bridge = self.store.read(cx).bridge();
        let request = match screen_of(&state) {
            Screen::SignIn => {
                let Some(request) = self.submit_password(cx) else {
                    return;
                };
                request
            }
            Screen::Setup => {
                let given = |input| Some(Self::value(input, cx)).filter(|text| !text.is_empty());
                bridge.bootstrap_identity(given(&self.password), given(&self.passphrase))
            }
            Screen::Verify => {
                let secret = Self::value(&self.secret, cx);
                if secret.trim().is_empty() {
                    return;
                }
                bridge.recover(secret)
            }
            Screen::Locked => {
                let password = Self::value(&self.reauth, cx);
                if password.is_empty() {
                    return;
                }
                bridge.soft_logout_reauth(password)
            }
            Screen::Reveal => {
                if let SessionState::AwaitingBootstrapConfirmation { flow_id, .. } = &state.session
                {
                    bridge.confirm_recovery_key_saved(*flow_id)
                } else {
                    return;
                }
            }
            Screen::Blocked => bridge.restore_last_session(),
            Screen::Connecting | Screen::Compare | Screen::Rejected => return,
        };
        self.error = None;
        self.pending = Some(request);
        cx.notify();
    }

    /// Asks another signed-in session of this account to verify this one.
    fn verify_with_other_device(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |store, _| {
            let request = store.bridge().send(|request_id| {
                CoreCommand::Account(AccountCommand::StartOwnUserSas {
                    request_id,
                    flow_id: request_id.sequence,
                })
            });
            store.watch(request, t("gate.otherDevice"));
        });
    }

    /// Answers the emoji comparison of the sign-in gate.
    fn answer_comparison(&mut self, matches: bool, cx: &mut Context<Self>) {
        let flow_id = match &self.store.read(cx).state().session {
            SessionState::Verifying { flow_id, .. } => *flow_id,
            _ => return,
        };
        self.store.update(cx, |store, _| {
            let request = store.bridge().send(|request_id| {
                CoreCommand::Account(if matches {
                    AccountCommand::ConfirmSasVerification {
                        request_id,
                        flow_id,
                    }
                } else {
                    AccountCommand::CancelVerification {
                        request_id,
                        flow_id,
                        reason: VerificationCancelReason::Mismatch,
                    }
                })
            });
            store.watch(request, t("gate.title"));
        });
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.pending = None;
        self.store.read(cx).bridge().logout();
        cx.notify();
    }

    /// Core-side busy states that the local request does not cover.
    fn busy(&self, state: &AppState) -> bool {
        self.pending.is_some()
            || matches!(
                state.session,
                SessionState::Authenticating { .. } | SessionState::Verifying { .. }
            )
            || matches!(
                state.e2ee_trust.key_management.secure_backup_setup,
                SecureBackupSetupState::SettingUp { .. }
            )
            || matches!(
                state.soft_logout_reauth,
                SoftLogoutReauthState::Authenticating { .. }
            )
    }

    /// An error Core reports in state rather than as a failed request.
    fn state_error(&self, state: &AppState) -> Option<SharedString> {
        match &state.session {
            SessionState::SignedOut => sign_in::login_failure(state),
            SessionState::AwaitingVerification { gate, .. } => {
                gate.failure.map(|failure| match failure {
                    VerificationGateFailureKind::Mismatch => {
                        t("gate.secureBackupFailureInvalidRecoveryKey")
                    }
                    VerificationGateFailureKind::Network => t("gate.secureBackupFailureNetwork"),
                    VerificationGateFailureKind::Timeout => t("gate.secureBackupFailureTimeout"),
                    VerificationGateFailureKind::NoProofMethod => t("gate.failureNoProof"),
                    _ => t("gate.failureSdk"),
                })
            }
            SessionState::Locked(_) => match state.soft_logout_reauth {
                SoftLogoutReauthState::Failed { kind, .. } => Some(uia::failure_text(kind)),
                _ => None,
            },
            _ => None,
        }
    }

    fn field(
        label: impl Into<SharedString>,
        input: &Entity<InputState>,
        disabled: bool,
    ) -> impl IntoElement {
        v_flex()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(label.into()),
            )
            .child(Input::new(input).disabled(disabled))
    }

    fn button(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        Button::new(id)
            .primary()
            .w_full()
            .label(label)
            .loading(busy)
            .disabled(busy)
            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
    }

    fn sign_out_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        Button::new("sign-out")
            .ghost()
            .w_full()
            .label(t("gate.signOut"))
            .on_click(cx.listener(|this, _, _, cx| this.sign_out(cx)))
    }
}

fn heading(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    error: Option<SharedString>,
    muted: Hsla,
) -> impl IntoElement {
    let subtitle = subtitle.into();
    v_flex()
        .gap_3()
        .child(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(muted)
                        .child("KOUSHI"),
                )
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.into()),
                )
                .when(!subtitle.is_empty(), |column| {
                    column.child(div().text_sm().text_color(muted).child(subtitle))
                }),
        )
        .when_some(error, |column, message| {
            column.child(
                div()
                    .id("session-problem")
                    .test_support()
                    .child(Alert::error("session-error", message)),
            )
        })
}

impl Render for SessionView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state(cx);
        let screen = screen_of(&state);
        let busy = self.busy(&state);
        let error = self.error.clone().or_else(|| self.state_error(&state));
        let muted = cx.theme().muted_foreground;
        let head = |title: SharedString, subtitle: SharedString| {
            heading(title, subtitle, error.clone(), muted)
        };
        let mut card = v_flex()
            .w_full()
            .max_w(px(400.))
            .gap_4()
            .p_6()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground);
        let other_device = |cx: &mut Context<Self>| {
            Button::new("verify-other-device")
                .outline()
                .w_full()
                .label(t("gate.otherDevice"))
                .on_click(cx.listener(|this, _, _, cx| this.verify_with_other_device(cx)))
        };
        card = match screen {
            Screen::SignIn => {
                let subtitle = if self.store.read(cx).bridge().is_local_only() {
                    "Use an account on a server on this computer.".into()
                } else {
                    SharedString::default()
                };
                card.child(head(t("auth.signIn"), subtitle))
                    .child(self.sign_in_form(&state, busy, cx))
            }
            Screen::Connecting => {
                let title = match &state.session {
                    SessionState::Restoring => t("gate.preparing"),
                    SessionState::Authenticating { .. } => t("auth.connecting"),
                    SessionState::Verifying { .. } => t("gate.verifying"),
                    SessionState::LoggingOut => t("settings.signOut"),
                    _ => t("gate.finishing"),
                };
                card.child(head(title, SharedString::default())).child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(Spinner::new().small()),
                )
            }
            Screen::Compare => {
                let emojis = match &state.session {
                    SessionState::Verifying { sas_emojis, .. } => sas_emojis.clone(),
                    _ => Vec::new(),
                };
                let muted_color = cx.theme().muted_foreground;
                card.child(head(t("gate.title"), t("people.security.verifyCompare")))
                    .child(h_flex().flex_wrap().gap_3().justify_center().children(
                        emojis.into_iter().enumerate().map(|(i, e)| {
                            v_flex()
                                .id(("sas-emoji", i))
                                .items_center()
                                .w(rems(4.5))
                                .child(div().text_2xl().child(e.symbol))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_center()
                                        .text_color(muted_color)
                                        .child(e.description),
                                )
                        }),
                    ))
                    .child(
                        Button::new("sas-match")
                            .primary()
                            .w_full()
                            .label(t("gate.match"))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.answer_comparison(true, cx)),
                            ),
                    )
                    .child(
                        Button::new("sas-mismatch")
                            .outline()
                            .w_full()
                            .label(t("gate.mismatch"))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.answer_comparison(false, cx)),
                            ),
                    )
            }
            Screen::Setup => card
                .child(head(t("gate.newKeyTitle"), t("gate.newKeyCopy")))
                .when(self.with_passphrase, |card| {
                    card.child(Self::field(t("gate.passphrase"), &self.passphrase, busy))
                })
                .child(self.button("bootstrap", t("gate.createRecoveryKey"), busy, cx))
                .when(!self.with_passphrase, |card| {
                    card.child(
                        Button::new("add-passphrase")
                            .link()
                            .small()
                            .label(t("gate.addPassphrase"))
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.with_passphrase = true;
                                this.passphrase
                                    .update(cx, |input, cx| input.focus(window, cx));
                                cx.notify();
                            })),
                    )
                })
                .child(self.sign_out_button(cx)),
            Screen::Reveal => card
                .child(head(
                    t("gate.secureBackupRecoveryKeyTitle"),
                    // The key's own view says what it is for.
                    SharedString::default(),
                ))
                .child(self.recovery_key.clone()),
            Screen::Verify => card
                .child(head(t("gate.title"), t("gate.verifyRecoveryKey")))
                .child(Self::field(t("auth.recoverySecret"), &self.secret, busy))
                .child(self.button("recover", t("gate.recover"), busy, cx))
                .child(other_device(cx))
                .child(self.sign_out_button(cx)),
            Screen::Locked => {
                let soft = matches!(
                    state.session_lock_reason,
                    Some(SessionLockReason::UnknownToken { soft_logout: true })
                );
                if soft {
                    card.child(head(t("auth.sessionLocked"), t("gate.locked")))
                        .child(Self::field(t("auth.password"), &self.reauth, busy))
                        .child(self.button("reauth", t("auth.signIn"), busy, cx))
                        .children(self.browser_part(&state, busy, cx))
                        .child(self.sign_out_button(cx))
                } else {
                    card.child(head(t("gate.sessionExpired"), t("gate.sessionExpiredCopy")))
                        .children(self.browser_part(&state, busy, cx))
                        .child(self.sign_out_button(cx))
                }
            }
            Screen::Blocked => {
                let detail = match &state.session {
                    SessionState::CapabilityBlocked { failure, .. } => t(match failure {
                        SlidingSyncCapabilityFailureKind::Unsupported => "slidingSync.unsupported",
                        SlidingSyncCapabilityFailureKind::Unreachable => "slidingSync.unreachable",
                        SlidingSyncCapabilityFailureKind::InvalidResponse => {
                            "slidingSync.invalidResponse"
                        }
                    }),
                    _ => SharedString::default(),
                };
                card.child(head(t("slidingSync.blockedTitle"), detail))
                    .child(self.button("retry", t("gate.retry"), busy, cx))
                    .child(self.sign_out_button(cx))
            }
            Screen::Rejected => {
                let detail = t(match &state.session {
                    SessionState::Rejecting {
                        reason: VerificationGateRejectReason::ExistingIdentityWithoutProof,
                        ..
                    } => "gate.rejectNoProof",
                    _ => "gate.rejectUser",
                });
                card.child(head(t("gate.title"), detail))
                    .child(self.sign_out_button(cx))
            }
        };
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                div()
                    .id("session-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .min_h_full()
                            .w_full()
                            .items_center()
                            .justify_center()
                            .p_4()
                            .child(card),
                    ),
            )
    }
}
