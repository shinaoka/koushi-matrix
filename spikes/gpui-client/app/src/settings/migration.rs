//! Bringing decryption keys over from Element: the routes of the shipped
//! client, most dependable first. A section of the encryption page, and a
//! dialog of its own from the app menu and from messages without a key.

use gpui_kit::{
    component::{
        Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::InputState,
        scroll::ScrollableElement as _,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    migration::{MigrationSources, Staged},
    protocol::{AccountCommand, CoreCommand},
    state::{
        AuthSecret, KeyBackupStatus, RecoveryRequest, RoomKeyImportState, SecureBackupGateState,
        SessionState,
    },
};

use super::ui;
use crate::{
    i18n::{t, tf},
    store::Store,
};

const ELEMENT_WEB_SECURITY_URL: &str = "https://app.element.io/#/settings/security";

/// The routes in a dialog of their own, for a signed-in account.
pub fn open(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    if !matches!(store.read(cx).state().session, SessionState::Ready(_)) {
        return;
    }
    let section = cx.new(|cx| {
        let mut section = MigrationSection::new(store, window, cx);
        section.titled = false;
        section
    });
    window.open_dialog(cx, move |dialog, window, _| {
        let size = window.viewport_size();
        dialog
            .title(t("settings.migrateToKoushi"))
            .w(px((f32::from(size.width) - 48.).clamp(300., 600.)))
            .on_ok(|_, _, _| false)
            .child(
                div()
                    .debug_selector(|| "migration".to_owned())
                    .max_h((size.height - px(150.)).clamp(px(200.), px(620.)))
                    .overflow_y_scrollbar()
                    .id("migration-scroll")
                    // Room for the focus rings the scroll area would clip.
                    .p(px(4.))
                    .child(section.clone()),
            )
    });
}

/// How the import from Element Desktop stands.
enum Element {
    Idle,
    Working,
    Staged(Staged),
    Failed,
}

pub struct MigrationSection {
    store: Entity<Store>,
    titled: bool,
    passphrase: Entity<InputState>,
    secret: Entity<InputState>,
    /// Waiting for the user to choose the key file.
    choosing: bool,
    /// `None` until the look around this computer is over.
    sources: Option<MigrationSources>,
    element: Element,
    _look: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl MigrationSection {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let passphrase = ui::secret_input("settings.roomKeyPassphrase", window, cx);
        let secret = ui::secret_input("auth.recoverySecret", window, cx);
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            // Edits redraw so the buttons enable.
            cx.observe(&passphrase, |_, _, cx| cx.notify()),
            cx.observe(&secret, |_, _, cx| cx.notify()),
        ];
        let found = store.read(cx).bridge().migration_sources();
        let look = cx.spawn(async move |this, cx| {
            if let Ok(Some(sources)) = found.await {
                this.update(cx, |this, cx| {
                    this.sources = Some(sources);
                    cx.notify();
                })
                .ok();
            }
        });
        Self {
            store,
            titled: true,
            passphrase,
            secret,
            choosing: false,
            sources: None,
            element: Element::Idle,
            _look: look,
            _subscriptions: subscriptions,
        }
    }

    fn import_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let passphrase = ui::take(&self.passphrase, window, cx);
        self.choosing = true;
        cx.notify();
        let source = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let path = source
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .and_then(|paths| paths.into_iter().next());
            this.update(cx, |this, cx| {
                this.choosing = false;
                if let Some(path) = path {
                    this.store.update(cx, |store, _| {
                        let request = store.bridge().import_room_keys(path, passphrase);
                        store.watch(request, t("settings.importRoomKeys"));
                    });
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn restore_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let secret = ui::take(&self.secret, window, cx);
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

    fn import_element(&mut self, cx: &mut Context<Self>) {
        self.element = Element::Working;
        cx.notify();
        let result = self.store.read(cx).bridge().import_element_desktop();
        cx.spawn(async move |this, cx| {
            let result = result.await;
            this.update(cx, |this, cx| {
                this.element = match result {
                    Ok(Ok(staged)) => Element::Staged(staged),
                    _ => Element::Failed,
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks another session of this account to verify this one.
    fn verify_with_device(&mut self, cx: &mut Context<Self>) {
        ui::send(&self.store, cx, t("trust.verification"), |request_id| {
            CoreCommand::Account(AccountCommand::StartOwnUserSas {
                request_id,
                flow_id: request_id.sequence,
            })
        });
    }

    /// The setup form is on the Encryption page when already inside the
    /// workspace; from the sign-in gate, closing returns straight to it.
    fn create_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on_gate = !self.store.read(cx).state().conversation_access().readable;
        if !self.titled {
            crate::ui::close_dialog(window, cx);
        }
        if !on_gate {
            super::SettingsDialog::open_page(
                self.store.clone(),
                super::Page::Encryption,
                window,
                cx,
            );
        }
    }

    fn verify_route(&self, cx: &mut Context<Self>) -> Div {
        v_flex()
            .gap_2()
            .child(route(t("settings.migrateVerifyTitle")))
            .child(crate::ui::muted(t("settings.migrateVerifyCopy"), cx))
            .child(
                h_flex().child(
                    Button::new("migrate-verify-device")
                        .outline()
                        .small()
                        .label(t("settings.migrateVerifyAction"))
                        .on_click(cx.listener(|this, _, _, cx| this.verify_with_device(cx))),
                ),
            )
            .child(crate::ui::muted(t("settings.migrateVerifyFallback"), cx))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("migrate-go-key-file")
                            .ghost()
                            .small()
                            .label(t("settings.migrateVerifyFallbackKeyFile"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.passphrase
                                    .update(cx, |input, cx| input.focus(window, cx));
                            })),
                    )
                    .child(
                        Button::new("migrate-go-recovery")
                            .ghost()
                            .small()
                            .label(t("settings.migrateVerifyFallbackRecovery"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.secret.update(cx, |input, cx| input.focus(window, cx));
                            })),
                    ),
            )
    }

    fn nothing_route(&self, offer_backup: bool, cx: &mut Context<Self>) -> Div {
        v_flex()
            .gap_2()
            .child(route(t("settings.migrateNothingTitle")))
            .child(crate::ui::muted(t("settings.migrateNothingCopy"), cx))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .when(offer_backup, |row| {
                        row.child(
                            Button::new("migrate-create-backup")
                                .primary()
                                .small()
                                .label(t("settings.migrateNothingAction"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.create_backup(window, cx)
                                })),
                        )
                    })
                    .child(
                        Button::new("migrate-element-web")
                            .outline()
                            .small()
                            .label(t("settings.migrateNothingElementWeb"))
                            .on_click(|_, _, cx| cx.open_url(ELEMENT_WEB_SECURITY_URL)),
                    ),
            )
    }

    fn element_route(&self, running: bool, cx: &mut Context<Self>) -> Div {
        let working = matches!(self.element, Element::Working);
        v_flex()
            .gap_2()
            .child(route(t("settings.migrateElementTitle")))
            .child(crate::ui::muted(
                t(if running {
                    "settings.migrateElementCopyRunning"
                } else {
                    "settings.migrateElementCopy"
                }),
                cx,
            ))
            .child(
                h_flex().child(
                    Button::new("import-element-desktop")
                        .outline()
                        .small()
                        .label(t("settings.migrateElementAction"))
                        .loading(working)
                        .disabled(working)
                        .on_click(cx.listener(|_, _, window, cx| {
                            let section = cx.entity();
                            ui::confirm(
                                window,
                                cx,
                                t("settings.migrateElementConfirm"),
                                t("settings.migrateElementConfirmBody"),
                                t("settings.migrateElementAction"),
                                move |_, cx| {
                                    section.update(cx, |this, cx| this.import_element(cx));
                                },
                            );
                        })),
                ),
            )
            .children(match &self.element {
                Element::Staged(staged) => Some(crate::ui::muted(
                    tf(
                        "settings.migrateElementStaged",
                        &[
                            ("keys", &staged.keys.to_string()),
                            ("rooms", &staged.rooms.to_string()),
                        ],
                    ),
                    cx,
                )),
                Element::Failed => Some(crate::ui::problem(t("settings.migrateElementFailed"), cx)),
                _ => None,
            })
    }
}

fn route(title: SharedString) -> Div {
    div().text_sm().font_weight(FontWeight::BOLD).child(title)
}

/// What the last key file did, and whether that is a failure.
fn import_text(state: &RoomKeyImportState) -> (SharedString, bool) {
    match state {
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
                &[("reason", &super::encryption::failure_reason(*kind))],
            ),
            true,
        ),
    }
}

/// One line about what is on this computer.
fn found(sources: &MigrationSources) -> String {
    let element = &sources.element_desktop;
    let mut parts = vec![t(if !element.installed {
        "settings.migrateDetectAbsent"
    } else if element.running {
        "settings.migrateDetectRunning"
    } else {
        "settings.migrateDetectInstalled"
    })];
    match element.unavailable_reason {
        Some("migration_element_desktop_import_disabled") => {
            parts.push(t("settings.migrateDetectImportDisabled"))
        }
        Some("migration_element_desktop_platform_unsupported") => {
            parts.push(t("settings.migrateDetectPlatformUnsupported"))
        }
        _ => {}
    }
    if sources.element_x.sessions > 0 {
        parts.push(t("settings.migrateDetectElementX"));
    }
    if sources.unsupported_reason.is_some() {
        parts.push(t("settings.migrateDetectUnknown"));
    }
    parts.join(" ")
}

impl Render for MigrationSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let import = &state.e2ee_trust.key_management.room_key_import;
        let importing = matches!(import, RoomKeyImportState::Importing { .. });
        let (status, failed) = import_text(import);
        let restoring = matches!(
            state.e2ee_trust.key_backup,
            KeyBackupStatus::Restoring { .. } | KeyBackupStatus::Enabling { .. }
        );
        let filled = |input: &Entity<InputState>| !input.read(cx).value().is_empty();
        let (has_passphrase, has_secret) = (filled(&self.passphrase), filled(&self.secret));
        let element = self
            .sources
            .as_ref()
            .map(|sources| &sources.element_desktop)
            .filter(|e| e.installed && e.import_supported && e.import_enabled)
            .map(|e| e.running);
        let section = if self.titled {
            ui::section(t("settings.migrateToKoushi"), cx)
        } else {
            v_flex()
        };
        section
            .gap_2()
            .child(crate::ui::muted(t("settings.migrateIntro"), cx))
            .child(
                h_flex()
                    .gap_2()
                    .items_baseline()
                    .flex_wrap()
                    .child(route(t("settings.migrateKeyFileTitle")))
                    .child(crate::ui::muted(t("settings.migrateRecommended"), cx)),
            )
            .child(crate::ui::muted(t("settings.migrateKeyFileCopy"), cx))
            .child(ui::labelled(
                t("settings.roomKeyPassphrasePromptImport"),
                &self.passphrase,
                importing,
            ))
            .child(if failed {
                crate::ui::problem(status, cx)
            } else {
                crate::ui::muted(status, cx)
            })
            .child(
                h_flex().child(
                    Button::new("import-room-keys")
                        .outline()
                        .small()
                        .label(t("settings.importRoomKeys"))
                        .loading(importing)
                        .disabled(importing || self.choosing || !has_passphrase)
                        .on_click(cx.listener(|this, _, window, cx| this.import_file(window, cx))),
                ),
            )
            .child(route(t("settings.migrateRecoveryTitle")))
            .child(crate::ui::muted(t("settings.migrateRecoveryCopy"), cx))
            .child(ui::labelled(
                t("auth.recoverySecret"),
                &self.secret,
                restoring,
            ))
            .child(
                h_flex().child(
                    Button::new("restore-key-backup")
                        .outline()
                        .small()
                        .label(t("action.recover"))
                        .loading(restoring)
                        .disabled(restoring || !has_secret)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.restore_backup(window, cx)),
                        ),
                ),
            )
            .when_some(element, |this, running| {
                this.child(self.element_route(running, cx))
            })
            .child(self.verify_route(cx))
            // On the Encryption page the setup form is right there.
            .child(self.nothing_route(
                !self.titled && state.secure_backup_gate != SecureBackupGateState::Ready,
                cx,
            ))
            .when_some(self.sources.as_ref(), |this, sources| {
                this.child(crate::ui::muted(found(sources), cx))
            })
    }
}
