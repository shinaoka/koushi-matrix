//! A new recovery key on show: read it, copy it, save it to a file. The user
//! cannot go on before the key was copied or written, because it is never shown
//! again. Core's state is the only holder of the key; it is drawn as dots until
//! the user asks to see it.

use std::time::Duration;

use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, IconName,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::command::{KeptRecoveryKeyOperation, RecoveryKeyQuestionStep},
    state::{
        AppState, RecoveryKeyDeliveryState, SecureBackupPassphraseChangeState,
        SecureBackupSetupState, SessionState,
    },
};

use crate::{i18n::t, store::Store};

const FILE_NAME: &str = "koushi-recovery-key.txt";

/// The recovery key Core is holding for the user to save, with the request
/// that revealed it and whether it was written to a file.
pub(crate) struct Revealed {
    request_id: u64,
    delivery: RecoveryKeyDeliveryState,
    confirmation_failed: bool,
}

/// The key in a file that Koushi or another client saved: its only line of
/// text. A key is short, so a larger file is something else.
pub(crate) fn read_file(path: &std::path::Path) -> Option<String> {
    use std::io::Read as _;
    const LONGEST: u64 = 1024;
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(LONGEST + 1)
        .read_to_string(&mut text)
        .ok()?;
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let key = lines.next()?.to_owned();
    (text.len() as u64 <= LONGEST && lines.next().is_none()).then_some(key)
}

impl Revealed {
    pub(crate) fn request_id(&self) -> u64 {
        self.request_id
    }
}

pub(crate) fn revealed(state: &AppState) -> Option<Revealed> {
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
        }),
        _ => None,
    }
}

/// Copies the revealed key out of Core's state; nothing else holds it.
fn revealed_key(state: &AppState) -> Option<String> {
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

/// "Also keep it on this computer", with what that means.
pub(crate) fn keep_here(
    keep: bool,
    on_click: impl Fn(&bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(
            Checkbox::new("keep-key-here")
                .checked(keep)
                .label(t("gate.keepKeyHere"))
                .on_click(on_click),
        )
        .child(crate::ui::muted(t("gate.keepKeyHereHint"), cx))
}

/// The password manager of the system, where it has an app of its own.
#[cfg(target_os = "macos")]
const PASSWORDS_APP: &str = "/System/Applications/Passwords.app";

fn has_passwords_app() -> bool {
    #[cfg(target_os = "macos")]
    return std::path::Path::new(PASSWORDS_APP).exists();
    #[cfg(not(target_os = "macos"))]
    false
}

fn open_passwords_app() {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("/usr/bin/open")
        .arg(PASSWORDS_APP)
        .spawn();
}

/// The catalogue id telling the user where to store the recovery key on `os`
/// (`std::env::consts::OS`), plus on paper, and that a lost key cannot be
/// recovered by the project.
fn save_guidance_id(os: &str, passwords_app: bool) -> &'static str {
    match os {
        "macos" if passwords_app => "gate.recoveryKeySaveGuideMacos",
        "windows" => "gate.recoveryKeySaveGuideWindows",
        "linux" => "gate.recoveryKeySaveGuideLinux",
        _ => "gate.recoveryKeySaveGuide",
    }
}

/// The catalogue id shown right after the key is copied to the clipboard on
/// `os` (`std::env::consts::OS`).
fn paste_now_id(os: &str, passwords_app: bool) -> &'static str {
    match os {
        "macos" if passwords_app => "gate.recoveryKeyPasteNowMacos",
        "windows" => "gate.recoveryKeyPasteNowWindows",
        "linux" => "gate.recoveryKeyPasteNowLinux",
        _ => "gate.recoveryKeyPasteNow",
    }
}

/// A key shown as dots, grouped like the key itself.
fn masked(key: &str) -> String {
    key.split(' ')
        .map(|group| "•".repeat(group.chars().count()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The user says the key of this reveal is kept somewhere safe.
pub struct KeySaved(pub u64);

pub struct RecoveryKeyView {
    store: Entity<Store>,
    os: &'static str,
    launch_passwords: Option<fn()>,
    show: bool,
    /// The reveal whose key the user copied.
    copied: Option<u64>,
    /// "Copied" on the button, for a moment.
    just_copied: Option<Task<()>>,
    /// The reveal whose confirmation is on its way to Core.
    confirming: Option<u64>,
    /// The key also stays in this computer's credential store.
    keep: bool,
}

impl EventEmitter<KeySaved> for RecoveryKeyView {}

impl RecoveryKeyView {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        Self::with_platform(
            store,
            std::env::consts::OS,
            has_passwords_app().then_some(open_passwords_app),
            cx,
        )
    }

    #[cfg(feature = "local-qa")]
    pub fn for_platform_test(
        store: Entity<Store>,
        launch_passwords: Option<fn()>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_platform(store, "macos", launch_passwords, cx)
    }

    fn with_platform(
        store: Entity<Store>,
        os: &'static str,
        launch_passwords: Option<fn()>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&store, |this, store, cx| {
            // Another key, or a confirmation Core could not record.
            let now = revealed(store.read(cx).state());
            if now.is_none_or(|r| r.confirmation_failed || this.confirming != Some(r.request_id)) {
                this.confirming = None;
            }
            cx.notify();
        })
        .detach();
        Self {
            store,
            os,
            launch_passwords,
            show: false,
            copied: None,
            just_copied: None,
            confirming: None,
            keep: true,
        }
    }

    fn copy(&mut self, request_id: u64, cx: &mut Context<Self>) {
        let Some(key) = revealed_key(self.store.read(cx).state()) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(key));
        self.copied = Some(request_id);
        self.just_copied = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            this.update(cx, |this, cx| {
                this.just_copied = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn write(&mut self, request_id: u64, path: std::path::PathBuf, cx: &mut Context<Self>) {
        self.store.update(cx, |store, _| {
            let request = store.bridge().save_recovery_key(request_id, path);
            store.watch(request, t("gate.secureBackupSaveRecoveryKeyToFile"));
        });
    }

    fn save_to_file(&mut self, request_id: u64, cx: &mut Context<Self>) {
        // A script cannot operate the system's file dialog.
        #[cfg(feature = "driver")]
        if let Some(directory) = std::env::var_os("KOUSHI_GPUI_SAVE") {
            let path = std::path::PathBuf::from(directory).join(FILE_NAME);
            self.write(request_id, path, cx);
            return;
        }
        let directory = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&directory, Some(FILE_NAME));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = chosen.await {
                this.update(cx, |this, cx| this.write(request_id, path, cx))
                    .ok();
            }
        })
        .detach();
    }
}

impl Render for RecoveryKeyView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let Some(reveal) = revealed(&state) else {
            return v_flex();
        };
        let request_id = reveal.request_id;
        let key = revealed_key(&state).unwrap_or_default();
        let written = reveal.delivery == RecoveryKeyDeliveryState::Written;
        let copied = self.copied == Some(request_id);
        let kept = written || copied;
        let confirming = self.confirming == Some(request_id);
        let just_copied = self.just_copied.is_some();
        let passwords_app = self.launch_passwords.is_some();
        let save_guide = t(save_guidance_id(self.os, passwords_app));
        let (status_text, status_problem) = if written {
            (t("gate.secureBackupRecoveryKeySavedToFile"), false)
        } else if reveal.delivery == RecoveryKeyDeliveryState::WriteFailed {
            (t("gate.secureBackupRecoveryKeySaveFailed"), true)
        } else if copied {
            (t(paste_now_id(self.os, passwords_app)), false)
        } else {
            (t("gate.recoveryKeyKeepFirst"), false)
        };
        let theme = cx.theme();
        v_flex()
            .w_full()
            .gap_2()
            .child(
                div()
                    .id("recovery-key-guidance")
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(save_guide.clone())
                    .test_text(save_guide),
            )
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
                    .child(if self.show { key } else { masked(&key) }),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("show-key")
                            .outline()
                            .icon(if self.show {
                                IconName::EyeOff
                            } else {
                                IconName::Eye
                            })
                            .accessibility_label(t(if self.show {
                                "accessToken.hide"
                            } else {
                                "accessToken.reveal"
                            }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show = !this.show;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("copy-key")
                            .outline()
                            .icon(if just_copied {
                                IconName::Check
                            } else {
                                IconName::Copy
                            })
                            .label(t(if just_copied {
                                "gate.secureBackupRecoveryKeyCopied"
                            } else {
                                "gate.secureBackupCopyRecoveryKey"
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| this.copy(request_id, cx))),
                    ),
            )
            .child(if status_problem {
                crate::ui::problem(status_text.clone(), cx).test_text(status_text)
            } else {
                crate::ui::muted(status_text.clone(), cx).test_text(status_text)
            })
            .when_some(self.launch_passwords, |this, launch_passwords| {
                // On macOS with the Passwords app, copying and opening it leads
                // until the key is kept.
                let open = Button::new("open-passwords")
                    .w_full()
                    .label(t("gate.copyAndOpenPasswords"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy(request_id, cx);
                        launch_passwords();
                    }));
                this.child(save_action(open, !kept, "open-passwords"))
            })
            .child({
                // The way to keep it comes first, going on only after that.
                let save = Button::new("save-key")
                    .w_full()
                    .label(t("gate.secureBackupSaveRecoveryKeyToFile"))
                    .on_click(cx.listener(move |this, _, _, cx| this.save_to_file(request_id, cx)));
                save_action(save, !kept && !passwords_app, "save-key")
            })
            .child(keep_here(
                self.keep,
                cx.listener(|this, keep: &bool, _, cx| {
                    this.keep = *keep;
                    cx.notify();
                }),
                cx,
            ))
            .when(reveal.confirmation_failed, |this| {
                this.child(crate::ui::problem(
                    t("gate.secureBackupRecoveryKeyConfirmFailed"),
                    cx,
                ))
            })
            .child(
                Button::new("saved")
                    .map(|button| {
                        if kept {
                            button.primary()
                        } else {
                            button.outline()
                        }
                    })
                    .w_full()
                    .label(t("gate.saved"))
                    .loading(confirming)
                    .disabled(confirming || !kept)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirming = Some(request_id);
                        this.show = false;
                        // Core lets go of the key once it is confirmed. A key
                        // kept earlier no longer works.
                        let keep = if this.keep {
                            KeptRecoveryKeyOperation::KeepRevealed {
                                reveal_request_id: request_id,
                            }
                        } else {
                            KeptRecoveryKeyOperation::Forget
                        };
                        this.store.update(cx, |store, _| {
                            let request = store.bridge().kept_recovery_key(keep);
                            store.watch(request, t("gate.keepKeyHere"));
                            // Before the first session there is no count yet.
                            if matches!(store.state().session, SessionState::Ready(_)) {
                                store
                                    .bridge()
                                    .recovery_key_question(RecoveryKeyQuestionStep::StartOver);
                            }
                        });
                        cx.emit(KeySaved(request_id));
                        cx.notify();
                    })),
            )
    }
}

/// Observe which save action uses the primary style in headless UI tests.
fn save_action(button: Button, primary: bool, id: &'static str) -> impl IntoElement {
    if primary {
        button.primary().test_text(id).into_any_element()
    } else {
        button.outline().into_any_element()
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

    #[core::prelude::v1::test]
    fn guidance_for_each_os_exists_in_every_catalogue_and_never_promises_cloud_sync() {
        let os_cases = [
            (
                "macos",
                true,
                "gate.recoveryKeySaveGuideMacos",
                "gate.recoveryKeyPasteNowMacos",
            ),
            (
                "macos",
                false,
                "gate.recoveryKeySaveGuide",
                "gate.recoveryKeyPasteNow",
            ),
            (
                "windows",
                false,
                "gate.recoveryKeySaveGuideWindows",
                "gate.recoveryKeyPasteNowWindows",
            ),
            (
                "linux",
                false,
                "gate.recoveryKeySaveGuideLinux",
                "gate.recoveryKeyPasteNowLinux",
            ),
            (
                "freebsd",
                false,
                "gate.recoveryKeySaveGuide",
                "gate.recoveryKeyPasteNow",
            ),
        ];
        for (os, passwords_app, guide, paste) in os_cases {
            assert_eq!(save_guidance_id(os, passwords_app), guide);
            assert_eq!(paste_now_id(os, passwords_app), paste);
            crate::i18n::assert_in_every_catalogue(guide);
            crate::i18n::assert_in_every_catalogue(paste);
            for language in &crate::i18n::LANGUAGES {
                for id in [guide, paste] {
                    let text = crate::i18n::tf_in(language.tag, id, &[]);
                    let lower = text.to_lowercase();
                    assert!(
                        !lower.contains("icloud") && !lower.contains("sync"),
                        "{} {id} must not promise cloud sync: {text}",
                        language.tag
                    );
                }
            }
        }
        crate::i18n::assert_in_every_catalogue("gate.copyAndOpenPasswords");
    }
}
