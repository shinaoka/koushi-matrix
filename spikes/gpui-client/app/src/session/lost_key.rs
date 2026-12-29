//! Signing in without the recovery key. The user is asked what they still
//! have before anything is given up, and ends with a new key made here. Also
//! the screens a signed-in account sees while it owes a recovery key.

use super::*;
use crate::i18n::tf;
use koushi_gpui_bridge::{
    migration::{ElementDesktopError, MigrationError, Staged},
    state::{
        IdentityResetAuthType, IdentityResetState, RoomKeyImportState, SecureBackupGateState,
        SecureBackupSetupIntent, TrustOperationFailureKind,
    },
};

/// How long a finished reset may take to show on this device.
const SETTLE: Duration = Duration::from_secs(20);

/// The questions on the way to a new key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum LostKey {
    /// Element is on this computer and may hold the keys to past messages.
    Element,
    /// Its keys are on their way.
    TakingKeys,
    /// Is there anything to keep?
    Question,
    /// Another app could make a new key without losing anything.
    OtherApp,
    /// What starting over means.
    Confirm,
}

/// Element Desktop on this computer, as a source of keys.
#[derive(Default)]
pub(super) struct ElementKeys {
    look: Option<Task<()>>,
    found: bool,
    /// The import Core is working on.
    importing: Option<u64>,
    /// How many keys Element handed over and Core stored.
    taken: Option<u64>,
}

/// A reset this screen asked for.
pub(super) struct Reset {
    /// The request that started it; Core correlates the approval with it.
    flow_id: u64,
    /// Core has taken it up.
    seen: bool,
    /// The approval was handed in, so the wait is the server's or the user's.
    submitted: bool,
    /// Waits for this device to become trusted after the reset.
    settling: Option<Task<()>>,
}

fn failure_text(kind: TrustOperationFailureKind) -> Option<SharedString> {
    Some(t(match kind {
        TrustOperationFailureKind::Cancelled => return None,
        TrustOperationFailureKind::Forbidden => "gate.startOverRefused",
        TrustOperationFailureKind::Timeout => "gate.startOverTimedOut",
        _ => "gate.startOverFailed",
    }))
}

impl SessionView {
    /// Looks for Element once, when a key is asked for.
    pub(super) fn look_for_element(&mut self, cx: &mut Context<Self>) {
        if self.element.look.is_some() {
            return;
        }
        // A driven window never looks for other apps, but shows the screen.
        #[cfg(feature = "driver")]
        if std::env::var_os("KOUSHI_GPUI_ELEMENT").is_some() {
            self.element_found();
        }
        let found = self.store.read(cx).bridge().element_desktop_found();
        self.element.look = Some(cx.spawn(async move |this, cx| {
            if found.await == Ok(true) {
                this.update(cx, |this, _| this.element_found()).ok();
            }
        }));
    }

    /// Element can be asked for its keys.
    pub fn element_found(&mut self) {
        self.element.found = true;
    }

    fn take_element_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = self.store.read(cx).bridge().import_element_desktop();
        self.waiting_for_element(window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = result.await.unwrap_or(Err(MigrationError::Rejected));
            this.update_in(cx, |this, window, cx| {
                this.element_answered(result, window, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Element is being asked for its keys.
    pub fn waiting_for_element(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to(Some(LostKey::TakingKeys), window, cx);
    }

    /// Element is done; its keys are now Core's to store.
    pub fn element_answered(
        &mut self,
        result: Result<Staged, MigrationError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lost_key != Some(LostKey::TakingKeys) {
            return;
        }
        match result {
            Ok(staged) => {
                self.element.importing = Some(staged.request.sequence);
                self.state_changed(window, cx);
            }
            Err(error) => {
                let text = match error {
                    MigrationError::Source(ElementDesktopError::AccountMismatch) => {
                        "gate.elementOtherAccount"
                    }
                    _ => "settings.migrateElementFailed",
                };
                self.element_failed(text, window, cx);
            }
        }
    }

    fn element_failed(&mut self, text: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.element.importing = None;
        self.go_to(Some(LostKey::Element), window, cx);
        self.error = Some(t(text));
    }

    /// Follows the import in Core's state. Returns what to say if it failed.
    pub(super) fn follow_import(&mut self, state: &AppState) -> Option<SharedString> {
        let import = self.element.importing?;
        match state.e2ee_trust.key_management.room_key_import {
            RoomKeyImportState::Imported {
                request_id,
                total_count,
                ..
            } if request_id == import => {
                self.element.importing = None;
                self.element.taken = Some(total_count);
                self.lost_key = Some(LostKey::Confirm);
                None
            }
            RoomKeyImportState::Failed { request_id, .. } if request_id == import => {
                self.element.importing = None;
                self.lost_key = Some(LostKey::Element);
                Some(t("gate.elementNotStored"))
            }
            _ => None,
        }
    }

    /// Whether these screens stand in for the rooms of a signed-in account.
    pub fn covers(&self, state: &AppState) -> bool {
        !state.conversation_access().readable || self.reset.is_some()
    }

    /// The screen of the reset, if one is under way.
    pub(super) fn reset_screen(&self, state: &AppState) -> Option<Screen> {
        let reset = self.reset.as_ref()?;
        Some(match state.e2ee_trust.identity_reset {
            IdentityResetState::AwaitingAuth {
                auth_type: IdentityResetAuthType::OAuth,
                ..
            } => Screen::ApproveInBrowser,
            IdentityResetState::AwaitingAuth { .. } if !reset.submitted => {
                Screen::ApproveWithPassword
            }
            IdentityResetState::Resetting { .. } if reset.submitted && self.page.is_some() => {
                Screen::ApproveInBrowser
            }
            _ => Screen::Working,
        })
    }

    /// Follows the reset in Core's state. Returns what to tell the user when
    /// it ended without a new identity.
    pub(super) fn follow_reset(
        &mut self,
        state: &AppState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<SharedString> {
        let reset = self.reset.as_mut()?;
        let flow = reset.flow_id;
        match &state.e2ee_trust.identity_reset {
            IdentityResetState::Resetting { request_id } if *request_id == flow => {
                reset.seen = true;
            }
            IdentityResetState::AwaitingAuth {
                request_id,
                auth_type,
                approval_url,
            } if *request_id == flow => {
                reset.seen = true;
                if *auth_type == IdentityResetAuthType::OAuth {
                    self.page = Some(approval_url.clone().map(Into::into));
                } else if !reset.submitted && !Self::value(&self.password, cx).is_empty() {
                    // The password that just signed in answers this as well.
                    self.approve(cx);
                }
            }
            IdentityResetState::Failed { request_id, kind } if *request_id == flow => {
                self.end_reset(Some(LostKey::Confirm));
                self.password
                    .update(cx, |input, cx| input.set_value("", window, cx));
                return failure_text(*kind);
            }
            IdentityResetState::Idle if reset.seen => {
                if matches!(state.session, SessionState::Ready(_)) {
                    if state.secure_backup_gate != SecureBackupGateState::Checking {
                        self.end_reset(None);
                        self.started_over = true;
                    }
                } else if reset.settling.is_none() {
                    reset.settling = Some(cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(SETTLE).await;
                        this.update_in(cx, |this, window, cx| {
                            this.end_reset(Some(LostKey::Confirm));
                            this.state_changed(window, cx);
                            this.error = Some(t("gate.startOverNotTrusted"));
                        })
                        .ok();
                    }));
                }
            }
            _ => {}
        }
        None
    }

    fn end_reset(&mut self, step: Option<LostKey>) {
        self.reset = None;
        self.page = None;
        self.lost_key = step;
    }

    pub(super) fn go_to(
        &mut self,
        step: Option<LostKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.lost_key = step;
        self.state_changed(window, cx);
    }

    pub(super) fn start_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = self.store.read(cx).bridge().reset_identity();
        self.reset_request = Some(request);
        self.reset = Some(Reset {
            flow_id: request.sequence,
            seen: false,
            submitted: false,
            settling: None,
        });
        self.state_changed(window, cx);
    }

    /// Core refused to start the reset at all.
    pub(super) fn reset_refused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_reset(Some(LostKey::Confirm));
        self.state_changed(window, cx);
        self.error = Some(t("gate.startOverFailed"));
    }

    /// Hands in the approval: the password, or word that the browser is open.
    pub(super) fn approve(&mut self, cx: &mut Context<Self>) {
        let browser = self.page.is_some();
        let password = Self::value(&self.password, cx);
        let Some(reset) = self.reset.as_mut().filter(|reset| !reset.submitted) else {
            return;
        };
        if !browser && password.is_empty() {
            return;
        }
        reset.submitted = true;
        self.store
            .read(cx)
            .bridge()
            .approve_identity_reset(reset.flow_id, (!browser).then_some(password));
        cx.notify();
    }

    fn cancel_reset(&mut self, cx: &mut Context<Self>) {
        if let Some(reset) = &self.reset {
            self.store
                .read(cx)
                .bridge()
                .cancel_identity_reset(reset.flow_id);
        }
    }

    fn step_button(
        &self,
        id: &'static str,
        label: &'static str,
        to: Option<LostKey>,
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new(id)
            .w_full()
            .label(t(label))
            .on_click(cx.listener(move |this, _, window, cx| this.go_to(to, window, cx)))
    }

    /// The way in for someone who has no key.
    pub(super) fn no_key_button(&self, cx: &mut Context<Self>) -> Button {
        // With Element at hand its keys are taken first, so there is nothing
        // to decide about past messages.
        let first = if self.element.found {
            LostKey::Element
        } else {
            LostKey::Question
        };
        self.step_button("no-key", "gate.noKeyButton", Some(first), cx)
    }

    pub(super) fn lost_key_card(
        &self,
        step: LostKey,
        card: Div,
        state: &AppState,
        error: Option<SharedString>,
        show_duplicate_otk: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let head = |card: Div, title, copy| {
            card.child(heading(title, copy, error.clone(), muted))
                .when(show_duplicate_otk, |card| {
                    card.child(duplicate_one_time_key_alert(cx))
                })
        };
        // Back to where the questions began.
        let start = if self.element.found {
            Some(LostKey::Element)
        } else {
            None
        };
        match step {
            LostKey::Element => head(card, t("gate.elementTitle"), t("gate.elementCopy"))
                .child(
                    Button::new("take-element-keys")
                        .primary()
                        .w_full()
                        .label(t("gate.elementTake"))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.take_element_keys(window, cx)),
                        ),
                )
                .child(
                    self.step_button(
                        "skip-element",
                        "gate.elementSkip",
                        Some(LostKey::Question),
                        cx,
                    )
                    .outline(),
                )
                .child(
                    self.step_button("lost-key-back", "action.back", None, cx)
                        .ghost(),
                ),
            LostKey::TakingKeys => head(card, t("gate.elementTaking"), t("gate.elementTakingCopy"))
                .child(Spinner::new().small()),
            LostKey::Question => head(card, t("gate.keepQuestion"), SharedString::default())
                .child(
                    self.step_button(
                        "nothing-to-keep",
                        "gate.keepNothing",
                        Some(LostKey::Confirm),
                        cx,
                    )
                    .primary(),
                )
                .child(
                    self.step_button(
                        "keep-messages",
                        "gate.keepMessages",
                        Some(LostKey::OtherApp),
                        cx,
                    )
                    .outline(),
                )
                .child(
                    self.step_button("lost-key-back", "action.back", start, cx)
                        .ghost(),
                ),
            LostKey::OtherApp => head(card, t("gate.otherAppQuestion"), t("gate.otherAppCopy"))
                .child(
                    self.step_button("have-new-key", "gate.otherAppHaveKey", None, cx)
                        .primary(),
                )
                .child(
                    self.step_button(
                        "no-other-app",
                        "gate.otherAppNone",
                        Some(LostKey::Confirm),
                        cx,
                    )
                    .outline(),
                )
                .child(
                    self.step_button("lost-key-back", "action.back", Some(LostKey::Question), cx)
                        .ghost(),
                ),
            LostKey::Confirm => {
                let held = match &state.session {
                    SessionState::AwaitingVerification { gate, .. } => gate.backed_up_keys,
                    _ => None,
                };
                let taken = self.element.taken;
                // Counts do not tell which keys they are, so the loss is
                // named even when Element handed over as many.
                let safe = held == Some(0)
                    || matches!((held, taken), (Some(held), Some(taken)) if taken >= held);
                let warning = match held {
                    Some(0) => None,
                    Some(count) if taken.is_some() => Some(tf(
                        "gate.startOverKeysAfterElement",
                        &[("count", &count.to_string())],
                    )),
                    Some(count) => Some(tf("gate.startOverKeys", &[("count", &count.to_string())])),
                    None => Some(t("gate.startOverKeysUnknown")),
                };
                let start = Button::new("start-over")
                    .w_full()
                    .label(t(if !safe && held.is_some() {
                        "gate.startOverAnyway"
                    } else {
                        "gate.startOver"
                    }))
                    .on_click(cx.listener(|this, _, window, cx| this.start_over(window, cx)));
                let start = if !safe {
                    start.danger()
                } else {
                    start.primary()
                };
                head(card, t("gate.startOverTitle"), t("gate.startOverCopy"))
                    .when_some(taken, |card, count| {
                        card.child(
                            div()
                                .id("element-keys-taken")
                                .test_support()
                                .text_sm()
                                .child(tf("gate.elementTaken", &[("count", &count.to_string())])),
                        )
                    })
                    .when_some(warning, |card, text| {
                        card.child(
                            div()
                                .id("keys-at-stake")
                                .test_support()
                                .child(Alert::warning("keys-at-stake-text", text)),
                        )
                    })
                    .child(start)
                    .child(
                        self.step_button(
                            "lost-key-back",
                            "action.back",
                            Some(LostKey::Question),
                            cx,
                        )
                        .ghost(),
                    )
            }
        }
    }

    pub(super) fn approval_card(
        &self,
        in_browser: bool,
        card: Div,
        error: Option<SharedString>,
        show_duplicate_otk: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let head = |card: Div, title, copy| {
            card.child(heading(title, copy, error.clone(), muted))
                .when(show_duplicate_otk, |card| {
                    card.child(duplicate_one_time_key_alert(cx))
                })
        };
        let cancel = Button::new("cancel-start-over")
            .ghost()
            .w_full()
            .label(t("action.cancel"))
            .on_click(cx.listener(|this, _, _, cx| this.cancel_reset(cx)));
        if !in_browser {
            return head(card, t("gate.startOverTitle"), t("gate.startOverPassword"))
                .child(Self::field_of(
                    t("auth.password"),
                    &self.password,
                    InputContentType::Password,
                    false,
                ))
                .child(
                    Button::new("approve")
                        .primary()
                        .w_full()
                        .label(t("gate.startOverConfirm"))
                        .disabled(Self::value(&self.password, cx).is_empty())
                        .on_click(cx.listener(|this, _, _, cx| this.approve(cx))),
                )
                .child(cancel);
        }
        let page = self.page.clone().flatten();
        let waiting = self.reset.as_ref().is_some_and(|reset| reset.submitted);
        let copy = t(if page.is_some() {
            "gate.startOverBrowserCopy"
        } else {
            "gate.startOverNoPage"
        });
        let open = Button::new("approve")
            .w_full()
            .label(t(if page.is_some() {
                "gate.startOverOpenPage"
            } else {
                "gate.startOverConfirm"
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(page) = &page {
                    cx.open_url(page);
                }
                this.approve(cx);
            }));
        head(card, t("gate.startOverBrowserTitle"), copy)
            // It can be opened again when the first one was closed.
            .child(if waiting {
                open.outline()
            } else {
                open.primary()
            })
            .when(waiting, |card| {
                card.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .text_sm()
                        .text_color(muted)
                        .child(Spinner::new().small())
                        .child(t("gate.startOverWaiting")),
                )
            })
            .child(cancel)
    }

    /// Makes the backup and key the signed-in account owes.
    pub(super) fn create_owed_key(&self, state: &AppState, cx: &App) -> Option<RequestId> {
        let intent = match state.secure_backup_gate {
            SecureBackupGateState::SetupRequired => SecureBackupSetupIntent::InitialSetup,
            SecureBackupGateState::ExplicitlyDisabledRequiresSetup => {
                SecureBackupSetupIntent::Reenable { confirmed: true }
            }
            SecureBackupGateState::RecoveryKeyDeliveryRequired => {
                SecureBackupSetupIntent::ResetRecoveryKey { confirmed: true }
            }
            _ => return None,
        };
        let passphrase = Some(Self::value(&self.passphrase, cx)).filter(|text| !text.is_empty());
        Some(
            self.store
                .read(cx)
                .bridge()
                .create_recovery_key(intent, passphrase),
        )
    }
}

/// The screen of a signed-in account whose backup is not usable yet.
pub(super) fn backup_screen(state: &AppState) -> Screen {
    if crate::recovery_key::revealed(state).is_some() {
        return Screen::Reveal;
    }
    match &state.secure_backup_gate {
        SecureBackupGateState::SetupRequired
        | SecureBackupGateState::ExplicitlyDisabledRequiresSetup => Screen::Setup,
        SecureBackupGateState::RecoveryKeyDeliveryRequired => Screen::KeyNotKept,
        SecureBackupGateState::ExistingBackupNeedsRecovery { .. }
        | SecureBackupGateState::SecureStorageIncomplete => Screen::Verify,
        SecureBackupGateState::BlockedFailed { .. } => Screen::BackupBlocked,
        _ => Screen::Connecting,
    }
}
