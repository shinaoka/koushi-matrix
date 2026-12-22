//! Everything before a session is ready: sign-in, identity setup, recovery.

use gpui_kit::{
    component::{
        ActiveTheme as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputState},
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::state::{SecureBackupSetupState, SessionState, VerificationAccountKind};

use crate::{Login, store::Store};

pub struct SessionView {
    store: Entity<Store>,
    homeserver: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    secret: Entity<InputState>,
    error: Option<SharedString>,
    _subscription: Subscription,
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
        let subscription = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            homeserver,
            username,
            password,
            secret,
            error: None,
            _subscription: subscription,
        }
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        let value = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let result = self.store.read(cx).bridge().login(
            value(&self.homeserver),
            value(&self.username),
            value(&self.password),
        );
        self.error = result
            .err()
            .map(|_| "This experiment only signs in to a homeserver on this computer.".into());
        cx.notify();
    }
}

impl Render for SessionView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let form = v_flex().w(px(360.)).gap_3();
        let form =
            match &state.session {
                SessionState::SignedOut => form
                    .child(Input::new(&self.homeserver))
                    .child(Input::new(&self.username))
                    .child(Input::new(&self.password))
                    .children(self.error.clone())
                    .child(
                        Button::new("sign-in")
                            .primary()
                            .label("Sign in")
                            .on_click(cx.listener(|this, _, _, cx| this.sign_in(cx))),
                    ),
                SessionState::AwaitingVerification { gate, .. }
                    if gate.account_kind == VerificationAccountKind::NewIdentity =>
                {
                    form.child("Set up encryption for this account")
                        .child(Input::new(&self.password))
                        .child(Button::new("bootstrap").primary().label("Set up").on_click(
                            cx.listener(|this, _, _, cx| {
                                let password = this.password.read(cx).value().to_string();
                                this.store.read(cx).bridge().bootstrap_identity(password);
                            }),
                        ))
                }
                SessionState::AwaitingVerification { .. } => {
                    form.child("Verify this device")
                        .child(Input::new(&self.secret))
                        .child(Button::new("recover").primary().label("Verify").on_click(
                            cx.listener(|this, _, _, cx| {
                                let secret = this.secret.read(cx).value().to_string();
                                this.store.read(cx).bridge().recover(secret);
                            }),
                        ))
                }
                SessionState::AwaitingBootstrapConfirmation { flow_id, .. } => {
                    let flow_id = *flow_id;
                    let key = match &state.e2ee_trust.key_management.secure_backup_setup {
                        SecureBackupSetupState::RecoveryKeyReady { recovery_key, .. } => {
                            recovery_key.expose_secret().to_owned()
                        }
                        _ => String::new(),
                    };
                    form.child("Save your recovery key").child(key).child(
                        Button::new("saved")
                            .primary()
                            .label("I saved it")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.store
                                    .read(cx)
                                    .bridge()
                                    .confirm_recovery_key_saved(flow_id);
                            })),
                    )
                }
                _ => form.child("Connecting…"),
            };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .bg(cx.theme().background)
            .child(form)
    }
}
