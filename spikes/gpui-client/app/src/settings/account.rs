//! Profile, ignored users, password, deactivation and signing out.

use std::path::Path;

use gpui_kit::{
    component::{
        Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::{AccountCommand, CoreCommand, command::SetAvatarRequest},
    state::{
        AccountManagementOperation, AccountManagementState, AuthSecret, CapabilityState,
        IgnoredUserUpdateState, ProfileUpdateState, SessionState,
    },
};

use super::{confirm_sign_out, ui, uia};
use crate::{
    avatar,
    i18n::{t, tf},
    store::Store,
};

/// Avatars bigger than this are refused before they are read.
const MAX_AVATAR_BYTES: u64 = 20 * 1024 * 1024;

/// The media type of an avatar file by its extension, if it is one Core takes.
pub(crate) fn avatar_mime(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// Whether the two new-password fields allow a submit; the error id if not.
pub(crate) fn password_problem(new: &str, confirm: &str) -> Option<&'static str> {
    if new.is_empty() {
        Some("settings.changePasswordLabel")
    } else if new != confirm {
        Some("settings.changePasswordMismatch")
    } else {
        None
    }
}

pub struct AccountPage {
    store: Entity<Store>,
    name: Entity<InputState>,
    initial_name: String,
    new_password: Entity<InputState>,
    confirm_password: Entity<InputState>,
    password_error: Option<SharedString>,
    avatar_error: bool,
    uia: Entity<uia::UiaPrompt>,
    packs: Entity<super::image_packs::ImagePacksSection>,
    _subscriptions: Vec<Subscription>,
}

impl AccountPage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial_name = store
            .read(cx)
            .state()
            .profile
            .own
            .display_name
            .clone()
            .unwrap_or_default();
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("settings.profileDisplayNamePlaceholder"))
                .default_value(initial_name.clone())
        });
        let new_password = ui::secret_input(t("settings.changePasswordLabel"), window, cx);
        let confirm_password = ui::secret_input(t("settings.changePasswordConfirm"), window, cx);
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let typing = ui::watch_input(
            &name,
            window,
            cx,
            |_, _| {},
            |this, _, cx| this.save_name(cx),
        );
        let password_typing = ui::watch_input(
            &confirm_password,
            window,
            cx,
            |this, _| this.password_error = None,
            |this, window, cx| this.change_password(window, cx),
        );
        let uia = cx.new(|cx| uia::UiaPrompt::new(store.clone(), window, cx));
        let packs =
            cx.new(|cx| super::image_packs::ImagePacksSection::new(store.clone(), window, cx));
        Self {
            store,
            name,
            initial_name,
            new_password,
            confirm_password,
            password_error: None,
            avatar_error: false,
            uia,
            packs,
            _subscriptions: vec![observe, typing, password_typing],
        }
    }

    fn save_name(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        if name == self.initial_name {
            return;
        }
        self.initial_name = name.clone();
        ui::send(
            &self.store,
            cx,
            t("settings.profileDisplayName"),
            |request_id| {
                CoreCommand::Account(AccountCommand::SetDisplayName {
                    request_id,
                    display_name: (!name.is_empty()).then_some(name),
                })
            },
        );
        cx.notify();
    }

    fn choose_avatar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.avatar_error = false;
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let loaded = cx.background_spawn(async move { read_avatar(&path) }).await;
            this.update(cx, |this, cx| match loaded {
                Some((mime_type, bytes)) => {
                    ui::send(&this.store, cx, t("settings.profileAvatar"), |request_id| {
                        CoreCommand::Account(AccountCommand::SetAvatar {
                            request_id,
                            request: SetAvatarRequest {
                                mime_type: mime_type.to_owned(),
                                bytes,
                            },
                        })
                    });
                }
                None => {
                    this.avatar_error = true;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn change_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let new = self.new_password.read(cx).value().to_string();
        let confirm = self.confirm_password.read(cx).value().to_string();
        if let Some(problem) = password_problem(&new, &confirm) {
            self.password_error = Some(t(problem));
            cx.notify();
            return;
        }
        let new = ui::take(&self.new_password, window, cx);
        ui::take(&self.confirm_password, window, cx);
        self.password_error = None;
        ui::send(
            &self.store,
            cx,
            t("settings.changePassword"),
            |request_id| {
                CoreCommand::Account(AccountCommand::ChangePassword {
                    request_id,
                    new_password: AuthSecret::new(new),
                })
            },
        );
        cx.notify();
    }

    fn unignore(&mut self, user_id: String, cx: &mut Context<Self>) {
        ui::send(&self.store, cx, t("context.unignoreUser"), |request_id| {
            CoreCommand::Account(AccountCommand::UnignoreUser {
                request_id,
                user_id,
            })
        });
    }

    fn open_deactivate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let user = match &self.store.read(cx).state().session {
            SessionState::Ready(info) | SessionState::Locked(info) => info.user_id.clone(),
            _ => String::new(),
        };
        let view = cx.new(|cx| DeactivateDialog::new(self.store.clone(), user, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(t("settings.deactivateAccount"))
                .w(px(460.))
                .on_ok(|_, _, _| false)
                .child(view.clone())
        });
    }
}

fn read_avatar(path: &Path) -> Option<(&'static str, Vec<u8>)> {
    let mime = avatar_mime(path)?;
    if std::fs::metadata(path).ok()?.len() > MAX_AVATAR_BYTES {
        return None;
    }
    Some((mime, std::fs::read(path).ok()?))
}

impl Render for AccountPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let (user, device, homeserver) = match &state.session {
            SessionState::Ready(info) | SessionState::Locked(info) => (
                info.user_id.clone(),
                info.device_id.clone(),
                info.homeserver.clone(),
            ),
            _ => Default::default(),
        };
        let saving_name = matches!(
            state.profile.update,
            ProfileUpdateState::SettingDisplayName { .. }
        );
        let saving_avatar = matches!(
            state.profile.update,
            ProfileUpdateState::SettingAvatar { .. }
        );
        let unchanged = self.name.read(cx).value().trim() == self.initial_name;
        let shown_name = state
            .profile
            .own
            .display_name
            .clone()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| user.clone());
        let picture = avatar::avatar(
            &self.store,
            state.profile.own.avatar.as_ref(),
            &shown_name,
            &user,
            48.,
            cx,
        );

        let capabilities = state.account_management_capabilities;
        let management = &state.account_management;
        let password_busy = matches!(
            management,
            AccountManagementState::Working {
                operation: AccountManagementOperation::ChangePassword,
                ..
            } | AccountManagementState::AwaitingUia {
                operation: AccountManagementOperation::ChangePassword,
                ..
            }
        );
        let password_status: Option<(SharedString, bool)> = match management {
            AccountManagementState::Succeeded {
                operation: AccountManagementOperation::ChangePassword,
                ..
            } => Some((t("settings.passwordChanged"), false)),
            AccountManagementState::Failed {
                operation: AccountManagementOperation::ChangePassword,
                kind,
                ..
            } => Some((uia::failure_text(*kind), true)),
            _ => None,
        };
        let ignored: Vec<String> = state.profile.ignored_user_ids.iter().cloned().collect();
        let ignoring = matches!(
            state.profile.ignored_user_update,
            IgnoredUserUpdateState::Saving { .. }
        );

        v_flex()
            .gap_5()
            .child(
                crate::ui::section(t("settings.profile"), cx)
                    .gap_3()
                    .child(
                        h_flex().gap_3().items_center().child(picture).child(
                            Button::new("avatar-upload")
                                .outline()
                                .small()
                                .label(t("settings.profileUploadAvatar"))
                                .loading(saving_avatar)
                                .disabled(saving_avatar)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.choose_avatar(window, cx)
                                })),
                        ),
                    )
                    .when(self.avatar_error, |this| {
                        this.child(crate::ui::problem(
                            t("settings.accountManagementFailed"),
                            cx,
                        ))
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(Input::new(&self.name)))
                            .child(
                                Button::new("save-name")
                                    .label(t("settings.propertySave"))
                                    .loading(saving_name)
                                    .disabled(unchanged || saving_name)
                                    .on_click(cx.listener(|this, _, _, cx| this.save_name(cx))),
                            ),
                    ),
            )
            .child(
                crate::ui::section(t("settings.matrixAccount"), cx)
                    .child(crate::ui::fact(t("settings.userId"), user, cx))
                    .child(crate::ui::fact(t("settings.homeserver"), homeserver, cx))
                    .child(crate::ui::fact(t("settings.device"), device, cx)),
            )
            .child(
                crate::ui::section("Ignored users", cx)
                    .when(ignored.is_empty(), |this| {
                        this.child(crate::ui::muted("No ignored users", cx))
                    })
                    .children(ignored.into_iter().enumerate().map(|(index, id)| {
                        let target = id.clone();
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .child(
                                div()
                                    .id(("ignored", index))
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(id),
                            )
                            .child(
                                Button::new(("unignore", index))
                                    .ghost()
                                    .small()
                                    .label(t("context.unignoreUser"))
                                    .disabled(ignoring)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.unignore(target.clone(), cx)
                                    })),
                            )
                    })),
            )
            .child(self.uia.clone())
            .when(
                capabilities.change_password == CapabilityState::Enabled,
                |this| {
                    this.child(
                        crate::ui::section(t("settings.changePassword"), cx)
                            .gap_2()
                            .child(Input::new(&self.new_password).disabled(password_busy))
                            .child(Input::new(&self.confirm_password).disabled(password_busy))
                            .when_some(self.password_error.clone(), |this, text| {
                                this.child(crate::ui::problem(text, cx))
                            })
                            .when_some(password_status, |this, (text, failed)| {
                                this.child(if failed {
                                    crate::ui::problem(text, cx)
                                } else {
                                    crate::ui::muted(text, cx)
                                })
                            })
                            .child(
                                h_flex().child(
                                    Button::new("change-password")
                                        .label(t("settings.changePassword"))
                                        .loading(password_busy)
                                        .disabled(password_busy)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.change_password(window, cx)
                                        })),
                                ),
                            ),
                    )
                },
            )
            .child(self.packs.clone())
            .child(
                crate::ui::section(t("settings.dangerZone"), cx)
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                Button::new("sign-out")
                                    .danger()
                                    .label(t("settings.signOut"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        confirm_sign_out(this.store.clone(), window, cx)
                                    })),
                            )
                            .when(
                                capabilities.deactivate_account == CapabilityState::Enabled,
                                |this| {
                                    this.child(
                                        Button::new("deactivate")
                                            .outline()
                                            .label(t("settings.deactivateAccount"))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_deactivate(window, cx)
                                            })),
                                    )
                                },
                            ),
                    ),
            )
    }
}

/// The deactivation dialog: what it does, whether to erase messages, and the
/// password; then one more confirmation.
struct DeactivateDialog {
    store: Entity<Store>,
    user: String,
    password: Entity<InputState>,
    erase: bool,
    _observe: Subscription,
}

impl DeactivateDialog {
    fn new(
        store: Entity<Store>,
        user: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let password = ui::secret_input(t("settings.deactivateAccountPassword"), window, cx);
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            user,
            password,
            erase: false,
            _observe: observe,
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        let user = self.user.clone();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let this = this.clone();
            dialog
                .title(tf(
                    "settings.deactivateAccountFinalConfirmTitle",
                    &[("userId", &user)],
                ))
                .description(t("settings.deactivateAccountFinalConfirm"))
                .ok_text(t("settings.deactivateAccountFinalAction"))
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .cancel_text(t("action.cancel"))
                .on_ok(move |_, window, cx| {
                    this.update(cx, |this, cx| this.submit(window, cx));
                    true
                })
        });
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let password = ui::take(&self.password, window, cx);
        let erase_data = self.erase;
        ui::send(
            &self.store,
            cx,
            t("settings.deactivateAccount"),
            |request_id| {
                CoreCommand::Account(AccountCommand::DeactivateAccount {
                    request_id,
                    erase_data,
                    password: (!password.is_empty()).then(|| AuthSecret::new(password)),
                })
            },
        );
    }
}

impl Render for DeactivateDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let working = matches!(
            state.account_management,
            AccountManagementState::Working {
                operation: AccountManagementOperation::DeactivateAccount,
                ..
            }
        );
        let failed = match &state.account_management {
            AccountManagementState::Failed {
                operation: AccountManagementOperation::DeactivateAccount,
                kind,
                ..
            } => Some(uia::failure_text(*kind)),
            _ => None,
        };
        let empty = self.password.read(cx).value().is_empty();
        let this = cx.entity();
        v_flex()
            .gap_3()
            .child(crate::ui::fact(
                t("settings.deactivateAccountTarget"),
                self.user.clone(),
                cx,
            ))
            .child(div().text_sm().child(t("settings.deactivateAccountIntro")))
            .children(
                [
                    "settings.deactivateAccountConsequenceDisable",
                    "settings.deactivateAccountConsequenceRooms",
                    "settings.deactivateAccountConsequenceIdentity",
                    "settings.deactivateAccountConsequenceMessages",
                ]
                .map(|id| crate::ui::muted(format!("• {}", t(id)), cx)),
            )
            .child(ui::switch_row(
                "deactivate-erase",
                t("settings.deactivateAccountDeleteMessages"),
                Some(t("settings.deactivateAccountDeleteMessagesNotice")),
                self.erase,
                move |value, _, cx| {
                    this.update(cx, |this, cx| {
                        this.erase = value;
                        cx.notify();
                    })
                },
                cx,
            ))
            .child(ui::labelled(
                t("settings.deactivateAccountPassword"),
                &self.password,
                working,
            ))
            .when_some(failed, |this, text| {
                this.child(crate::ui::problem(text, cx))
            })
            .child(
                h_flex().justify_end().child(
                    Button::new("deactivate-confirm")
                        .danger()
                        .label(t("settings.deactivateAccountFinalAction"))
                        .loading(working)
                        .disabled(working || empty)
                        .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn avatar_types_are_told_by_extension() {
        assert_eq!(avatar_mime(Path::new("/a/b.PNG")), Some("image/png"));
        assert_eq!(avatar_mime(Path::new("x.jpeg")), Some("image/jpeg"));
        assert_eq!(avatar_mime(Path::new("x.txt")), None);
        assert_eq!(avatar_mime(Path::new("noext")), None);
    }

    #[core::prelude::v1::test]
    fn a_new_password_needs_two_equal_entries() {
        assert_eq!(
            password_problem("", ""),
            Some("settings.changePasswordLabel")
        );
        assert_eq!(
            password_problem("a", "b"),
            Some("settings.changePasswordMismatch")
        );
        assert_eq!(password_problem("a", "a"), None);
    }
}
