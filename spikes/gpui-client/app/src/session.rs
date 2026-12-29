//! Everything before a session is ready: sign-in, identity setup, recovery.
//! Secrets are read from their inputs or Core state at the moment of use and
//! are never kept in a field or formatted.

mod cleanup;
mod lost_key;
pub mod own_sessions;
pub(crate) mod secure_backup;
mod sign_in;

use std::time::Duration;

use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, WindowExt as _,
        alert::Alert,
        button::{Button, ButtonVariants as _},
        dialog::DialogId,
        h_flex,
        input::{Input, InputContentType, InputEvent, InputState},
        scroll::ScrollableElement as _,
        spinner::Spinner,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    LoginRefusal,
    protocol::{
        AccountCommand, CoreCommand, CoreFailure, RequestId, command::KeptRecoveryKeyOperation,
    },
    state::{
        AppState, AuthSecret, KeptRecoveryKeyState, KeyUploadHealth, SecureBackupGateState,
        SecureBackupSetupState, SessionLockReason, SessionState, SlidingSyncCapabilityFailureKind,
        SoftLogoutReauthState, VerificationAccountKind, VerificationCancelReason,
        VerificationGateFailureKind, VerificationGateRejectReason, VerificationMethod,
        VerificationMethodCapability,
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
    /// The key was never kept and cannot be shown again.
    KeyNotKept,
    Verify,
    /// Another session of this account was asked to confirm this one.
    OtherDevice,
    /// The user saw other emoji there.
    Mismatch,
    LostKey(lost_key::LostKey),
    ApproveWithPassword,
    ApproveInBrowser,
    Working,
    BackupBlocked,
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
        SessionState::Verifying {
            method: VerificationMethod::ExistingDeviceSas,
            ..
        } => Screen::OtherDevice,
        SessionState::Ready(_) if !state.conversation_access().readable => {
            lost_key::backup_screen(state)
        }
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

/// How long another device may stay silent before the key is put forward.
const DEVICE_PATIENCE: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Attempt {
    None,
    Key,
    Device,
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
    /// The account password of the device cleanup's last step.
    cleanup_password: Entity<InputState>,
    /// The step the password above was typed for.
    cleanup_flow: Option<u64>,
    /// The account of the secrets typed on this screen.
    account: Option<String>,
    /// The cleanup command a failure would belong to.
    cleanup_request: Option<RequestId>,
    error: Option<SharedString>,
    /// The request this screen is waiting on, while it runs.
    pending: Option<RequestId>,
    screen: Option<Screen>,
    recovery_key: Entity<RecoveryKeyView>,
    /// What the last proof was tried with, so that a failure is put right.
    attempt: Attempt,
    /// The other device has not answered for a while.
    device_slow: Option<Task<()>>,
    device_is_slow: bool,
    /// Pre-flight confirmation dialog for device-to-device verification.
    device_confirm_dialog: Option<DialogId>,
    lost_key: Option<lost_key::LostKey>,
    element: lost_key::ElementKeys,
    reset: Option<lost_key::Reset>,
    reset_request: Option<RequestId>,
    /// The server's page for approving the reset, if it named one.
    page: Option<Option<SharedString>>,
    /// This screen reset the identity, so the missing backup is no surprise.
    started_over: bool,
    /// An entered key that works also stays on this computer.
    keep_key: bool,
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
        let cleanup_password = field(t("gate.cleanupAccountPassword"), String::new(), true);
        let mut subscriptions = vec![
            cx.observe_in(&store, window, |this, _, window, cx| {
                this.state_changed(window, cx)
            }),
            cx.subscribe_in(&store, window, |this, _, event, window, cx| {
                if let StoreEvent::Failed { request_id, .. } = event
                    && this.reset_request == Some(*request_id)
                {
                    this.reset_request = None;
                    this.reset_refused(window, cx);
                    return;
                }
                if let StoreEvent::Failed { request_id, .. } = event
                    && this.cleanup_request == Some(*request_id)
                {
                    this.cleanup_request = None;
                    this.error = Some(t("gate.cleanupCommandFailed"));
                    cx.notify();
                    return;
                }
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
        subscriptions.push(cx.subscribe_in(
            &cleanup_password,
            window,
            |this, input, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. })
                    && !input.update(cx, |input, _| input.is_composing())
                {
                    this.submit_cleanup_password(window, cx);
                }
            },
        ));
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
            (&cleanup_password, "gate.cleanupAccountPassword"),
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
            cleanup_password,
            cleanup_flow: None,
            account: None,
            cleanup_request: None,
            error: None,
            pending: None,
            screen: None,
            recovery_key,
            attempt: Attempt::None,
            device_slow: None,
            device_is_slow: false,
            device_confirm_dialog: None,
            lost_key: None,
            element: Default::default(),
            reset: None,
            reset_request: None,
            page: None,
            started_over: false,
            keep_key: true,
            _subscriptions: subscriptions,
        };
        this.state_changed(window, cx);
        this
    }

    fn state(&self, cx: &App) -> std::sync::Arc<AppState> {
        self.store.read(cx).state().clone()
    }

    fn screen_now(&self, state: &AppState) -> Screen {
        if let Some(screen) = self.reset_screen(state) {
            return screen;
        }
        let screen = screen_of(state);
        match self.lost_key {
            Some(step) if screen == Screen::Verify => Screen::LostKey(step),
            None if screen == Screen::Verify
                && self.attempt == Attempt::Device
                && matches!(&state.session, SessionState::AwaitingVerification { gate, .. }
                    if gate.failure == Some(VerificationGateFailureKind::Mismatch)) =>
            {
                Screen::Mismatch
            }
            _ => screen,
        }
    }

    /// Empties the fields of secrets that belong to an account or a step that
    /// is over, so that none is sent for the next one, maybe to another server.
    fn forget_secrets(&mut self, state: &AppState, window: &mut Window, cx: &mut Context<Self>) {
        let clear = |input: &Entity<InputState>, window: &mut Window, cx: &mut Context<Self>| {
            if !input.read(cx).value().is_empty() {
                crate::settings::ui::take(input, window, cx);
            }
        };
        let flow = cleanup::password_flow(&state.device_cleanup);
        if flow != self.cleanup_flow {
            self.cleanup_flow = flow;
            clear(&self.cleanup_password, window, cx);
        }
        let account = state
            .session
            .account_info()
            .map(|info| info.user_id.clone());
        if account != self.account {
            // The password that just signed in may still serve its own account.
            if self.account.is_some() {
                for input in [
                    &self.password,
                    &self.passphrase,
                    &self.secret,
                    &self.reauth,
                    &self.cleanup_password,
                ] {
                    clear(input, window, cx);
                }
            }
            self.account = account;
        }
    }

    /// Moves focus to the first field of a new screen that needs input.
    fn state_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state(cx);
        self.forget_secrets(&state, window, cx);
        let ended = self
            .follow_import(&state)
            .or_else(|| self.follow_reset(&state, window, cx));
        let screen = self.screen_now(&state);
        if self.screen != Some(screen) {
            if screen != Screen::Verify
                && let Some(id) = self.device_confirm_dialog.take()
            {
                window.close_dialog_by_id(id, cx);
            }
            self.device_is_slow = false;
            self.device_slow = (screen == Screen::OtherDevice).then(|| {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(DEVICE_PATIENCE).await;
                    this.update(cx, |this, cx| {
                        this.device_is_slow = true;
                        cx.notify();
                    })
                    .ok();
                })
            });
            if screen == Screen::Verify {
                self.look_for_element(cx);
                self.store
                    .read(cx)
                    .bridge()
                    .kept_recovery_key(KeptRecoveryKeyOperation::Inspect);
            }
            if matches!(screen, Screen::SignIn | Screen::Setup) {
                self.lost_key = None;
                self.element = Default::default();
                self.attempt = Attempt::None;
            }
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
                Screen::ApproveWithPassword => Some(&self.password),
                _ => None,
            };
            if let Some(input) = target {
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            self.discover(Duration::ZERO, cx);
        }
        if ended.is_some() {
            self.error = ended;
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
        let request = match self.screen_now(&state) {
            Screen::SignIn => {
                let Some(request) = self.submit_password(cx) else {
                    return;
                };
                request
            }
            Screen::Setup | Screen::KeyNotKept
                if matches!(state.session, SessionState::Ready(_)) =>
            {
                let Some(request) = self.create_owed_key(&state, cx) else {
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
                self.attempt = Attempt::Key;
                if self.keep_key {
                    bridge.recover_and_keep(secret)
                } else if matches!(state.session, SessionState::Ready(_)) {
                    bridge.recover_backup(secret)
                } else {
                    bridge.recover(secret)
                }
            }
            Screen::ApproveWithPassword => {
                self.approve(cx);
                return;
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
                } else if let Some(reveal) = crate::recovery_key::revealed(&state) {
                    bridge.confirm_new_recovery_key(reveal.request_id())
                } else {
                    return;
                }
            }
            Screen::Blocked => bridge.send(|request_id| {
                CoreCommand::Account(AccountCommand::RetrySlidingSyncCapability { request_id })
            }),
            Screen::BackupBlocked => bridge.retry_backup_inspection(),
            Screen::Connecting
            | Screen::Compare
            | Screen::Rejected
            | Screen::KeyNotKept
            | Screen::OtherDevice
            | Screen::Mismatch
            | Screen::LostKey(_)
            | Screen::ApproveInBrowser
            | Screen::Working => return,
        };
        self.error = None;
        self.pending = Some(request);
        cx.notify();
    }

    /// Pre-flight warning before starting device-to-device verification.
    fn confirm_verify_with_other_device(
        &mut self,
        has_key: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.device_confirm_dialog.take() {
            window.close_dialog_by_id(id, cx);
        }
        let this = cx.weak_entity();
        let slot = std::rc::Rc::new(std::cell::Cell::new(None));
        let closing_slot = slot.clone();
        let closing_this = this.clone();
        let id = window.open_dialog(cx, move |dialog, _, cx| {
            let muted = cx.theme().muted_foreground;
            let title = t("gate.deviceVerificationDialogTitle");
            let prepare = t("gate.deviceVerificationDialogPrepare");
            let copy = t("gate.deviceVerificationDialogCopy");
            let use_key = this.clone();
            let proceed = this.clone();
            let closing_slot = closing_slot.clone();
            let closing_this = closing_this.clone();
            dialog
                .title(
                    div()
                        .id("device-verification-dialog-title")
                        .child(title.clone())
                        .test_text(title),
                )
                .w(px(440.))
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let id = closing_slot.get();
                    let _ = closing_this.update(cx, |this, _| {
                        if this.device_confirm_dialog == id {
                            this.device_confirm_dialog = None;
                        }
                    });
                })
                .child(
                    v_flex()
                        .id("device-verification-confirm")
                        .test_support()
                        .gap_3()
                        .child(
                            div()
                                .id("device-verification-dialog-prepare")
                                .text_sm()
                                .child(prepare.clone())
                                .test_text(prepare),
                        )
                        .child(
                            div()
                                .id("device-verification-dialog-copy")
                                .text_sm()
                                .text_color(muted)
                                .child(copy.clone())
                                .test_text(copy),
                        )
                        .child(
                            v_flex()
                                .gap_2()
                                .pt_1()
                                .when(has_key, |actions| {
                                    let use_key = use_key.clone();
                                    actions.child(
                                        Button::new("device-verification-use-key")
                                            .primary()
                                            .w_full()
                                            .label(t("gate.useRecoveryKey"))
                                            .on_click(move |_, window, cx| {
                                                crate::ui::close_dialog(window, cx);
                                                let _ = use_key.update(cx, |this, cx| {
                                                    this.secret.update(cx, |input, cx| {
                                                        input.focus(window, cx)
                                                    });
                                                });
                                            }),
                                    )
                                })
                                .child(
                                    Button::new("try-device-verification-anyway")
                                        .outline()
                                        .w_full()
                                        .label(t("gate.tryDeviceVerificationAnyway"))
                                        .on_click(move |_, window, cx| {
                                            crate::ui::close_dialog(window, cx);
                                            let _ = proceed.update(cx, |this, cx| {
                                                let state = this.state(cx);
                                                if this.screen_now(&state) == Screen::Verify {
                                                    this.verify_with_other_device(cx);
                                                }
                                            });
                                        }),
                                )
                                .child(
                                    Button::new("device-verification-cancel")
                                        .ghost()
                                        .w_full()
                                        .label(t("action.cancel"))
                                        .on_click(|_, window, cx| {
                                            crate::ui::close_dialog(window, cx);
                                        }),
                                ),
                        ),
                )
        });
        slot.set(Some(id));
        self.device_confirm_dialog = Some(id);
    }

    /// Asks another signed-in session of this account to verify this one.
    fn verify_with_other_device(&mut self, cx: &mut Context<Self>) {
        self.attempt = Attempt::Device;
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

    /// Signs in with the key this computer keeps.
    fn use_kept_key(&mut self, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.attempt = Attempt::Key;
        self.error = None;
        self.pending = Some(
            self.store
                .read(cx)
                .bridge()
                .kept_recovery_key(KeptRecoveryKeyOperation::RecoverWithKept),
        );
        cx.notify();
    }

    fn choose_key_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let path = chosen.await.ok().and_then(Result::ok).flatten();
            if let Some(path) = path.and_then(|paths| paths.into_iter().next()) {
                this.update_in(cx, |this, window, cx| {
                    this.key_file_chosen(&path, window, cx)
                })
                .ok();
            }
        })
        .detach();
    }

    /// Puts the key of a saved file in the field; the user still submits it.
    pub fn key_file_chosen(
        &mut self,
        path: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match crate::recovery_key::read_file(path) {
            Some(key) => {
                self.error = None;
                self.secret
                    .update(cx, |input, cx| input.set_value(key, window, cx));
            }
            None => self.error = Some(t("gate.keyFileUnusable")),
        }
        cx.notify();
    }

    /// Gives up on the other device and goes back to the key.
    fn use_key_instead(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.attempt = Attempt::None;
        if let SessionState::Verifying { flow_id, .. } = self.state(cx).session {
            self.store.read(cx).bridge().send(|request_id| {
                CoreCommand::Account(AccountCommand::CancelVerification {
                    request_id,
                    flow_id,
                    reason: VerificationCancelReason::User,
                })
            });
        }
        self.state_changed(window, cx);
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

    /// Back to the choice of a server; the saved session stays on disk.
    fn change_homeserver(&mut self, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.error = None;
        self.pending = Some(self.store.read(cx).bridge().send(|request_id| {
            CoreCommand::Account(AccountCommand::ChangeHomeserver { request_id })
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
            SessionState::SignedOut => sign_in::login_failure(state),
            SessionState::AwaitingVerification { gate, .. } => {
                if self.screen != Some(Screen::Verify) {
                    return None;
                }
                let failure = gate
                    .failure
                    .filter(|failure| *failure != VerificationGateFailureKind::NoProofMethod)?;
                if self.attempt == Attempt::Device {
                    return Some(t("gate.deviceFailed"));
                }
                // The user left the other device for the key: no failure of it.
                if self.attempt == Attempt::None {
                    return None;
                }
                Some(match failure {
                    VerificationGateFailureKind::Mismatch => {
                        t("gate.secureBackupFailureInvalidRecoveryKey")
                    }
                    VerificationGateFailureKind::Network => t("gate.secureBackupFailureNetwork"),
                    VerificationGateFailureKind::Timeout => t("gate.secureBackupFailureTimeout"),
                    _ => t("gate.failureSdk"),
                })
            }
            SessionState::Ready(_) => match &state.secure_backup_gate {
                SecureBackupGateState::ExistingBackupNeedsRecovery {
                    failure: Some(kind),
                } if self.screen == Some(Screen::Verify) => {
                    Some(secure_backup::failure_label(*kind))
                }
                SecureBackupGateState::BlockedFailed { failure, detail }
                | SecureBackupGateState::DegradedRetrying { failure, detail }
                    if matches!(
                        self.screen,
                        Some(Screen::BackupBlocked | Screen::Connecting)
                    ) =>
                {
                    Some(secure_backup::failure_presentation(*failure, detail.as_ref()).explanation)
                }
                _ if matches!(self.screen, Some(Screen::Setup | Screen::KeyNotKept))
                    && matches!(
                        state.e2ee_trust.key_management.secure_backup_setup,
                        SecureBackupSetupState::Failed { .. }
                    ) =>
                {
                    Some(t("gate.secureBackupCommandFailed"))
                }
                _ => None,
            },
            SessionState::Locked(_) => match state.soft_logout_reauth {
                SoftLogoutReauthState::Failed { kind, .. } => Some(uia::failure_text(kind)),
                _ => None,
            },
            _ => None,
        }
    }

    fn field(label: impl Into<SharedString>, input: &Entity<InputState>, disabled: bool) -> Div {
        Self::field_of(label, input, None, disabled)
    }

    /// A field a password manager may fill: `content` tells the system what
    /// belongs in it.
    fn field_of(
        label: impl Into<SharedString>,
        input: &Entity<InputState>,
        content: impl Into<Option<InputContentType>>,
        disabled: bool,
    ) -> Div {
        v_flex()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(label.into()),
            )
            .child(
                Input::new(input)
                    .disabled(disabled)
                    .when_some(content.into(), |input, content| input.content_type(content)),
            )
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
    let title = title.into();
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
                        .child(title.clone())
                        .test_text(title),
                )
                .when(!subtitle.is_empty(), |column| {
                    column.child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(subtitle.clone())
                            .test_text(subtitle),
                    )
                }),
        )
        .when_some(error, |column, message| {
            column.child(
                div()
                    .id("session-problem")
                    .test_support()
                    .test_text(message.clone())
                    .child(Alert::error("session-error", message)),
            )
        })
}

fn duplicate_one_time_key_alert(cx: &App) -> impl IntoElement {
    let title = t("gate.duplicateOneTimeKeyTitle");
    let copy = t("gate.duplicateOneTimeKeyCopy");
    let warning = cx.theme().warning;
    h_flex()
        .id("duplicate-one-time-key")
        .role(Role::Alert)
        .test_support()
        .w_full()
        .items_start()
        .gap_3()
        .px_4()
        .py(px(10.))
        .rounded(cx.theme().radius)
        .border_1()
        .border_color(warning.opacity(0.3))
        .bg(warning.opacity(0.06))
        .text_color(warning)
        .text_sm()
        .child(
            div()
                .mt(px(3.))
                .flex_none()
                .child(Icon::new(IconName::TriangleAlert)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .id("duplicate-one-time-key-title")
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.clone())
                        .test_text(title),
                )
                .child(
                    div()
                        .id("duplicate-one-time-key-copy")
                        .child(copy.clone())
                        .test_text(copy),
                ),
        )
}

impl Render for SessionView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state(cx);
        let screen = self.screen_now(&state);
        let busy = self.busy(&state);
        let error = self.error.clone().or_else(|| self.state_error(&state));
        let muted = cx.theme().muted_foreground;
        let show_duplicate_otk = state.e2ee_trust.key_upload
            == KeyUploadHealth::DuplicateOneTimeKey
            && matches!(
                state.session,
                SessionState::AwaitingVerification { .. }
                    | SessionState::Verifying {
                        method: VerificationMethod::ExistingDeviceSas,
                        ..
                    }
            );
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
        let other_device = |has_key: bool, cx: &mut Context<Self>| {
            Button::new("verify-other-device")
                .outline()
                .w_full()
                .label(t("gate.otherDevice"))
                .disabled(busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.confirm_verify_with_other_device(has_key, window, cx)
                }))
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
                if matches!(state.session, SessionState::Ready(_))
                    && let Some(copy) = secure_backup::gate_status_copy(&state.secure_backup_gate)
                {
                    let action = copy.failure.and_then(|failure| failure.action);
                    card.child(head(copy.heading, copy.detail.unwrap_or_default()))
                        .when_some(action, |card, text| {
                            card.child(
                                div()
                                    .id("secure-backup-action")
                                    .test_support()
                                    .text_sm()
                                    .text_color(muted)
                                    .child(text.clone())
                                    .test_text(text),
                            )
                        })
                        .when(copy.spinning, |card| {
                            card.child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(Spinner::new().small()),
                            )
                        })
                        .when(
                            matches!(state.secure_backup_gate, SecureBackupGateState::Inactive),
                            |card| card.child(self.sign_out_button(cx)),
                        )
                } else {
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
            }
            Screen::Compare => {
                let emojis = match &state.session {
                    SessionState::Verifying { sas_emojis, .. } => sas_emojis.clone(),
                    _ => Vec::new(),
                };
                let muted_color = cx.theme().muted_foreground;
                card.child(head(t("gate.title"), t("people.security.verifyCompare")))
                    .when(show_duplicate_otk, |card| {
                        card.child(duplicate_one_time_key_alert(cx))
                    })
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
                .when(show_duplicate_otk, |card| {
                    card.child(duplicate_one_time_key_alert(cx))
                })
                .when(
                    !self.started_over
                        && state.secure_backup_gate
                            == SecureBackupGateState::ExplicitlyDisabledRequiresSetup,
                    |card| {
                        card.child(crate::ui::muted(
                            t("gate.secureBackupExplicitDisabledCopy"),
                            cx,
                        ))
                    },
                )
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
                .when(
                    matches!(state.session, SessionState::Ready(_))
                        && state.secure_backup_gate == SecureBackupGateState::SetupRequired,
                    |card| {
                        let copy = t("gate.migrateOfferCopy");
                        card.child(
                            v_flex()
                                .id("migrate-offer")
                                .test_support()
                                .gap_2()
                                .pt_3()
                                .border_t_1()
                                .border_color(cx.theme().border)
                                .child(
                                    crate::ui::muted(copy.clone(), cx)
                                        .id("migrate-offer-copy")
                                        .test_text(copy),
                                )
                                .child(
                                    Button::new("migrate-from-element")
                                        .outline()
                                        .w_full()
                                        .label(t("gate.migrateOffer"))
                                        .disabled(busy)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            crate::settings::migration::open(
                                                this.store.clone(),
                                                window,
                                                cx,
                                            );
                                        })),
                                ),
                        )
                    },
                )
                .child(self.sign_out_button(cx)),
            Screen::Reveal => card
                .child(head(
                    t("gate.secureBackupRecoveryKeyTitle"),
                    // The key's own view says what it is for.
                    SharedString::default(),
                ))
                .child(self.recovery_key.clone()),
            Screen::Verify => {
                let methods = match &state.session {
                    SessionState::AwaitingVerification { gate, .. } => Some(&gate.methods),
                    _ => None,
                };
                // Nothing can be entered for an account that never had a key.
                let has_key = methods.is_none_or(|methods| !methods.is_empty());
                let has_recovery_key = methods.is_some_and(|methods| {
                    methods.contains(&VerificationMethodCapability::RecoveryKey)
                        || methods.contains(&VerificationMethodCapability::SecurityPhrase)
                });
                let has_device = methods.is_some_and(|methods| {
                    methods.contains(&VerificationMethodCapability::ExistingDeviceSas)
                });
                let kept =
                    state.e2ee_trust.key_management.kept_recovery_key == KeptRecoveryKeyState::Kept;
                let no_key = self.no_key_button(cx).disabled(busy);
                card.child(head(
                    t("gate.enterKeyTitle"),
                    t(if has_key {
                        "gate.enterKeyCopy"
                    } else {
                        "gate.noKeyOnAccount"
                    }),
                ))
                .when(show_duplicate_otk, |card| {
                    card.child(duplicate_one_time_key_alert(cx))
                })
                .when(has_key && kept, |card| {
                    card.child(
                        Button::new("use-kept-key")
                            .primary()
                            .w_full()
                            .label(t("gate.useKeptKey"))
                            .loading(busy)
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.use_kept_key(cx))),
                    )
                })
                .when(has_key, |card| {
                    card.child(Self::field_of(
                        t("auth.recoverySecret"),
                        &self.secret,
                        InputContentType::Password,
                        busy,
                    ))
                    .child(
                        Button::new("open-key-file")
                            .link()
                            .small()
                            .label(t("gate.openKeyFile"))
                            .disabled(busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.choose_key_file(window, cx)),
                            ),
                    )
                    .child(crate::recovery_key::keep_here(
                        self.keep_key,
                        cx.listener(|this, keep: &bool, _, cx| {
                            this.keep_key = *keep;
                            cx.notify();
                        }),
                        cx,
                    ))
                    .child(self.button(
                        "recover",
                        t("gate.startOverConfirm"),
                        busy,
                        cx,
                    ))
                })
                .child(if has_key {
                    no_key.outline()
                } else {
                    no_key.primary()
                })
                .when(has_device, |card| {
                    card.child(other_device(has_recovery_key, cx))
                })
                .child(self.sign_out_button(cx))
            }
            Screen::OtherDevice => {
                let instead = Button::new("use-key")
                    .w_full()
                    .label(t("gate.useRecoveryKey"))
                    .on_click(cx.listener(|this, _, window, cx| this.use_key_instead(window, cx)));
                card.child(head(
                    t("gate.deviceWaitTitle"),
                    t("gate.deviceVerificationWaiting"),
                ))
                .when(show_duplicate_otk, |card| {
                    card.child(duplicate_one_time_key_alert(cx))
                })
                .child(Spinner::new().small())
                .child(if self.device_is_slow {
                    instead.primary()
                } else {
                    instead.outline()
                })
            }
            Screen::Mismatch => card
                .child(head(
                    t("gate.deviceMismatchTitle"),
                    t("gate.deviceMismatchCopy"),
                ))
                .when(show_duplicate_otk, |card| {
                    card.child(duplicate_one_time_key_alert(cx))
                })
                .child(
                    Button::new("use-key")
                        .primary()
                        .w_full()
                        .label(t("gate.useRecoveryKey"))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.use_key_instead(window, cx)),
                        ),
                )
                .child(
                    Button::new("verify-other-device")
                        .outline()
                        .w_full()
                        .label(t("gate.deviceRetry"))
                        .on_click(cx.listener(|this, _, _, cx| this.verify_with_other_device(cx))),
                )
                .child(self.sign_out_button(cx)),
            Screen::LostKey(step) => {
                self.lost_key_card(step, card, &state, error.clone(), show_duplicate_otk, cx)
            }
            Screen::ApproveWithPassword => {
                self.approval_card(false, card, error.clone(), show_duplicate_otk, cx)
            }
            Screen::ApproveInBrowser => {
                self.approval_card(true, card, error.clone(), show_duplicate_otk, cx)
            }
            Screen::Working => card
                .child(head(t("gate.startOverWorking"), SharedString::default()))
                .when(show_duplicate_otk, |card| {
                    card.child(duplicate_one_time_key_alert(cx))
                })
                .child(Spinner::new().small()),
            Screen::KeyNotKept => card
                .child(head(
                    t("gate.newKeyTitle"),
                    t("gate.secureBackupRecoveryKeyLost"),
                ))
                .child(self.button("bootstrap", t("gate.createRecoveryKey"), busy, cx))
                .child(self.sign_out_button(cx)),
            Screen::BackupBlocked => {
                let action = match &state.secure_backup_gate {
                    SecureBackupGateState::BlockedFailed { failure, detail } => {
                        secure_backup::failure_presentation(*failure, detail.as_ref()).action
                    }
                    _ => None,
                };
                card.child(head(
                    t("gate.secureBackupTitle"),
                    t("gate.secureBackupRuntimeBlocked"),
                ))
                .when_some(action, |card, text| {
                    card.child(
                        div()
                            .id("secure-backup-action")
                            .test_support()
                            .text_sm()
                            .text_color(muted)
                            .child(text.clone())
                            .test_text(text),
                    )
                })
                .child(self.button("retry", t("gate.secureBackupRetry"), busy, cx))
                .child(self.sign_out_button(cx))
            }
            Screen::Locked => {
                let soft = matches!(
                    state.session_lock_reason,
                    Some(SessionLockReason::UnknownToken { soft_logout: true })
                );
                let account = match &state.session {
                    SessionState::Locked(info) => Some(info.user_id.clone()),
                    _ => None,
                };
                let summary = account.map(|user_id| {
                    let label = t("settings.matrixAccount");
                    v_flex()
                        .id("locked-account")
                        .test_support()
                        .text_sm()
                        .child(
                            div()
                                .id("locked-account-label")
                                .text_xs()
                                .text_color(muted)
                                .child(label.clone())
                                .test_text(label),
                        )
                        .child(
                            div()
                                .id("locked-account-user")
                                .min_w_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(user_id.clone())
                                .test_text(user_id),
                        )
                });
                if soft {
                    card.child(head(t("auth.sessionLocked"), t("gate.locked")))
                        .children(summary)
                        .child(Self::field_of(
                            t("auth.password"),
                            &self.reauth,
                            InputContentType::Password,
                            busy,
                        ))
                        .child(self.button("reauth", t("auth.signIn"), busy, cx))
                        .children(self.browser_part(&state, busy, cx))
                        .child(self.sign_out_button(cx))
                } else {
                    card.child(head(t("gate.sessionExpired"), t("gate.sessionExpiredCopy")))
                        .children(summary)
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
                let server = match &state.session {
                    SessionState::CapabilityBlocked { info, .. } => Some(info.homeserver.clone()),
                    _ => None,
                };
                let muted = cx.theme().muted_foreground;
                card.child(head(t("slidingSync.blockedTitle"), detail))
                    .children(server.map(|server| {
                        v_flex()
                            .debug_selector(|| "blocked-server".to_owned())
                            .text_sm()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(t("settings.homeserver")),
                            )
                            .child(div().min_w_0().child(server))
                    }))
                    .child(self.button("retry", t("gate.retry"), busy, cx))
                    .child(
                        Button::new("change-homeserver")
                            .debug_selector(|| "change-homeserver".to_owned())
                            .outline()
                            .w_full()
                            .label(t("slidingSync.changeHomeserver"))
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.change_homeserver(cx))),
                    )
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
        let offered = matches!(screen, Screen::Verify | Screen::Mismatch);
        if let Some(part) = self.cleanup_part(&state, offered, cx) {
            card = card.child(part);
        }
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                div()
                    .size_full()
                    .overflow_y_scrollbar()
                    .id("session-scroll")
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

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    const GATE_AREA2_IDS: [&str; 9] = [
        "gate.deviceVerificationDialogTitle",
        "gate.deviceVerificationDialogPrepare",
        "gate.deviceVerificationDialogCopy",
        "gate.tryDeviceVerificationAnyway",
        "gate.duplicateOneTimeKeyTitle",
        "gate.duplicateOneTimeKeyCopy",
        "gate.migrateOffer",
        "gate.migrateOfferCopy",
        "settings.matrixAccount",
    ];

    #[test]
    fn gate_warning_and_locked_summary_texts_are_in_every_catalogue() {
        for id in GATE_AREA2_IDS {
            crate::i18n::assert_in_every_catalogue(id);
        }
    }
}
