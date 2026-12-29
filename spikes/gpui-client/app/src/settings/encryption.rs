//! Encryption: trust status, secure backup and the recovery key, identity
//! reset, room key files and local data. Core decides what is allowed; this
//! page shows its state, asks for the secrets it needs, and forgets them.
//! Secrets are read from their fields at the moment of use and the fields are
//! emptied; a recovery key is only ever drawn from Core's state.

use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::InputState,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::{
        AccountCommand, CoreCommand, SecureBackupPassphraseChangeRequest, SecureBackupSetupRequest,
        command::KeptRecoveryKeyOperation,
    },
    state::{
        AuthSecret, CrossSigningStatus, CurrentSessionBackupState, CurrentSessionStatusState,
        IdentityResetAuthRequest, IdentityResetAuthType, IdentityResetState, KeptRecoveryKeyState,
        KeyBackupStatus, LocalEncryptionState, RecoveryKeyDeliveryState, RoomKeyExportState,
        SecureBackupGateState, SecureBackupPassphraseChangeState, SecureBackupSetupIntent,
        SecureBackupSetupState, SessionState, TrustOperationFailureKind,
    },
};

use super::ui;
use crate::{
    i18n::{t, tf},
    recovery_key::{KeySaved, RecoveryKeyView, revealed},
    store::Store,
};

pub(super) fn failure_reason(kind: TrustOperationFailureKind) -> SharedString {
    t(match kind {
        TrustOperationFailureKind::Cancelled => "trust.failureCancelled",
        TrustOperationFailureKind::Mismatch => "trust.failureMismatch",
        TrustOperationFailureKind::InvalidPassphrase => "trust.failureInvalidPassphrase",
        TrustOperationFailureKind::Network => "trust.failureNetwork",
        TrustOperationFailureKind::Forbidden => "trust.failureForbidden",
        TrustOperationFailureKind::Timeout => "trust.failureTimeout",
        TrustOperationFailureKind::Sdk => "trust.failureSdk",
    })
}

fn failed(kind: TrustOperationFailureKind) -> SharedString {
    tf(
        "trust.statusFailedReason",
        &[("reason", &failure_reason(kind))],
    )
}

fn cross_signing_text(status: &CrossSigningStatus) -> SharedString {
    match status {
        CrossSigningStatus::Unknown => t("trust.statusUnknown"),
        CrossSigningStatus::Missing => t("trust.statusMissing"),
        CrossSigningStatus::Bootstrapping { .. } => t("trust.statusBootstrapping"),
        CrossSigningStatus::Trusted => t("trust.statusTrusted"),
        CrossSigningStatus::NotTrusted => t("trust.statusNotTrusted"),
        CrossSigningStatus::Failed { kind, .. } => failed(*kind),
    }
}

fn key_backup_text(status: &KeyBackupStatus) -> SharedString {
    match status {
        KeyBackupStatus::Unknown => t("trust.statusUnknown"),
        KeyBackupStatus::Disabled => t("trust.statusDisabled"),
        KeyBackupStatus::Enabling { .. } => t("trust.statusEnabling"),
        KeyBackupStatus::Enabled { .. } => t("trust.statusEnabled"),
        KeyBackupStatus::Restoring {
            restored_rooms,
            total_rooms,
            ..
        } => match total_rooms {
            Some(total) => tf(
                "trust.statusRestoringBackup",
                &[
                    ("restored", &restored_rooms.to_string()),
                    ("total", &total.to_string()),
                ],
            ),
            None => tf(
                "trust.statusRestoringBackupOpen",
                &[("restored", &restored_rooms.to_string())],
            ),
        },
        KeyBackupStatus::Failed { kind, .. } => failed(*kind),
    }
}

/// Core only moves `trust.cross_signing` and `trust.key_backup` when the user
/// acts, so after a restart they read "unknown". The session status reading
/// (taken when the page opens) is what the shipped client shows; an operation
/// in flight or a failure of the user's own action still wins.
fn cross_signing_shown(
    trust: &koushi_gpui_bridge::state::E2eeTrustState,
    session: &CurrentSessionStatusState,
) -> SharedString {
    match (session, &trust.cross_signing) {
        (
            CurrentSessionStatusState::Ready { details, .. },
            CrossSigningStatus::Unknown
            | CrossSigningStatus::Missing
            | CrossSigningStatus::NotTrusted
            | CrossSigningStatus::Trusted,
        ) => t(if details.is_cross_signed_by_owner {
            "sessionStatus.crossSigned"
        } else {
            "sessionStatus.notCrossSigned"
        }),
        (_, other) => cross_signing_text(other),
    }
}

fn key_backup_shown(
    trust: &koushi_gpui_bridge::state::E2eeTrustState,
    session: &CurrentSessionStatusState,
    gate: &SecureBackupGateState,
    signed_in: bool,
) -> SharedString {
    if super::sessions::gate_marks_backup_not_ready(signed_in, gate) {
        return t("sessionStatus.backupNotReady");
    }
    match (session, &trust.key_backup) {
        (
            CurrentSessionStatusState::Ready { details, .. },
            KeyBackupStatus::Unknown | KeyBackupStatus::Disabled | KeyBackupStatus::Enabled { .. },
        ) => t(match details.key_backup {
            CurrentSessionBackupState::Ready => "sessionStatus.backupReady",
            CurrentSessionBackupState::Disabled => "sessionStatus.backupDisabled",
            CurrentSessionBackupState::Unknown => "sessionStatus.unknown",
        }),
        (_, other) => key_backup_text(other),
    }
}

fn secure_backup_setup_text(setup: &SecureBackupSetupState) -> SharedString {
    match setup {
        SecureBackupSetupState::Idle => t("settings.secureBackupIdle"),
        SecureBackupSetupState::SettingUp { .. } => t("settings.secureBackupSettingUp"),
        SecureBackupSetupState::RecoveryKeyReady { delivery, .. } => {
            t(if *delivery == RecoveryKeyDeliveryState::Written {
                "settings.recoveryKeySaved"
            } else {
                "settings.recoveryKeyReady"
            })
        }
        SecureBackupSetupState::Enabled { .. } => t("settings.secureBackupEnabled"),
        SecureBackupSetupState::Failed { kind, .. } => tf(
            "settings.secureBackupFailed",
            &[("reason", &failure_reason(*kind))],
        ),
    }
}

/// The catalogue id naming the credential store of `os`
/// (`std::env::consts::OS`).
fn credential_store_label(os: &str) -> Option<&'static str> {
    match os {
        "macos" => Some("settings.credentialStoreMacos"),
        "windows" => Some("settings.credentialStoreWindows"),
        "linux" => Some("settings.credentialStoreLinux"),
        _ => None,
    }
}

fn local_encryption_text(state: &LocalEncryptionState) -> SharedString {
    t(match state {
        LocalEncryptionState::Unknown => "settings.localEncryptionUnknown",
        LocalEncryptionState::Probing { .. } => "settings.localEncryptionChecking",
        LocalEncryptionState::Healthy => "settings.localEncryptionHealthy",
        LocalEncryptionState::Unavailable => "settings.localEncryptionUnavailable",
        LocalEncryptionState::LockedOrInaccessible => "settings.localEncryptionLocked",
        LocalEncryptionState::MissingCredential => "settings.localEncryptionMissing",
        LocalEncryptionState::ResetRequired => "settings.localEncryptionResetRequired",
        LocalEncryptionState::Resetting { .. } => "settings.localEncryptionResetting",
    })
}

pub struct EncryptionPage {
    store: Entity<Store>,
    migration: Entity<super::migration::MigrationSection>,
    export_passphrase: Entity<InputState>,
    old_secret: Entity<InputState>,
    new_passphrase: Entity<InputState>,
    setup_passphrase: Entity<InputState>,
    reset_password: Entity<InputState>,
    recovery_key: Entity<RecoveryKeyView>,
    /// Waiting for the user to choose a file for the next export.
    choosing: bool,
    _subscriptions: Vec<Subscription>,
}

impl EncryptionPage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let export_passphrase = ui::secret_input("settings.roomKeyPassphrase", window, cx);
        let migration =
            cx.new(|cx| super::migration::MigrationSection::new(store.clone(), window, cx));
        let old_secret = ui::secret_input("settings.oldSecureBackupSecret", window, cx);
        let new_passphrase = ui::secret_input("settings.newSecureBackupPassphrase", window, cx);
        let setup_passphrase = ui::secret_input("settings.secureBackupPassphrase", window, cx);
        let reset_password = ui::secret_input("trust.identityResetPassword", window, cx);
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        store
            .read(cx)
            .bridge()
            .kept_recovery_key(KeptRecoveryKeyOperation::Inspect);
        let recovery_key = cx.new(|cx| RecoveryKeyView::new(store.clone(), cx));
        let mut subscriptions = vec![observe];
        subscriptions.push(
            cx.subscribe(&recovery_key, |this, _, saved: &KeySaved, cx| {
                let reveal_request_id = saved.0;
                ui::send(&this.store, cx, t("gate.saved"), |request_id| {
                    CoreCommand::Account(AccountCommand::ConfirmSecureBackupRecoveryKeySaved {
                        request_id,
                        reveal_request_id,
                    })
                });
            }),
        );
        for input in [
            &export_passphrase,
            &old_secret,
            &new_passphrase,
            &setup_passphrase,
            &reset_password,
        ] {
            // Edits redraw so buttons enable; Enter is never a submit here
            // because every action has its own button and a confirmation.
            subscriptions.push(cx.observe(input, |_, _, cx| cx.notify()));
        }
        Self {
            store,
            export_passphrase,
            migration,
            old_secret,
            new_passphrase,
            setup_passphrase,
            reset_password,
            recovery_key,
            choosing: false,
            _subscriptions: subscriptions,
        }
    }

    fn user(&self, cx: &App) -> String {
        match &self.store.read(cx).state().session {
            SessionState::Ready(info) | SessionState::Locked(info) => info.user_id.clone(),
            _ => String::new(),
        }
    }

    fn filled(input: &Entity<InputState>, cx: &App) -> bool {
        !input.read(cx).value().is_empty()
    }

    fn setup_backup(
        &mut self,
        intent: SecureBackupSetupIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let passphrase = ui::take(&self.setup_passphrase, window, cx);
        ui::send(&self.store, cx, t("gate.secureBackupSetup"), |request_id| {
            CoreCommand::Account(AccountCommand::BootstrapSecureBackup {
                request_id,
                request: SecureBackupSetupRequest {
                    passphrase: (!passphrase.is_empty()).then(|| AuthSecret::new(passphrase)),
                    recovery_key_destination_requested: false,
                    intent,
                },
            })
        });
    }

    fn change_passphrase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let old = ui::take(&self.old_secret, window, cx);
        let new = ui::take(&self.new_passphrase, window, cx);
        ui::send(
            &self.store,
            cx,
            t("settings.changeSecureBackupPassphrase"),
            |request_id| {
                CoreCommand::Account(AccountCommand::ChangeSecureBackupPassphrase {
                    request_id,
                    request: SecureBackupPassphraseChangeRequest {
                        old_secret: AuthSecret::new(old),
                        new_passphrase: AuthSecret::new(new),
                    },
                })
            },
        );
    }

    fn reset_identity_auth(
        &mut self,
        flow_id: u64,
        auth_type: IdentityResetAuthType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let request = match auth_type {
            IdentityResetAuthType::OAuth => IdentityResetAuthRequest::OAuthApproved,
            IdentityResetAuthType::Uiaa => {
                let password = ui::take(&self.reset_password, window, cx);
                if password.is_empty() {
                    return;
                }
                IdentityResetAuthRequest::UiaaPassword {
                    password: AuthSecret::new(password),
                }
            }
            IdentityResetAuthType::Unknown => return,
        };
        ui::send(&self.store, cx, t("trust.identityReset"), |request_id| {
            CoreCommand::Account(AccountCommand::SubmitIdentityResetAuth {
                request_id,
                flow_id,
                request,
            })
        });
    }

    /// Lets the user choose where the file goes, then has Core write it.
    /// Leaving the chooser changes nothing.
    fn export_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let passphrase = ui::take(&self.export_passphrase, window, cx);
        self.choosing = true;
        cx.notify();
        let directory = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        let target = cx.prompt_for_new_path(&directory, Some("koushi-room-keys.txt"));
        cx.spawn(async move |this, cx| {
            let path = target.await.ok().and_then(Result::ok).flatten();
            this.update(cx, |this, cx| {
                this.choosing = false;
                if let Some(path) = path {
                    this.store.update(cx, |store, _| {
                        let request = store.bridge().export_room_keys(path, passphrase);
                        store.watch(request, t("settings.exportRoomKeys"));
                    });
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for EncryptionPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let trust = &state.e2ee_trust;
        let keys = &trust.key_management;
        let gate = &state.secure_backup_gate;
        let reveal = revealed(&state);
        let user = self.user(cx);
        let signed_in = !user.is_empty();

        let backup_text = secure_backup_setup_text(&keys.secure_backup_setup);
        let backup_busy = matches!(
            keys.secure_backup_setup,
            SecureBackupSetupState::SettingUp { .. }
        );
        let change_text = match &keys.passphrase_change {
            SecureBackupPassphraseChangeState::Idle => None,
            SecureBackupPassphraseChangeState::Changing { .. } => {
                Some((t("settings.passphraseChangeChanging"), false))
            }
            SecureBackupPassphraseChangeState::Changed { delivery, .. } => Some((
                t(if *delivery == RecoveryKeyDeliveryState::Written {
                    "settings.passphraseChangeRecoveryKeySaved"
                } else {
                    "settings.passphraseChangeChanged"
                }),
                false,
            )),
            SecureBackupPassphraseChangeState::Failed { kind, .. } => Some((
                tf(
                    "settings.passphraseChangeFailed",
                    &[("reason", &failure_reason(*kind))],
                ),
                true,
            )),
        };
        let changing = matches!(
            keys.passphrase_change,
            SecureBackupPassphraseChangeState::Changing { .. }
        );
        let export_text = match &keys.room_key_export {
            RoomKeyExportState::Idle => (t("settings.roomKeyExportIdle"), false),
            RoomKeyExportState::Exporting { .. } => (t("settings.roomKeyExporting"), false),
            RoomKeyExportState::Exported {
                exported_sessions: Some(n),
                ..
            } => (
                tf(
                    "settings.roomKeyExportedCount",
                    &[("count", &n.to_string())],
                ),
                false,
            ),
            RoomKeyExportState::Exported { .. } => (t("settings.roomKeyExportedUnknown"), false),
            RoomKeyExportState::Failed { kind, .. } => (
                tf(
                    "settings.roomKeyExportFailed",
                    &[("reason", &failure_reason(*kind))],
                ),
                true,
            ),
        };
        let exporting = matches!(keys.room_key_export, RoomKeyExportState::Exporting { .. });
        let restoring = matches!(
            trust.key_backup,
            KeyBackupStatus::Restoring { .. } | KeyBackupStatus::Enabling { .. }
        );

        let reset_view = match &trust.identity_reset {
            IdentityResetState::Idle => None,
            IdentityResetState::Resetting { .. } => {
                Some(crate::ui::muted(t("trust.statusResetting"), cx))
            }
            IdentityResetState::AwaitingAuth { .. } => {
                Some(crate::ui::muted(t("trust.statusAwaitingAuth"), cx))
            }
            IdentityResetState::Failed { kind, .. } => Some(crate::ui::problem(failed(*kind), cx)),
        };
        let awaiting = match &trust.identity_reset {
            IdentityResetState::AwaitingAuth {
                request_id,
                auth_type,
                approval_url,
            } => Some((*request_id, *auth_type, approval_url.clone())),
            _ => None,
        };
        let resetting = matches!(trust.identity_reset, IdentityResetState::Resetting { .. });

        let mut page = v_flex().gap_5();
        if reveal.is_some() {
            page = page.child(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("gate.secureBackupRecoveryKeyTitle")),
                    )
                    .child(self.recovery_key.clone()),
            );
        }
        page = page
            .child(
                ui::section(t("trust.encryption"), cx)
                    .gap_2()
                    .child(ui::details(
                        [
                            (t("trust.crossSigning"), cross_signing_shown(trust, &state.current_session_status)),
                            (t("trust.keyBackup"), key_backup_shown(trust, &state.current_session_status, gate, signed_in)),
                            (
                                t("trust.identityReset"),
                                match &trust.identity_reset {
                            IdentityResetState::Idle => t("trust.statusIdle"),
                            IdentityResetState::Resetting { .. } => t("trust.statusResetting"),
                            IdentityResetState::AwaitingAuth { .. } => t("trust.statusAwaitingAuth"),
                            IdentityResetState::Failed { kind, .. } => failed(*kind),
                        },
                            ),
                        ],
                        cx,
                    ))
                    .when(matches!(trust.cross_signing, CrossSigningStatus::Missing), |this| {
                        this.child(
                            h_flex().child(
                                Button::new("setup-cross-signing")
                                    .outline()
                                    .small()
                                    .label(t("trust.setupCrossSigning"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        ui::send(&this.store, cx, t("trust.crossSigning"), |request_id| {
                                            CoreCommand::Account(AccountCommand::BootstrapCrossSigning {
                                                request_id,
                                                auth: None,
                                            })
                                        });
                                    })),
                            ),
                        )
                    })
                    .when(
                        matches!(trust.key_backup, KeyBackupStatus::Disabled)
                            || (matches!(trust.key_backup, KeyBackupStatus::Unknown)
                                && matches!(
                                    &state.current_session_status,
                                    CurrentSessionStatusState::Ready { details, .. }
                                        if details.key_backup == CurrentSessionBackupState::Disabled
                                )),
                        |this| {
                        this.child(
                            h_flex().child(
                                Button::new("enable-key-backup")
                                    .outline()
                                    .small()
                                    .label(t("trust.enableKeyBackup"))
                                    .disabled(restoring)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        ui::send(&this.store, cx, t("trust.keyBackup"), |request_id| {
                                            CoreCommand::Account(AccountCommand::EnableKeyBackup {
                                                request_id,
                                                passphrase: None,
                                            })
                                        });
                                    })),
                            ),
                        )
                        },
                    )

                    .when_some(reset_view, |this, line| this.child(line))
                    .when_some(awaiting.clone(), |this, (flow_id, auth_type, approval_url)| {
                        this.when(auth_type == IdentityResetAuthType::Uiaa, |this| {
                            this.child(ui::labelled(t("trust.identityResetPassword"), &self.reset_password, false))
                        })
                        .when(auth_type == IdentityResetAuthType::Unknown, |this| {
                            let text = t("trust.identityResetAuthUnknown");
                            this.child(crate::ui::muted(text.clone(), cx).test_text(text))
                        })
                        .child(
                            h_flex()
                                .gap_2()
                                .when(auth_type != IdentityResetAuthType::Unknown, |row| {
                                    row.child(
                                        Button::new("identity-reset-continue")
                                            .primary()
                                            .small()
                                            .label(t("trust.continueIdentityReset"))
                                            .disabled(
                                                auth_type == IdentityResetAuthType::Uiaa
                                                    && !Self::filled(&self.reset_password, cx),
                                            )
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                // Approved on the server's page; Core waits for it.
                                                if let Some(page) = &approval_url {
                                                    cx.open_url(page);
                                                }
                                                this.reset_identity_auth(flow_id, auth_type, window, cx)
                                            })),
                                    )
                                })
                                .child(
                                    Button::new("identity-reset-cancel")
                                        .ghost()
                                        .small()
                                        .label(t("trust.cancelIdentityReset"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            ui::take(&this.reset_password, window, cx);
                                            ui::send(&this.store, cx, t("trust.cancelIdentityReset"), |request_id| {
                                                CoreCommand::Account(AccountCommand::CancelIdentityReset {
                                                    request_id,
                                                    flow_id,
                                                })
                                            });
                                        })),
                                ),
                        )
                    })
                    .when(awaiting.is_none(), |this| {
                        this.child(
                            h_flex().child(
                                Button::new("reset-identity")
                                    .danger()
                                    .small()
                                    .label(t("trust.resetIdentity"))
                                    .loading(resetting)
                                    .disabled(resetting)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let store = this.store.clone();
                                        let homeserver = match &store.read(cx).state().session {
                                            SessionState::Ready(info)
                                            | SessionState::Locked(info) => info.homeserver.clone(),
                                            _ => String::new(),
                                        };
                                        let title = tf("trust.resetIdentityConfirmTitle", &[("account", &user)]);
                                        let body = format!(
                                            "{}\n\n{}",
                                            tf(
                                                "settings.signOutTarget",
                                                &[("userId", &user), ("homeserver", &homeserver)],
                                            ),
                                            t("trust.resetIdentityConfirmBody"),
                                        );
                                        ui::confirm(
                                            window,
                                            cx,
                                            title,
                                            body,
                                            t("trust.resetIdentityConfirmAction"),
                                            move |_, cx| {
                                                ui::send(&store, cx, t("trust.identityReset"), |request_id| {
                                                    CoreCommand::Account(AccountCommand::ResetIdentity { request_id })
                                                });
                                            },
                                        );
                                    })),
                            ),
                        )
                    }),
            )
            .child(self.migration.clone())
            .child(
                ui::section(t("settings.security"), cx)
                    .gap_4()
            .child(
                v_flex()
                .w_full()
                .gap_2()
                .child(ui::field_name(t("settings.keyManagement"), cx))
                    .child(ui::details([(t("settings.secureBackup"), backup_text)], cx))
            )
            .child(
                v_flex()
                .w_full()
                .gap_2()
                .child(ui::field_name(t("settings.secureBackup"), cx))
                    .gap_2()
                    .when(matches!(gate, SecureBackupGateState::SetupRequired), |this| {
                        this.child(ui::labelled(t("settings.secureBackupPassphrase"), &self.setup_passphrase, backup_busy))
                            .child(
                                h_flex().child(
                                    Button::new("setup-secure-backup")
                                        .primary()
                                        .small()
                                        .label(t("settings.setupSecureBackup"))
                                        .loading(backup_busy)
                                        .disabled(backup_busy)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.setup_backup(SecureBackupSetupIntent::InitialSetup, window, cx)
                                        })),
                                ),
                            )
                    })
                    .when(matches!(gate, SecureBackupGateState::ExplicitlyDisabledRequiresSetup), |this| {
                        this.child(crate::ui::muted(t("gate.secureBackupExplicitDisabledCopy"), cx)).child(
                            h_flex().child(
                                Button::new("reenable-secure-backup")
                                    .primary()
                                    .small()
                                    .label(t("gate.secureBackupReenable"))
                                    .disabled(backup_busy)
                                    .on_click(cx.listener(|_, _, window, cx| {
                                        let page = cx.entity();
                                        ui::confirm(
                                            window,
                                            cx,
                                            t("gate.secureBackupExplicitDisabledTitle"),
                                            t("gate.secureBackupExplicitDisabledCopy"),
                                            t("gate.secureBackupReenableConfirm"),
                                            move |window, cx| {
                                                page.update(cx, |this, cx| {
                                                    this.setup_backup(
                                                        SecureBackupSetupIntent::Reenable { confirmed: true },
                                                        window,
                                                        cx,
                                                    )
                                                })
                                            },
                                        );
                                    })),
                            ),
                        )
                    })
                    .when_some(
                        (matches!(state.session, SessionState::Ready(_)) && reveal.is_none())
                            .then(|| crate::session::secure_backup::gate_status_copy(gate))
                            .flatten(),
                        |this, copy| {
                            let show_heading = !matches!(
                                gate,
                                SecureBackupGateState::Inactive
                                    | SecureBackupGateState::BlockedFailed { .. }
                            );
                            this.child(
                                v_flex()
                                    .id("secure-backup-gate-status")
                                    .test_support()
                                    .gap_1()
                                    .when(show_heading, |col| {
                                        col.child(
                                            crate::ui::label(copy.heading.clone())
                                                .test_text(copy.heading),
                                        )
                                    })
                                    .when_some(copy.detail, |col, detail| {
                                        col.child(
                                            crate::ui::muted(detail.clone(), cx).test_text(detail),
                                        )
                                    })
                                    .when_some(copy.failure, |col, failure| {
                                        col.child(
                                            crate::ui::problem(failure.explanation.clone(), cx)
                                                .test_text(failure.explanation),
                                        )
                                        .when_some(failure.action, |col, action| {
                                            col.child(
                                                crate::ui::muted(action.clone(), cx)
                                                    .test_text(action),
                                            )
                                        })
                                    }),
                            )
                        },
                    )
                    .when(
                        matches!(gate, SecureBackupGateState::Ready) && reveal.is_none(),
                        |this| {
                            this.child(crate::ui::muted(t("settings.recoveryKeyOnlyOnce"), cx))
                                .child(kept_key(&self.store, cx))
                                .child(
                                h_flex().child(
                                    Button::new("new-recovery-key")
                                        .outline()
                                        .small()
                                        .label(t("settings.createNewRecoveryKey"))
                                        .disabled(backup_busy)
                                        .on_click({
                                            let store = self.store.clone();
                                            move |_, window, cx| {
                                                make_new_key(&store, |_, _| {}, window, cx)
                                            }
                                        }),
                                ),
                            )
                        },
                    )
                    .when(
                        !matches!(
                            gate,
                            SecureBackupGateState::Ready | SecureBackupGateState::Checking
                        ) && reveal.is_none(),
                        |this| {
                            let text = t("settings.recoveryKeyGateBlocks");
                            this.child(crate::ui::muted(text.clone(), cx).test_text(text))
                        },
                    ),
            )
            .child(
                v_flex()
                .w_full()
                .gap_2()
                .child(ui::field_name(t("settings.changeSecureBackupPassphrase"), cx))
                    .gap_2()
                    .child(ui::labelled(t("settings.oldSecureBackupSecret"), &self.old_secret, changing))
                    .child(ui::labelled(t("settings.newSecureBackupPassphrase"), &self.new_passphrase, changing))
                    .when_some(change_text, |this, (text, bad)| {
                        this.child(if bad { crate::ui::problem(text, cx) } else { crate::ui::muted(text, cx) })
                    })
                    .child(
                        h_flex().child(
                            Button::new("change-passphrase")
                                .outline()
                                .small()
                                .label(t("settings.changeSecureBackupPassphrase"))
                                .loading(changing)
                                .disabled(
                                    changing
                                        || !Self::filled(&self.old_secret, cx)
                                        || !Self::filled(&self.new_passphrase, cx),
                                )
                                .on_click(cx.listener(|this, _, window, cx| this.change_passphrase(window, cx))),
                        ),
                    ),
            )
        .child(
            v_flex()
                .w_full()
                .gap_2()
                .child(ui::field_name(t("settings.roomKeyExport"), cx))
                .gap_2()
                .child(ui::labelled(
                    t("settings.roomKeyPassphrasePromptExport"),
                    &self.export_passphrase,
                    exporting,
                ))
                .child(if export_text.1 {
                    crate::ui::problem(export_text.0, cx)
                } else {
                    crate::ui::muted(export_text.0, cx)
                })
                .child(
                    h_flex().child(
                        Button::new("export-room-keys")
                            .outline()
                            .small()
                            .label(t("settings.exportRoomKeys"))
                            .loading(exporting)
                            .disabled(
                                exporting
                                    || self.choosing
                                    || !Self::filled(&self.export_passphrase, cx),
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.export_keys(window, cx)),
                            ),
                    ),
                ),
        )
        .child(
            v_flex()
                .w_full()
                .gap_2()
                .child(ui::field_name(t("settings.localData"), cx))
                .gap_2()
                .when_some(credential_store_label(std::env::consts::OS).filter(|_| {
                    self.store.read(cx).bridge().uses_system_credential_store()
                }), |section, label| {
                    section.child(crate::ui::fact(t("settings.credentialStore"), t(label), cx))
                })
                .child(crate::ui::fact(
                    t("settings.localStoreLabel"),
                    t("settings.localStore"),
                    cx,
                ))
                .child(crate::ui::fact(
                    t("settings.localEncryption"),
                    local_encryption_text(&state.local_encryption),
                    cx,
                ))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("check-local-encryption")
                                .outline()
                                .small()
                                .label(t("settings.checkLocalEncryption"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    ui::send(
                                        &this.store,
                                        cx,
                                        t("settings.checkLocalEncryption"),
                                        |request_id| {
                                            CoreCommand::Account(
                                                AccountCommand::ProbeLocalEncryptionHealth {
                                                    request_id,
                                                },
                                            )
                                        },
                                    );
                                })),
                        )
                        .child(
                            Button::new("reset-local-data")
                                .danger()
                                .small()
                                .label(t("settings.resetLocalData"))
                                .on_click(cx.listener(|_, _, window, cx| {
                                    let store = cx.entity().read(cx).store.clone();
                                    ui::confirm(
                                        window,
                                        cx,
                                        t("settings.resetLocalData"),
                                        t("settings.resetLocalDataConfirm"),
                                        t("settings.resetLocalData"),
                                        move |_, cx| {
                                            ui::send(
                                                &store,
                                                cx,
                                                t("settings.resetLocalData"),
                                                |request_id| {
                                                    CoreCommand::Account(
                                                        AccountCommand::ResetLocalData {
                                                            request_id,
                                                        },
                                                    )
                                                },
                                            );
                                        },
                                    );
                                })),
                        ),
                ),
        )
        );
        page
    }
}

/// Replaces the recovery key once the user agrees; this page then shows it.
pub(crate) fn make_new_key(
    store: &Entity<Store>,
    agreed: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let store = store.clone();
    ui::confirm(
        window,
        cx,
        t("gate.secureBackupResetRecoveryKeyTitle"),
        t("gate.secureBackupResetRecoveryKeyWarning"),
        t("gate.secureBackupResetRecoveryKeyConfirm"),
        move |window, cx| {
            ui::send(&store, cx, t("gate.secureBackupSetup"), |request_id| {
                CoreCommand::Account(AccountCommand::BootstrapSecureBackup {
                    request_id,
                    request: SecureBackupSetupRequest {
                        passphrase: None,
                        recovery_key_destination_requested: false,
                        intent: SecureBackupSetupIntent::ResetRecoveryKey { confirmed: true },
                    },
                })
            });
            agreed(window, cx);
        },
    );
}

/// Whether this computer keeps the recovery key, and the way to remove it.
fn kept_key(store: &Entity<Store>, cx: &App) -> AnyElement {
    let kept = store
        .read(cx)
        .state()
        .e2ee_trust
        .key_management
        .kept_recovery_key;
    match kept {
        KeptRecoveryKeyState::Unknown => div().into_any_element(),
        KeptRecoveryKeyState::NotKept => {
            crate::ui::muted(t("settings.keptKeyNone"), cx).into_any_element()
        }
        KeptRecoveryKeyState::Failed => {
            crate::ui::problem(t("settings.keptKeyFailed"), cx).into_any_element()
        }
        KeptRecoveryKeyState::Kept => {
            let store = store.clone();
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(crate::ui::muted(t("settings.keptKey"), cx))
                .child(
                    Button::new("forget-recovery-key")
                        .outline()
                        .small()
                        .label(t("settings.keptKeyRemove"))
                        .on_click(move |_, window, cx| {
                            let store = store.clone();
                            ui::confirm(
                                window,
                                cx,
                                t("settings.keptKeyRemoveTitle"),
                                t("settings.keptKeyRemoveBody"),
                                t("settings.keptKeyRemove"),
                                move |_, cx| {
                                    ui::send(
                                        &store,
                                        cx,
                                        t("settings.keptKeyRemove"),
                                        |request_id| {
                                            CoreCommand::Account(AccountCommand::KeptRecoveryKey {
                                                request_id,
                                                operation: KeptRecoveryKeyOperation::Forget,
                                            })
                                        },
                                    );
                                },
                            );
                        }),
                )
                .into_any_element()
        }
    }
}

#[cfg(test)]
mod credential_store_tests {
    use super::credential_store_label;

    #[core::prelude::v1::test]
    fn each_os_store_is_named_in_every_catalogue() {
        for (os, id) in [
            ("macos", "settings.credentialStoreMacos"),
            ("windows", "settings.credentialStoreWindows"),
            ("linux", "settings.credentialStoreLinux"),
        ] {
            assert_eq!(credential_store_label(os), Some(id));
        }
        assert_eq!(credential_store_label("freebsd"), None);
        for id in [
            "settings.credentialStore",
            "settings.credentialStoreMacos",
            "settings.credentialStoreWindows",
            "settings.credentialStoreLinux",
            "settings.localStoreLabel",
            "settings.localStore",
        ] {
            crate::i18n::assert_in_every_catalogue(id);
        }
    }

    #[core::prelude::v1::test]
    fn every_area_three_encryption_id_exists_in_all_languages() {
        for id in [
            "sessionStatus.backupNotReady",
            "settings.recoveryKeyGateBlocks",
            "settings.recoveryKeySaved",
            "trust.identityResetAuthUnknown",
        ] {
            crate::i18n::assert_in_every_catalogue(id);
        }
    }

    #[core::prelude::v1::test]
    fn secure_backup_setup_text_distinguishes_written_recovery_key() {
        use super::secure_backup_setup_text;
        use crate::i18n::t;
        use koushi_gpui_bridge::state::{
            RecoveryKeyDeliveryState, RecoveryKeyMaterial, SecureBackupSetupState,
        };

        let written = SecureBackupSetupState::RecoveryKeyReady {
            request_id: 1,
            recovery_key: RecoveryKeyMaterial::new("synthetic-key"),
            delivery: RecoveryKeyDeliveryState::Written,
            confirmation_failed: false,
        };
        assert_eq!(
            secure_backup_setup_text(&written),
            t("settings.recoveryKeySaved")
        );

        let not_written = SecureBackupSetupState::RecoveryKeyReady {
            request_id: 2,
            recovery_key: RecoveryKeyMaterial::new("synthetic-key"),
            delivery: RecoveryKeyDeliveryState::NotWritten,
            confirmation_failed: false,
        };
        assert_eq!(
            secure_backup_setup_text(&not_written),
            t("settings.recoveryKeyReady")
        );
    }

    #[core::prelude::v1::test]
    fn key_backup_shown_overrides_ready_session_when_gate_is_not_operational() {
        use super::key_backup_shown;
        use crate::i18n::t;
        use koushi_gpui_bridge::state::{
            CurrentDeviceTrustState, CurrentSessionBackupState, CurrentSessionStatusDetails,
            CurrentSessionStatusState, CurrentSessionSyncState, E2eeTrustState,
            OwnIdentityVerification, SecureBackupGateFailureKind, SecureBackupGateState,
            SessionAuthenticationMethod,
        };

        let session = CurrentSessionStatusState::Ready {
            request_id: 1,
            details: CurrentSessionStatusDetails {
                device_display_name: None,
                device_id: "DEV".into(),
                authentication_method: SessionAuthenticationMethod::Password,
                verification: CurrentDeviceTrustState::Verified,
                is_cross_signed_by_owner: true,
                own_identity_verification: OwnIdentityVerification::Verified,
                key_backup: CurrentSessionBackupState::Ready,
                sync_state: CurrentSessionSyncState::Running,
                checked_at_ms: 0,
            },
        };
        let trust = E2eeTrustState::default();
        assert_eq!(
            key_backup_shown(
                &trust,
                &session,
                &SecureBackupGateState::BlockedFailed {
                    failure: SecureBackupGateFailureKind::ServerResponse,
                    detail: None,
                },
                true,
            ),
            t("sessionStatus.backupNotReady")
        );
        assert_eq!(
            key_backup_shown(&trust, &session, &SecureBackupGateState::Ready, true),
            t("sessionStatus.backupReady")
        );
        assert_eq!(
            key_backup_shown(&trust, &session, &SecureBackupGateState::Checking, true),
            t("sessionStatus.backupReady")
        );
    }
}
