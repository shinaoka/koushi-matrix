//! Everything before a session is ready: sign-in, identity setup, recovery.
//! Secrets are read from their inputs or Core state at the moment of use and
//! are never kept in a field or formatted.

use std::time::Duration;

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, IconName, Sizable as _,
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
    protocol::{CoreFailure, LoginFailureKind, RecoveryFailureKind, RequestId},
    state::{
        AppState, AuthFailureKind, SecureBackupSetupState, SessionLockReason, SessionState,
        SlidingSyncCapabilityFailureKind, SoftLogoutReauthState, VerificationAccountKind,
        VerificationGateFailureKind, VerificationGateRejectReason,
    },
};

use crate::{
    Login,
    store::{Store, StoreEvent},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Screen {
    SignIn,
    Connecting,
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
        _ => Screen::Connecting,
    }
}

fn failure_message(failure: &CoreFailure) -> SharedString {
    match failure {
        CoreFailure::LoginFailed { kind } => match kind {
            LoginFailureKind::InvalidCredentials => "Wrong username or password.",
            LoginFailureKind::Network => {
                "Could not reach the server. Check the address and that it is running."
            }
            LoginFailureKind::RateLimited => "Too many attempts. Wait a moment and try again.",
            LoginFailureKind::Timeout => "The server took too long to answer. Try again.",
            LoginFailureKind::Unsupported => "This server does not support password sign-in.",
            LoginFailureKind::Store => "Could not save the session on this computer.",
            LoginFailureKind::Server => "The server reported a problem. Try again later.",
        },
        CoreFailure::RecoveryFailed { kind } => match kind {
            RecoveryFailureKind::InvalidRecoveryKey => {
                "That recovery key does not match this account. Check it and try again."
            }
            RecoveryFailureKind::Network | RecoveryFailureKind::Timeout => {
                "Could not reach the server. Try again."
            }
            RecoveryFailureKind::Server => "The server reported a problem. Try again later.",
        },
        CoreFailure::AccountOperationFailed { kind } => auth_failure_message(*kind),
        _ => "Something went wrong. Try again.",
    }
    .into()
}

fn auth_failure_message(kind: AuthFailureKind) -> &'static str {
    match kind {
        AuthFailureKind::InvalidCredentials | AuthFailureKind::Forbidden => {
            "That password was not accepted."
        }
        AuthFailureKind::Network | AuthFailureKind::Timeout => {
            "Could not reach the server. Try again."
        }
        AuthFailureKind::RateLimited => "Too many attempts. Wait a moment and try again.",
        AuthFailureKind::Cancelled => "The request was cancelled.",
        AuthFailureKind::Unsupported => "The server does not support this.",
        AuthFailureKind::Store => "Could not save the session on this computer.",
        AuthFailureKind::Sdk => "Something went wrong. Try again.",
    }
}

pub struct SessionView {
    store: Entity<Store>,
    homeserver: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    secret: Entity<InputState>,
    reauth: Entity<InputState>,
    error: Option<SharedString>,
    /// The request this screen is waiting on, while it runs.
    pending: Option<RequestId>,
    screen: Option<Screen>,
    copied: bool,
    copy_reset: Option<Task<()>>,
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
        let mut field = |placeholder: &'static str, value: String, masked: bool| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
                    .masked(masked)
            })
        };
        let homeserver = field("http://127.0.0.1:8008", login.homeserver, false);
        let username = field("Username", login.username, false);
        let password = field("Password", login.password, true);
        let secret = field("Recovery key", String::new(), true);
        let reauth = field("Password", String::new(), true);
        let mut subscriptions = vec![
            cx.observe_in(&store, window, |this, _, window, cx| {
                this.state_changed(window, cx)
            }),
            cx.subscribe(&store, |this, _, event, cx| {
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
            }),
        ];
        for input in [&homeserver, &username, &password, &secret, &reauth] {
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
        let mut this = Self {
            store,
            homeserver,
            username,
            password,
            secret,
            reauth,
            error: None,
            pending: None,
            screen: None,
            copied: false,
            copy_reset: None,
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
                Screen::SignIn => [&self.homeserver, &self.username, &self.password]
                    .into_iter()
                    .find(|input| empty(input, cx)),
                Screen::Setup => Some(&self.password).filter(|input| empty(input, cx)),
                Screen::Verify => Some(&self.secret),
                Screen::Locked => Some(&self.reauth),
                _ => None,
            };
            if let Some(input) = target {
                input.update(cx, |input, cx| input.focus(window, cx));
            }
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
                let (homeserver, username, password) = (
                    Self::value(&self.homeserver, cx),
                    Self::value(&self.username, cx),
                    Self::value(&self.password, cx),
                );
                if homeserver.trim().is_empty() || username.trim().is_empty() || password.is_empty()
                {
                    self.error = Some("Enter the server, username and password.".into());
                    cx.notify();
                    return;
                }
                match bridge.login(
                    homeserver.trim().to_owned(),
                    username.trim().to_owned(),
                    password,
                ) {
                    Ok(request) => request,
                    Err(_) => {
                        self.error = Some(
                            "This experiment only signs in to a server on this computer, such as http://127.0.0.1:8008."
                                .into(),
                        );
                        cx.notify();
                        return;
                    }
                }
            }
            Screen::Setup => {
                let password = Self::value(&self.password, cx);
                if password.is_empty() {
                    self.error = Some("Enter your account password.".into());
                    cx.notify();
                    return;
                }
                bridge.bootstrap_identity(password)
            }
            Screen::Verify => {
                let secret = Self::value(&self.secret, cx);
                if secret.trim().is_empty() {
                    self.error = Some("Enter your recovery key.".into());
                    cx.notify();
                    return;
                }
                bridge.recover(secret)
            }
            Screen::Locked => {
                let password = Self::value(&self.reauth, cx);
                if password.is_empty() {
                    self.error = Some("Enter your password.".into());
                    cx.notify();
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
            Screen::Connecting | Screen::Rejected => return,
        };
        self.error = None;
        self.pending = Some(request);
        cx.notify();
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.pending = None;
        self.store.read(cx).bridge().logout();
        cx.notify();
    }

    fn copy_key(&mut self, cx: &mut Context<Self>) {
        let key = match &self.state(cx).e2ee_trust.key_management.secure_backup_setup {
            SecureBackupSetupState::RecoveryKeyReady { recovery_key, .. } => {
                recovery_key.expose_secret().to_owned()
            }
            _ => return,
        };
        cx.write_to_clipboard(ClipboardItem::new_string(key));
        self.copied = true;
        self.copy_reset = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            this.update(cx, |this, cx| {
                this.copied = false;
                cx.notify();
            })
            .ok();
        }));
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
            SessionState::AwaitingVerification { gate, .. } => {
                gate.failure.map(|failure| match failure {
                    VerificationGateFailureKind::Mismatch => {
                        "That recovery key does not match this account.".into()
                    }
                    VerificationGateFailureKind::Network | VerificationGateFailureKind::Timeout => {
                        "Could not reach the server. Try again.".into()
                    }
                    VerificationGateFailureKind::NoProofMethod => {
                        "This account has no way to verify this device here.".into()
                    }
                    _ => "Verification did not work. Try again.".into(),
                })
            }
            SessionState::Locked(_) => match state.soft_logout_reauth {
                SoftLogoutReauthState::Failed { kind, .. } => {
                    Some(auth_failure_message(kind).into())
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn field(label: &'static str, input: &Entity<InputState>, disabled: bool) -> impl IntoElement {
        v_flex()
            .gap_1()
            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(label))
            .child(Input::new(input).disabled(disabled))
    }

    fn button(
        &self,
        id: &'static str,
        label: &'static str,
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
            .label("Sign out")
            .on_click(cx.listener(|this, _, _, cx| this.sign_out(cx)))
    }
}

fn heading(
    title: &'static str,
    subtitle: &'static str,
    error: Option<SharedString>,
    muted: Hsla,
) -> impl IntoElement {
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
                        .child(title),
                )
                .child(div().text_sm().text_color(muted).child(subtitle)),
        )
        .when_some(error, |column, message| {
            column.child(Alert::error("session-error", message))
        })
}

impl Render for SessionView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state(cx);
        let screen = screen_of(&state);
        let busy = self.busy(&state);
        let error = self.error.clone().or_else(|| self.state_error(&state));
        let muted = cx.theme().muted_foreground;
        let head = |title: &'static str, subtitle: &'static str| {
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
        card = match screen {
            Screen::SignIn => card
                .child(head("Sign in", "Use an account on a server on this computer."))
                .child(Self::field("Homeserver", &self.homeserver, busy))
                .child(Self::field("Username", &self.username, busy))
                .child(Self::field("Password", &self.password, busy))
                .child(self.button("sign-in", "Sign in", busy, cx)),
            Screen::Connecting => {
                let (title, detail) = match &state.session {
                    SessionState::Restoring => ("Restoring your session", "Opening your account…"),
                    SessionState::Authenticating { .. } => ("Signing in", "Contacting the server…"),
                    SessionState::LoggingOut => ("Signing out", "Closing your session…"),
                    _ => ("Connecting", "Getting your account ready…"),
                };
                card.child(head(title, detail)).child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(Spinner::new().small())
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("This can take a few seconds."),
                        ),
                )
            }
            Screen::Setup => card
                .child(head(
                    "Set up encryption",
                    "Enter your account password to create the keys that protect your messages. You will then get a recovery key."))
                .child(Self::field("Account password", &self.password, busy))
                .child(self.button("bootstrap", "Set up", busy, cx))
                .child(self.sign_out_button(cx)),
            Screen::Reveal => {
                let key = match &state.e2ee_trust.key_management.secure_backup_setup {
                    SecureBackupSetupState::RecoveryKeyReady { recovery_key, .. } => {
                        recovery_key.expose_secret().to_owned()
                    }
                    _ => String::new(),
                };
                let copied = self.copied;
                let theme = cx.theme();
                card.child(head(
                    "Save your recovery key",
                    "You need it to read your messages on a new device. Store it somewhere safe; it is shown only once."))
                .child(
                    div()
                        .id("recovery-key")
                        .w_full()
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.muted)
                        .font_family(theme.mono_font_family.clone())
                        .text_sm()
                        .whitespace_normal()
                        .child(key),
                )
                .child(
                    Button::new("copy-key")
                        .outline()
                        .w_full()
                        .icon(if copied { IconName::Check } else { IconName::Copy })
                        .label(if copied { "Copied" } else { "Copy" })
                        .on_click(cx.listener(|this, _, _, cx| this.copy_key(cx))),
                )
                .child(self.button("saved", "I saved it", busy, cx))
            }
            Screen::Verify => card
                .child(head(
                    "Verify this device",
                    "Enter your recovery key to unlock your encrypted messages here."))
                .child(Self::field("Recovery key", &self.secret, busy))
                .child(self.button("recover", "Verify", busy, cx))
                .child(self.sign_out_button(cx)),
            Screen::Locked => {
                let soft = matches!(
                    state.session_lock_reason,
                    Some(SessionLockReason::UnknownToken { soft_logout: true })
                );
                if soft {
                    card.child(head(
                        "You were signed out",
                        "The server ended this session. Enter your password to continue where you left off."))
                    .child(Self::field("Password", &self.reauth, busy))
                    .child(self.button("reauth", "Sign in again", busy, cx))
                    .child(self.sign_out_button(cx))
                } else {
                    card.child(head(
                        "This session has ended",
                        "The server no longer accepts this session. Sign out, then sign in again."))
                    .child(self.sign_out_button(cx))
                }
            }
            Screen::Blocked => {
                let detail = match &state.session {
                    SessionState::CapabilityBlocked { failure, .. } => match failure {
                        SlidingSyncCapabilityFailureKind::Unsupported => {
                            "This server does not offer the sync method Koushi needs."
                        }
                        SlidingSyncCapabilityFailureKind::Unreachable => {
                            "The server could not be reached. Check that it is running."
                        }
                        SlidingSyncCapabilityFailureKind::InvalidResponse => {
                            "The server answered in a way Koushi does not understand."
                        }
                    },
                    _ => "",
                };
                card.child(head("Cannot use this server", detail))
                    .child(self.button("retry", "Try again", busy, cx))
                    .child(self.sign_out_button(cx))
            }
            Screen::Rejected => {
                let detail = match &state.session {
                    SessionState::Rejecting {
                        reason: VerificationGateRejectReason::ExistingIdentityWithoutProof,
                        ..
                    } => "This account already has encryption keys and this device could not prove it belongs to you.",
                    _ => "This device was not verified.",
                };
                card.child(head("Device not verified", detail))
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
