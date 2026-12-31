//! Profile, ignored users, password, deactivation and signing out.

use gpui_kit::{
    base::TestTextExt as _,
    component::{
        Disableable as _, Icon, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        input::{Input, InputContentType, InputState},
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

use super::{ui, uia};
use crate::picture::Picture;
use crate::{
    avatar,
    i18n::{t, tf},
    store::Store,
};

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

/// The address of the homeserver's account page, when Core has one that may
/// be opened.
pub(crate) fn account_url(state: &koushi_gpui_bridge::state::AppState) -> Option<String> {
    state
        .account_management_url
        .as_ref()
        .map(|url| (**url).to_owned())
        .filter(|url| crate::row::body::is_openable(url))
}

/// "Manage account & devices": opens the page in the browser.
pub(crate) fn manage_account_button(id: &'static str, url: String) -> Button {
    Button::new(id)
        .outline()
        .small()
        .icon(Icon::empty().path("icons/external-link.svg"))
        .label(t("settings.manageAccount"))
        .tooltip(t("settings.manageAccountHint"))
        .on_click(move |_, _, cx| cx.open_url(&url))
}

pub struct AccountPage {
    store: Entity<Store>,
    name: Entity<InputState>,
    initial_name: String,
    new_password: Entity<InputState>,
    confirm_password: Entity<InputState>,
    password_error: Option<SharedString>,
    avatar_error: bool,
    show_password: bool,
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
        let name = ui::text_input("settings.profileDisplayNamePlaceholder", window, cx);
        name.update(cx, |input, cx| {
            input.set_value(initial_name.clone(), window, cx)
        });
        let new_password = ui::secret_input("settings.changePasswordLabel", window, cx);
        let confirm_password = ui::secret_input("settings.changePasswordConfirm", window, cx);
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
            show_password: false,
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
        crate::picture::choose(window, cx, |this, picture, cx| match picture {
            Some(Picture {
                mime_type, bytes, ..
            }) => {
                ui::send(&this.store, cx, t("settings.profileAvatar"), |request_id| {
                    CoreCommand::Account(AccountCommand::SetAvatar {
                        request_id,
                        request: SetAvatarRequest { mime_type, bytes },
                    })
                });
            }
            None => {
                this.avatar_error = true;
                cx.notify();
            }
        });
    }

    fn remove_avatar(&mut self, cx: &mut Context<Self>) {
        self.avatar_error = false;
        ui::send(&self.store, cx, t("imagePacks.removeImage"), |request_id| {
            CoreCommand::Account(AccountCommand::RemoveAvatar { request_id })
        });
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
        self.show_password = false;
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

    fn close_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        ui::take(&self.new_password, window, cx);
        ui::take(&self.confirm_password, window, cx);
        self.password_error = None;
        self.show_password = false;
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

impl Render for AccountPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let user = match &state.session {
            SessionState::Ready(info) | SessionState::Locked(info) => info.user_id.clone(),
            _ => String::new(),
        };
        let saving_name = matches!(
            state.profile.update,
            ProfileUpdateState::SettingDisplayName { .. }
        );
        let saving_avatar = matches!(
            state.profile.update,
            ProfileUpdateState::SettingAvatar { .. }
        );
        let profile_busy = !matches!(state.profile.update, ProfileUpdateState::Idle);
        let has_avatar = state.profile.own.avatar.is_some();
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
        let deactivated = matches!(
            management,
            AccountManagementState::Succeeded {
                operation: AccountManagementOperation::DeactivateAccount,
                ..
            }
        );
        let ignored: Vec<String> = state.profile.ignored_user_ids.iter().cloned().collect();
        let ignoring = matches!(
            state.profile.ignored_user_update,
            IgnoredUserUpdateState::Saving { .. }
        );

        let deactivate_capability = capabilities.deactivate_account;
        let show_password = self.show_password;
        let manage_url = account_url(&state);
        let uia_waiting = matches!(management, AccountManagementState::AwaitingUia { .. });
        v_flex()
            .gap_5()
            .child(
                ui::section(t("settings.profile"), cx)
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_3()
                            .items_start()
                            .child(div().flex_none().child(picture))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_2()
                                    .child(ui::field_name(t("settings.profileDisplayName"), cx))
                                    .child(Input::new(&self.name).disabled(saving_name))
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .flex_wrap()
                                            .child(
                                                Button::new("save-name")
                                                    .outline()
                                                    .small()
                                                    .icon(Icon::empty().path("icons/check.svg"))
                                                    .label(if saving_name {
                                                        t("settings.profileSavingDisplayName")
                                                    } else {
                                                        t("settings.profileUpdate")
                                                    })
                                                    .loading(saving_name)
                                                    .disabled(unchanged || profile_busy)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.save_name(cx)
                                                    })),
                                            )
                                            .child(
                                                Button::new("avatar-upload")
                                                    .outline()
                                                    .small()
                                                    .icon(Icon::empty().path("icons/image.svg"))
                                                    .label(if saving_avatar {
                                                        t("settings.profileSavingAvatar")
                                                    } else {
                                                        t("settings.profileUploadAvatar")
                                                    })
                                                    .loading(saving_avatar)
                                                    .disabled(profile_busy)
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.choose_avatar(window, cx)
                                                        },
                                                    )),
                                            )
                                            // Ours, not the shipped client's: Core can remove
                                            // the avatar, so the page offers it.
                                            .when(has_avatar, |this| {
                                                this.child(
                                                    Button::new("avatar-remove")
                                                        .outline()
                                                        .small()
                                                        .label(t("imagePacks.removeImage"))
                                                        .disabled(profile_busy)
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.remove_avatar(cx)
                                                        })),
                                                )
                                            }),
                                    ),
                            ),
                    )
                    .when(self.avatar_error, |this| {
                        this.child(crate::ui::problem(
                            t("settings.accountManagementFailed"),
                            cx,
                        ))
                    }),
            )
            .child(
                ui::section(t("settings.accountManagement"), cx)
                    .gap_3()
                    .when(uia_waiting, |this| this.child(self.uia.clone()))
                    .when_some(manage_url, |this, url| {
                        this.child(
                            v_flex()
                                .gap_1()
                                .child(h_flex().child(manage_account_button("manage-account", url)))
                                .child(crate::ui::muted(t("settings.manageAccountHint"), cx)),
                        )
                    })
                    .when(!show_password, |this| {
                        this.child(
                            h_flex().child(
                                Button::new("show-change-password")
                                    .outline()
                                    .small()
                                    .icon(Icon::empty().path("icons/key-round.svg"))
                                    .label(t("settings.changePassword"))
                                    .disabled(
                                        capabilities.change_password != CapabilityState::Enabled
                                            || password_busy,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_password = true;
                                        cx.notify();
                                    })),
                            ),
                        )
                    })
                    .when(show_password, |this| {
                        this.child(
                            v_flex()
                                .gap_2()
                                .child(
                                    Input::new(&self.new_password)
                                        .content_type(InputContentType::NewPassword)
                                        .disabled(password_busy),
                                )
                                .child(
                                    Input::new(&self.confirm_password)
                                        .content_type(InputContentType::NewPassword)
                                        .disabled(password_busy),
                                )
                                .when_some(self.password_error.clone(), |this, text| {
                                    this.child(crate::ui::problem(text, cx))
                                })
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .flex_wrap()
                                        .child(
                                            Button::new("cancel-change-password")
                                                .outline()
                                                .small()
                                                .label(t("action.cancel"))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.close_password(window, cx)
                                                })),
                                        )
                                        .child(
                                            Button::new("change-password")
                                                .primary()
                                                .small()
                                                .label(t("settings.changePassword"))
                                                .loading(password_busy)
                                                .disabled(password_busy)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.change_password(window, cx)
                                                })),
                                        ),
                                ),
                        )
                    })
                    .when_some(password_status, |this, (text, failed)| {
                        this.child(if failed {
                            crate::ui::problem(text, cx)
                        } else {
                            crate::ui::muted(text, cx)
                        })
                    })
                    .when(deactivated, |this| {
                        let text = t("settings.accountDeactivated");
                        this.child(
                            crate::ui::muted(text.clone(), cx)
                                .id("deactivate-success")
                                .test_support()
                                .test_text(text),
                        )
                    }),
            )
            .when(deactivate_capability != CapabilityState::Disabled, |this| {
                this.child(
                    ui::danger_zone(t("settings.dangerZone"), cx)
                        .child(crate::ui::muted(
                            tf("settings.deactivateAccountEntryHint", &[("userId", &user)]),
                            cx,
                        ))
                        .child(
                            Button::new("deactivate")
                                .danger()
                                .small()
                                .icon(Icon::empty().path("icons/shield-alert.svg"))
                                .label(t("settings.deactivateAccount"))
                                .disabled(deactivate_capability != CapabilityState::Enabled)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_deactivate(window, cx)
                                })),
                        ),
                )
            })
            .when(!ignored.is_empty(), |this| {
                // The shipped settings have no ignored-users list and the
                // catalogue no text for one, so it only shows when there is
                // somebody to unignore, as plain rows with the shipped
                // "Unignore" action.
                this.child(
                    v_flex()
                        .w_full()
                        .gap_2()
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
            })
            .child(self.packs.clone())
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
        let password = ui::secret_input("settings.deactivateAccountPassword", window, cx);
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
