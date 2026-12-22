//! Encryption: trust status, secure backup and the recovery key, identity
//! reset, room key files and local data. Core decides what is allowed; this
//! page shows its state, asks for the secrets it needs, and forgets them.
//! Secrets are read from their fields at the moment of use and the fields are
//! emptied; a recovery key is only ever drawn from Core's state.

use std::time::Duration;

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, IconName, Sizable as _,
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
    },
    state::{
        AuthSecret, CrossSigningStatus, CurrentSessionBackupState, CurrentSessionStatusState,
        IdentityResetAuthRequest, IdentityResetAuthType, IdentityResetState, KeyBackupStatus,
        LocalEncryptionState, RecoveryKeyDeliveryState, RecoveryRequest, RoomKeyExportState,
        RoomKeyImportState, SecureBackupGateState, SecureBackupPassphraseChangeState,
        SecureBackupSetupIntent, SecureBackupSetupState, SessionState, TrustOperationFailureKind,
    },
};

use super::ui;
use crate::{
    i18n::{t, tf},
    store::Store,
};

fn failure_reason(kind: TrustOperationFailureKind) -> SharedString {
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
) -> SharedString {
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

/// The recovery key Core is holding for the user to save, with the request
/// that revealed it and whether it was written to a file.
struct Revealed {
    request_id: u64,
    delivery: RecoveryKeyDeliveryState,
    confirmation_failed: bool,
    from_passphrase_change: bool,
}

fn revealed(state: &koushi_gpui_bridge::state::AppState) -> Option<Revealed> {
    let keys = &state.e2ee_trust.key_management;
    match (&keys.secure_backup_setup, &keys.passphrase_change) {
        (
            SecureBackupSetupState::RecoveryKeyReady {
                request_id,
                delivery,
                confirmation_failed,
                ..
            },
            _,
        ) => Some(Revealed {
            request_id: *request_id,
            delivery: delivery.clone(),
            confirmation_failed: *confirmation_failed,
            from_passphrase_change: false,
        }),
        (
            _,
            SecureBackupPassphraseChangeState::Changed {
                request_id,
                delivery,
                ..
            },
        ) => Some(Revealed {
            request_id: *request_id,
            delivery: delivery.clone(),
            confirmation_failed: false,
            from_passphrase_change: true,
        }),
        _ => None,
    }
}

/// Copies the revealed key out of Core's state; nothing else holds it.
fn revealed_key(state: &koushi_gpui_bridge::state::AppState) -> Option<String> {
    let keys = &state.e2ee_trust.key_management;
    match (&keys.secure_backup_setup, &keys.passphrase_change) {
        (SecureBackupSetupState::RecoveryKeyReady { recovery_key, .. }, _) => {
            Some(recovery_key.expose_secret().to_owned())
        }
        (_, SecureBackupPassphraseChangeState::Changed { recovery_key, .. }) => {
            Some(recovery_key.expose_secret().to_owned())
        }
        _ => None,
    }
}

/// A key shown as dots, grouped like the key itself.
pub(crate) fn masked(key: &str) -> String {
    key.split(' ')
        .map(|group| "•".repeat(group.chars().count()))
        .collect::<Vec<_>>()
        .join(" ")
}

pub struct EncryptionPage {
    store: Entity<Store>,
    export_passphrase: Entity<InputState>,
    import_passphrase: Entity<InputState>,
    restore_secret: Entity<InputState>,
    old_secret: Entity<InputState>,
    new_passphrase: Entity<InputState>,
    setup_passphrase: Entity<InputState>,
    reset_password: Entity<InputState>,
    show_key: bool,
    copied: bool,
    copy_reset: Option<Task<()>>,
    /// Waiting for the user to choose a file for the next export or import.
    choosing: bool,
    _subscriptions: Vec<Subscription>,
}

impl EncryptionPage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let export_passphrase = ui::secret_input("settings.roomKeyPassphrase", window, cx);
        let import_passphrase = ui::secret_input("settings.roomKeyPassphrase", window, cx);
        let restore_secret = ui::secret_input("auth.recoverySecret", window, cx);
        let old_secret = ui::secret_input("settings.oldSecureBackupSecret", window, cx);
        let new_passphrase = ui::secret_input("settings.newSecureBackupPassphrase", window, cx);
        let setup_passphrase = ui::secret_input("settings.secureBackupPassphrase", window, cx);
        let reset_password = ui::secret_input("trust.identityResetPassword", window, cx);
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let mut subscriptions = vec![observe];
        for input in [
            &export_passphrase,
            &import_passphrase,
            &restore_secret,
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
            import_passphrase,
            restore_secret,
            old_secret,
            new_passphrase,
            setup_passphrase,
            reset_password,
            show_key: false,
            copied: false,
            copy_reset: None,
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

    fn copy_key(&mut self, cx: &mut Context<Self>) {
        let Some(key) = revealed_key(self.store.read(cx).state()) else {
            return;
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

    fn save_key_to_file(&mut self, reveal_request_id: u64, cx: &mut Context<Self>) {
        let directory = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&directory, Some("koushi-recovery-key.txt"));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = chosen.await {
                this.update(cx, |this, cx| {
                    this.store.update(cx, |store, _| {
                        let request = store.bridge().save_recovery_key(reveal_request_id, path);
                        store.watch(request, t("gate.secureBackupSaveRecoveryKeyToFile"));
                    });
                })
                .ok();
            }
        })
        .detach();
    }

    fn confirm_saved(&mut self, reveal_request_id: u64, cx: &mut Context<Self>) {
        self.show_key = false;
        ui::send(&self.store, cx, t("gate.saved"), |request_id| {
            CoreCommand::Account(AccountCommand::ConfirmSecureBackupRecoveryKeySaved {
                request_id,
                reveal_request_id,
            })
        });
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

    fn restore_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let secret = ui::take(&self.restore_secret, window, cx);
        ui::send(&self.store, cx, t("action.recover"), |request_id| {
            CoreCommand::Account(AccountCommand::RestoreKeyBackup {
                request_id,
                version: None,
                request: RecoveryRequest {
                    secret: AuthSecret::new(secret),
                },
            })
        });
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
            _ => {
                let password = ui::take(&self.reset_password, window, cx);
                if password.is_empty() {
                    return;
                }
                IdentityResetAuthRequest::UiaaPassword {
                    password: AuthSecret::new(password),
                }
            }
        };
        ui::send(&self.store, cx, t("trust.identityReset"), |request_id| {
            CoreCommand::Account(AccountCommand::SubmitIdentityResetAuth {
                request_id,
                flow_id,
                request,
            })
        });
    }

    fn export_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let passphrase = ui::take(&self.export_passphrase, window, cx);
        self.choose_file(true, passphrase, cx);
    }

    fn import_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let passphrase = ui::take(&self.import_passphrase, window, cx);
        self.choose_file(false, passphrase, cx);
    }

    /// Lets the user choose the file, then hands it to Core with the
    /// passphrase. Leaving the chooser changes nothing.
    fn choose_file(&mut self, export: bool, passphrase: String, cx: &mut Context<Self>) {
        self.choosing = true;
        cx.notify();
        let directory = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        let target = if export {
            Some(cx.prompt_for_new_path(&directory, Some("koushi-room-keys.txt")))
        } else {
            None
        };
        let source = (!export).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: None,
            })
        });
        cx.spawn(async move |this, cx| {
            let path = match (target, source) {
                (Some(target), _) => target.await.ok().and_then(Result::ok).flatten(),
                (_, Some(source)) => source
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .flatten()
                    .and_then(|paths| paths.into_iter().next()),
                _ => None,
            };
            this.update(cx, |this, cx| {
                this.choosing = false;
                if let Some(path) = path {
                    this.store.update(cx, |store, _| {
                        let request = if export {
                            store.bridge().export_room_keys(path, passphrase)
                        } else {
                            store.bridge().import_room_keys(path, passphrase)
                        };
                        store.watch(
                            request,
                            t(if export {
                                "settings.exportRoomKeys"
                            } else {
                                "settings.importRoomKeys"
                            }),
                        );
                    });
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn reveal_view(
        &self,
        state: &koushi_gpui_bridge::state::AppState,
        reveal: &Revealed,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = revealed_key(state).unwrap_or_default();
        let shown = if self.show_key { key } else { masked(&key) };
        let request_id = reveal.request_id;
        let theme = cx.theme();
        let (border, muted_bg, mono) = (theme.border, theme.muted, theme.mono_font_family.clone());
        v_flex()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(border)
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("gate.secureBackupRecoveryKeyTitle")),
            )
            .child(crate::ui::muted(t("gate.secureBackupRecoveryKeyCopy"), cx))
            .child(
                div()
                    .id("encryption-recovery-key")
                    .w_full()
                    .p_3()
                    .rounded_md()
                    .bg(muted_bg)
                    .font_family(mono)
                    .text_sm()
                    .whitespace_normal()
                    .child(shown),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("key-visibility")
                            .outline()
                            .small()
                            .icon(if self.show_key {
                                IconName::EyeOff
                            } else {
                                IconName::Eye
                            })
                            .accessibility_label(if self.show_key { "Hide" } else { "Show" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_key = !this.show_key;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("key-copy")
                            .outline()
                            .small()
                            .icon(if self.copied {
                                IconName::Check
                            } else {
                                IconName::Copy
                            })
                            .label(t(if self.copied {
                                "gate.secureBackupRecoveryKeyCopied"
                            } else {
                                "gate.secureBackupCopyRecoveryKey"
                            }))
                            .on_click(cx.listener(|this, _, _, cx| this.copy_key(cx))),
                    )
                    .child(
                        Button::new("key-save")
                            .outline()
                            .small()
                            .label(t("gate.secureBackupSaveRecoveryKeyToFile"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.save_key_to_file(request_id, cx)
                            })),
                    ),
            )
            .when(
                reveal.delivery == RecoveryKeyDeliveryState::Written,
                |this| {
                    this.child(crate::ui::muted(
                        t("gate.secureBackupRecoveryKeySavedToFile"),
                        cx,
                    ))
                },
            )
            .when(
                reveal.delivery == RecoveryKeyDeliveryState::WriteFailed,
                |this| {
                    this.child(crate::ui::problem(
                        t("gate.secureBackupRecoveryKeySaveFailed"),
                        cx,
                    ))
                },
            )
            .when(reveal.confirmation_failed, |this| {
                this.child(crate::ui::problem(
                    t("gate.secureBackupRecoveryKeyConfirmFailed"),
                    cx,
                ))
            })
            .child(
                h_flex().child(
                    Button::new("key-saved")
                        .primary()
                        .label(t("gate.saved"))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.confirm_saved(request_id, cx)),
                        ),
                ),
            )
            .when(reveal.from_passphrase_change, |this| this)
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

        let backup_text = match &keys.secure_backup_setup {
            SecureBackupSetupState::Idle => t("settings.secureBackupIdle"),
            SecureBackupSetupState::SettingUp { .. } => t("settings.secureBackupSettingUp"),
            SecureBackupSetupState::RecoveryKeyReady { .. } => t("settings.recoveryKeyReady"),
            SecureBackupSetupState::Enabled { .. } => t("settings.secureBackupEnabled"),
            SecureBackupSetupState::Failed { kind, .. } => tf(
                "settings.secureBackupFailed",
                &[("reason", &failure_reason(*kind))],
            ),
        };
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
        let import_text = match &keys.room_key_import {
            RoomKeyImportState::Idle => (t("settings.roomKeyImportIdle"), false),
            RoomKeyImportState::Importing { .. } => (t("settings.roomKeyImporting"), false),
            RoomKeyImportState::Imported {
                imported_count,
                total_count,
                ..
            } => (
                tf(
                    "settings.roomKeyImportedCount",
                    &[
                        ("imported", &imported_count.to_string()),
                        ("total", &total_count.to_string()),
                    ],
                ),
                false,
            ),
            RoomKeyImportState::Failed { kind, .. } => (
                tf(
                    "settings.roomKeyImportFailed",
                    &[("reason", &failure_reason(*kind))],
                ),
                true,
            ),
        };
        let importing = matches!(keys.room_key_import, RoomKeyImportState::Importing { .. });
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
            } => Some((*request_id, *auth_type)),
            _ => None,
        };
        let resetting = matches!(trust.identity_reset, IdentityResetState::Resetting { .. });

        let mut page = v_flex().gap_5();
        if let Some(reveal) = &reveal {
            page = page.child(self.reveal_view(&state, reveal, cx));
        }
        page = page
            .child(
                ui::section(t("trust.encryption"), cx)
                    .gap_2()
                    .child(ui::details(
                        [
                            (t("trust.crossSigning"), cross_signing_shown(&trust, &state.current_session_status)),
                            (t("trust.keyBackup"), key_backup_shown(&trust, &state.current_session_status)),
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
                    .when_some(awaiting, |this, (flow_id, auth_type)| {
                        this.when(auth_type != IdentityResetAuthType::OAuth, |this| {
                            this.child(ui::labelled(t("trust.identityResetPassword"), &self.reset_password, false))
                        })
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("identity-reset-continue")
                                        .primary()
                                        .small()
                                        .label(t("trust.continueIdentityReset"))
                                        .disabled(
                                            auth_type != IdentityResetAuthType::OAuth
                                                && !Self::filled(&self.reset_password, cx),
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.reset_identity_auth(flow_id, auth_type, window, cx)
                                        })),
                                )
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
                                        let title = tf("trust.resetIdentityConfirmTitle", &[("account", &user)]);
                                        ui::confirm(
                                            window,
                                            cx,
                                            title,
                                            t("trust.resetIdentityConfirmBody"),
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
        .child(
            ui::section(t("settings.migrateToKoushi"), cx)
                .gap_2()
                .child(crate::ui::muted(t("settings.migrateIntro"), cx))
                .child(
                    h_flex()
                        .gap_2()
                        .items_baseline()
                        .flex_wrap()
                        .child(div().text_sm().font_weight(FontWeight::BOLD).child(t("settings.migrateKeyFileTitle")))
                        .child(crate::ui::muted(t("settings.migrateRecommended"), cx)),
                )
                .child(crate::ui::muted(t("settings.migrateKeyFileCopy"), cx))
                .child(ui::labelled(
                    t("settings.roomKeyPassphrasePromptImport"),
                    &self.import_passphrase,
                    importing,
                ))
                .child(if import_text.1 {
                    crate::ui::problem(import_text.0, cx)
                } else {
                    crate::ui::muted(import_text.0, cx)
                })
                .child(
                    h_flex().child(
                        Button::new("import-room-keys")
                            .outline()
                            .small()
                            .label(t("settings.importRoomKeys"))
                            .loading(importing)
                            .disabled(
                                importing
                                    || self.choosing
                                    || !Self::filled(&self.import_passphrase, cx),
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.import_keys(window, cx)),
                            ),
                    ),
                )
                .child(div().text_sm().font_weight(FontWeight::BOLD).child(t("settings.migrateRecoveryTitle")))
                .child(crate::ui::muted(t("settings.migrateRecoveryCopy"), cx))
                    .child(ui::labelled(t("auth.recoverySecret"), &self.restore_secret, restoring))
                    .child(
                        h_flex().child(
                            Button::new("restore-key-backup")
                                .outline()
                                .small()
                                .label(t("action.recover"))
                                .loading(restoring)
                                .disabled(restoring || !Self::filled(&self.restore_secret, cx))
                                .on_click(cx.listener(|this, _, window, cx| this.restore_backup(window, cx))),
                        ),
                    ),
        )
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
                    .when(
                        matches!(gate, SecureBackupGateState::Ready) && reveal.is_none(),
                        |this| {
                            this.child(crate::ui::muted(t("settings.recoveryKeyShowHint"), cx)).child(
                                h_flex().child(
                                    Button::new("new-recovery-key")
                                        .outline()
                                        .small()
                                        .label(t("settings.createNewRecoveryKey"))
                                        .disabled(backup_busy)
                                        .on_click(cx.listener(|_, _, window, cx| {
                                            let page = cx.entity();
                                            ui::confirm(
                                                window,
                                                cx,
                                                t("gate.secureBackupResetRecoveryKeyTitle"),
                                                t("gate.secureBackupResetRecoveryKeyWarning"),
                                                t("gate.secureBackupResetRecoveryKeyConfirm"),
                                                move |window, cx| {
                                                    page.update(cx, |this, cx| {
                                                        this.setup_backup(
                                                            SecureBackupSetupIntent::ResetRecoveryKey { confirmed: true },
                                                            window,
                                                            cx,
                                                        )
                                                    })
                                                },
                                            );
                                        })),
                                ),
                            )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_masked_key_keeps_its_grouping_and_hides_every_character() {
        let masked = masked("EsTc 4k9X zzzz");
        assert_eq!(masked, "•••• •••• ••••");
        assert!(!masked.contains('E'));
    }
}
