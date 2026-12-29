//! One person in a room: profile, direct message, role, moderation, ignore,
//! report, and the security details Core reports about their keys.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        radio::RadioGroup,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AccountCommand, ContactSecurityRequest, CoreCommand, RoomCommand},
    state::{
        ContactDeviceSignature, ContactDevicesStatus, ContactIdentityVerification,
        ContactSecurityLoadState, ContactSecuritySummary, ContactVerificationDirectChat,
        ContactVerificationOffer, RoomManagementOperationKind, RoomManagementOperationState,
        RoomMemberSummary, RoomModerationAction,
    },
};

use super::{
    people::{membership_label, own_user_id, role_label},
    ui::body,
};
use crate::ui::{fact, problem, section};
use crate::{
    avatar,
    i18n::{t, tf},
    sidebar::dispatch,
    store::Store,
};

pub struct MemberPanel {
    store: Entity<Store>,
    room_id: String,
    user_id: String,
    alias: Entity<InputState>,
    editing_alias: bool,
    _subscriptions: Vec<Subscription>,
}

impl MemberPanel {
    pub fn new(
        store: Entity<Store>,
        room_id: String,
        user_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (load, security) = (room_id.clone(), user_id.clone());
        dispatch(&store, cx, "load the members", |request_id| {
            CoreCommand::Room(RoomCommand::LoadRoomSettings {
                request_id,
                room_id: load,
            })
        });
        // Details of someone else's keys; nothing is asked for ourselves.
        if own_user_id(store.read(cx).state()) != Some(user_id.as_str()) {
            dispatch(&store, cx, "check their security", |request_id| {
                CoreCommand::Account(AccountCommand::ContactSecurity {
                    request_id,
                    request: ContactSecurityRequest::Load { user_id: security },
                })
            });
        }
        let alias = crate::ui::text_input("room.aliasInput", window, cx);
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let typing = cx.subscribe_in(&alias, window, |this, input, event, _, cx| match event {
            InputEvent::PressEnter { .. } if !input.update(cx, |input, _| input.is_composing()) => {
                this.save_alias(cx)
            }
            _ => {}
        });
        let release = cx.on_release(|this, cx| {
            dispatch(
                &this.store,
                cx,
                "close the security details",
                |request_id| {
                    CoreCommand::Account(AccountCommand::ContactSecurity {
                        request_id,
                        request: ContactSecurityRequest::Close,
                    })
                },
            );
        });
        Self {
            store,
            room_id,
            user_id,
            alias,
            editing_alias: false,
            _subscriptions: vec![observe, typing, release],
        }
    }

    fn save_alias(&mut self, cx: &mut Context<Self>) {
        let alias = self.alias.read(cx).value().trim().to_owned();
        let user_id = self.user_id.clone();
        dispatch(&self.store, cx, "set the alias", |request_id| {
            CoreCommand::Account(AccountCommand::SetLocalUserAlias {
                request_id,
                user_id,
                alias: Some(alias).filter(|alias| !alias.is_empty()),
            })
        });
        self.editing_alias = false;
        cx.notify();
    }

    fn moderate(&self, action: RoomModerationAction, cx: &mut Context<Self>) {
        let (room_id, target_user_id) = (self.room_id.clone(), self.user_id.clone());
        dispatch(&self.store, cx, "moderate the member", |request_id| {
            CoreCommand::Room(RoomCommand::ModerateRoomMember {
                request_id,
                room_id,
                target_user_id,
                action,
                reason: None,
            })
        });
    }

    fn set_role(
        &self,
        power_level: i64,
        confirm: bool,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (store, room_id, target_user_id) = (
            self.store.clone(),
            self.room_id.clone(),
            self.user_id.clone(),
        );
        let send = move |cx: &mut App| {
            let (room_id, target_user_id) = (room_id.clone(), target_user_id.clone());
            dispatch(&store, cx, "change the role", |request_id| {
                CoreCommand::Room(RoomCommand::UpdateRoomMemberRole {
                    request_id,
                    room_id,
                    target_user_id,
                    power_level,
                })
            });
        };
        if !confirm {
            send(cx);
            return;
        }
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let send = send.clone();
            dialog
                .title(tf("room.memberRoleFor", &[("name", &name)]))
                .ok_text(t("action.continue"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    send(cx);
                    true
                })
        });
    }

    fn confirm_moderation(
        &self,
        action: RoomModerationAction,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        let title = tf(
            if action == RoomModerationAction::Ban {
                "room.banMember"
            } else {
                "room.kickMember"
            },
            &[("name", name)],
        );
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let this = this.clone();
            dialog
                .title(title.clone())
                .ok_text(t(if action == RoomModerationAction::Ban {
                    "room.ban"
                } else {
                    "room.kick"
                }))
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.moderate(action, cx));
                    true
                })
        });
    }

    fn report(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (store, user_id) = (self.store.clone(), self.user_id.clone());
        let view = cx.new(|cx| ReportDialog::new(store, user_id, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(t("context.reportUser"))
                .w(px(420.))
                .on_ok(|_, _, _| false)
                .child(view.clone())
        });
    }

    fn verify(
        &self,
        offer: ContactVerificationDirectChat,
        again: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (store, user_id) = (self.store.clone(), self.user_id.clone());
        let chat = t(match offer {
            ContactVerificationDirectChat::ExistingEncrypted => {
                "people.security.verifyChatExistingEncrypted"
            }
            ContactVerificationDirectChat::ExistingUnencrypted => {
                "people.security.verifyChatExistingUnencrypted"
            }
            ContactVerificationDirectChat::New => "people.security.verifyChatNew",
        });
        let _ = again;
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (store, user_id) = (store.clone(), user_id.clone());
            dialog
                .title(t("people.security.verifyConfirmTitle"))
                .description(format!("{chat}\n\n{}", t("people.security.verifyHow")))
                .ok_text(t("people.security.verifySend"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    let user_id = user_id.clone();
                    dispatch(&store, cx, "start the verification", |request_id| {
                        CoreCommand::Account(AccountCommand::ContactSecurity {
                            request_id,
                            request: ContactSecurityRequest::RequestVerification { user_id },
                        })
                    });
                    true
                })
        });
    }

    fn security(&self, state: &koushi_gpui_bridge::state::AppState, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let contact = &state.contact_security;
        let mut view = section(t("people.security.title"), cx).child(
            div()
                .text_xs()
                .text_color(muted)
                .child(t("people.security.scope")),
        );
        if contact.user_id.as_deref() != Some(self.user_id.as_str()) {
            return view.child(div().text_sm().child(t("people.security.devicesChecking")));
        }
        match (&contact.load, &contact.summary) {
            (ContactSecurityLoadState::Failed { .. }, _) => {
                let user_id = self.user_id.clone();
                let unavailable = t("people.security.devicesUnavailable");
                let explain = t("people.security.devicesUnavailableExplain");
                view.child(
                    div()
                        .text_sm()
                        .child(unavailable.clone())
                        .test_text(unavailable),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(explain.clone())
                        .test_text(explain),
                )
                .child(
                    Button::new("security-retry")
                        .label(t("people.security.retry"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let user_id = user_id.clone();
                            dispatch(&this.store, cx, "check their security", |request_id| {
                                CoreCommand::Account(AccountCommand::ContactSecurity {
                                    request_id,
                                    request: ContactSecurityRequest::Load { user_id },
                                })
                            });
                        })),
                )
            }
            (_, None) => view.child(div().text_sm().child(t("people.security.devicesChecking"))),
            (_, Some(summary)) => {
                view = self.security_summary(view, summary, contact.verification_busy, muted, cx);
                view
            }
        }
    }

    fn security_summary(
        &self,
        view: Div,
        summary: &ContactSecuritySummary,
        busy: bool,
        muted: Hsla,
        cx: &mut Context<Self>,
    ) -> Div {
        let (devices, explain) = match summary.devices {
            ContactDevicesStatus::AllOwnerSigned => (
                "people.security.devicesAllConfirmed",
                "people.security.devicesAllConfirmedExplain",
            ),
            ContactDevicesStatus::SomeNotOwnerSigned => (
                "people.security.devicesSomeUnconfirmed",
                "people.security.devicesSomeUnconfirmedExplain",
            ),
            ContactDevicesStatus::NoDevices => (
                "people.security.devicesNone",
                "people.security.devicesNoneExplain",
            ),
            ContactDevicesStatus::OwnerIdentityMissing => (
                "people.security.devicesNoIdentity",
                "people.security.devicesNoIdentityExplain",
            ),
        };
        let (identity, identity_explain) = match summary.identity {
            ContactIdentityVerification::VerifiedByYou => (
                "people.security.identityVerified",
                "people.security.identityVerifiedExplain",
            ),
            ContactIdentityVerification::NotVerifiedByYou => (
                "people.security.identityNotVerified",
                "people.security.identityNotVerifiedExplain",
            ),
            ContactIdentityVerification::ChangedAfterVerification => (
                "people.security.identityChanged",
                "people.security.identityChangedExplain",
            ),
            ContactIdentityVerification::Unknown => (
                "people.security.identityUnknown",
                "people.security.identityUnknownExplain",
            ),
        };
        let counts = summary.device_counts;
        let again = summary.identity == ContactIdentityVerification::ChangedAfterVerification
            || summary.identity == ContactIdentityVerification::VerifiedByYou;
        view.child(fact(t("people.security.devicesLabel"), t(devices), cx))
            .child(div().text_xs().text_color(muted).child(t(explain)))
            .when(counts.total > 0, |this| {
                this.child(div().text_xs().text_color(muted).child(tf(
                    "people.security.devicesCount",
                    &[
                        ("confirmed", &counts.owner_signed.to_string()),
                        ("total", &counts.total.to_string()),
                    ],
                )))
            })
            .when(counts.owner_signature_invalid > 0, |this| {
                this.child(div().text_xs().text_color(muted).child(tf(
                    "people.security.devicesInvalidCount",
                    &[("count", &counts.owner_signature_invalid.to_string())],
                )))
            })
            .children(
                summary
                    .device_signatures
                    .iter()
                    .enumerate()
                    .map(|(index, sig)| {
                        fact(
                            tf(
                                "people.security.deviceOrdinal",
                                &[("index", &(index + 1).to_string())],
                            ),
                            t(match sig {
                                ContactDeviceSignature::OwnerSigned => {
                                    "people.security.deviceOwnerSigned"
                                }
                                ContactDeviceSignature::NotOwnerSigned => {
                                    "people.security.deviceNotOwnerSigned"
                                }
                                ContactDeviceSignature::OwnerSignatureInvalid => {
                                    "people.security.deviceSignatureInvalid"
                                }
                                ContactDeviceSignature::OwnerIdentityMissing => {
                                    "people.security.deviceNoIdentity"
                                }
                            }),
                            cx,
                        )
                    }),
            )
            .when(counts.total > 0, |this| {
                let how = t("people.security.devicesHowItWorks");
                this.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(how.clone())
                        .test_text(how),
                )
            })
            .when(counts.excluded_dehydrated > 0, |this| {
                let dehydrated = tf(
                    "people.security.devicesDehydratedCount",
                    &[("count", &counts.excluded_dehydrated.to_string())],
                );
                this.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(dehydrated.clone())
                        .test_text(dehydrated),
                )
            })
            .child(fact(t("people.security.identityLabel"), t(identity), cx))
            .child(div().text_xs().text_color(muted).child(t(identity_explain)))
            .child(match summary.verification {
                ContactVerificationOffer::NotOffered => div(),
                ContactVerificationOffer::RequiresYourCrossSigning => div()
                    .text_xs()
                    .text_color(muted)
                    .child(t("people.security.verifyRequiresCrossSigning")),
                ContactVerificationOffer::Offered { direct_chat } => v_flex()
                    .gap_1()
                    .child(
                        Button::new("verify-user")
                            .label(t(if again {
                                "people.security.verifyAgain"
                            } else {
                                "people.security.verifyUser"
                            }))
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.verify(direct_chat, again, window, cx)
                            })),
                    )
                    .when(busy, |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(t("people.security.verifyBusy")),
                        )
                    }),
            })
    }
}

fn member_of<'a>(
    state: &'a koushi_gpui_bridge::state::AppState,
    room_id: &str,
    user_id: &str,
) -> Option<&'a RoomMemberSummary> {
    state
        .room_management
        .settings
        .as_ref()
        .filter(|settings| settings.room_id == room_id)?
        .members
        .iter()
        .find(|member| member.user_id == user_id)
}

/// Core lists only the roles one may assign. When the person's present role
/// is not among them it is shown first, selected: returns how many entries
/// come before Core's list (0 or 1) and the selected index.
fn role_selection(options: &[i64], current: Option<i64>) -> (usize, usize) {
    match options.iter().position(|power| Some(*power) == current) {
        Some(at) => (0, at),
        None => (1, 0),
    }
}

impl Render for MemberPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let member = member_of(&state, &self.room_id, &self.user_id);
        let me = own_user_id(&state) == Some(self.user_id.as_str());
        let profile = state.profile.users.get(&self.user_id);
        let name = member
            .map(|m| m.display_label.clone())
            .or_else(|| {
                profile
                    .map(|p| p.display_label.clone())
                    .filter(|l| !l.is_empty())
            })
            .unwrap_or_else(|| self.user_id.clone());
        let picture = avatar::user_avatar(&state, &self.user_id);
        let permissions = state
            .room_management
            .settings
            .as_ref()
            .filter(|settings| settings.room_id == self.room_id)
            .map(|settings| settings.permissions);
        let ignored = state.profile.ignored_user_ids.contains(&self.user_id);
        let (busy, failed) = match &state.room_management.operation {
            RoomManagementOperationState::Pending {
                room_id, operation, ..
            } if *room_id == self.room_id
                && matches!(
                    operation,
                    RoomManagementOperationKind::Moderation | RoomManagementOperationKind::Roles
                ) =>
            {
                (true, false)
            }
            RoomManagementOperationState::Failed {
                room_id, operation, ..
            } if *room_id == self.room_id
                && matches!(
                    operation,
                    RoomManagementOperationKind::Moderation | RoomManagementOperationKind::Roles
                ) =>
            {
                (false, true)
            }
            _ => (false, false),
        };
        let muted = cx.theme().muted_foreground;
        let (store, user_id) = (self.store.clone(), self.user_id.clone());

        let mut view = body("member-panel").child(
            v_flex()
                .gap_2()
                .items_center()
                .child(avatar::avatar(
                    &self.store,
                    picture.as_ref(),
                    &name,
                    &self.user_id,
                    72.,
                    cx,
                ))
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name.clone()),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(self.user_id.clone()),
                )
                .when_some(
                    member.filter(|m| m.original_display_label != m.display_label),
                    |this, m| {
                        this.child(div().text_xs().text_color(muted).child(tf(
                            "room.memberOriginalName",
                            &[("name", &m.original_display_label)],
                        )))
                    },
                ),
        );

        if !me {
            let dm_user = user_id.clone();
            let dm_store = store.clone();
            let dm_name = name.to_string();
            view = view.child(
                h_flex().flex_wrap().gap_2().child(
                    Button::new("member-message")
                        .primary()
                        .label(t("people.sendMessage"))
                        .on_click(move |_, _, cx| {
                            crate::direct_message::start(
                                &dm_store,
                                dm_user.clone(),
                                dm_name.clone(),
                                cx,
                            );
                        }),
                ),
            );
        }

        if let Some(member) = member {
            let (current, options) = (member.power_level, member.role_options.clone());
            let can_roles = permissions.is_some_and(|p| p.can_edit_roles)
                && !me
                && member.power_level.is_some()
                && !options.is_empty();
            let (lead, selected) = role_selection(
                &options.iter().map(|o| o.power_level).collect::<Vec<_>>(),
                current,
            );
            let selected = Some(selected);
            let role_name = name.clone();
            view = view.child(
                section(t("room.memberRole"), cx)
                    .child(fact(
                        t("people.membership"),
                        membership_label(member.membership),
                        cx,
                    ))
                    .child(if can_roles {
                        RadioGroup::new("member-role")
                            .children(
                                (lead == 1)
                                    .then(|| role_label(member.role))
                                    .into_iter()
                                    .chain(options.iter().map(|o| role_label(o.role))),
                            )
                            .selected_index(selected)
                            .disabled(busy)
                            .on_change({
                                let options = options.clone();
                                cx.listener(move |this, index: &usize, window, cx| {
                                    let Some(at) = index.checked_sub(lead) else {
                                        return;
                                    };
                                    let option = &options[at];
                                    this.set_role(
                                        option.power_level,
                                        option.requires_confirmation,
                                        role_name.clone(),
                                        window,
                                        cx,
                                    )
                                })
                            })
                            .into_any_element()
                    } else {
                        fact(t("room.memberRole"), role_label(member.role), cx).into_any_element()
                    }),
            );
        }

        // Local alias.
        view = view.child(
            section(t("people.setAlias"), cx).child(if self.editing_alias {
                v_flex()
                    .gap_2()
                    .child(Input::new(&self.alias))
                    .child(
                        h_flex().justify_end().child(
                            Button::new("alias-done")
                                .label(t("action.done"))
                                .on_click(cx.listener(|this, _, _, cx| this.save_alias(cx))),
                        ),
                    )
                    .into_any_element()
            } else {
                let current = member
                    .filter(|m| m.original_display_label != m.display_label)
                    .map(|m| m.display_label.clone())
                    .unwrap_or_default();
                Button::new("alias-edit")
                    .label(t("people.setAlias"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let current = current.clone();
                        this.alias
                            .update(cx, |input, cx| input.set_value(current, window, cx));
                        this.editing_alias = true;
                        this.alias.update(cx, |input, cx| input.focus(window, cx));
                        cx.notify();
                    }))
                    .into_any_element()
            }),
        );

        if !me {
            view = view.child(self.security(&state, cx));
            let ignore_user = user_id.clone();
            let ignore_store = store.clone();
            let kick_name = name.clone();
            let ban_name = name.clone();
            // Core's snapshot lists only people still in or invited to the
            // room; someone missing from it has left or been banned.
            let gone = member.is_none();
            let (can_kick, can_ban) = permissions
                .map(|p| (p.can_kick, p.can_ban))
                .unwrap_or_default();
            view = view.child(
                section(t("people.memberActions"), cx)
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("member-ignore")
                                    .label(t(if ignored {
                                        "context.unignoreUser"
                                    } else {
                                        "context.ignoreUser"
                                    }))
                                    .on_click(move |_, _, cx| {
                                        let user_id = ignore_user.clone();
                                        if ignored {
                                            dispatch(
                                                &ignore_store,
                                                cx,
                                                "unignore the user",
                                                |request_id| {
                                                    CoreCommand::Account(
                                                        AccountCommand::UnignoreUser {
                                                            request_id,
                                                            user_id,
                                                        },
                                                    )
                                                },
                                            );
                                        } else {
                                            dispatch(
                                                &ignore_store,
                                                cx,
                                                "ignore the user",
                                                |request_id| {
                                                    CoreCommand::Account(
                                                        AccountCommand::IgnoreUser {
                                                            request_id,
                                                            user_id,
                                                        },
                                                    )
                                                },
                                            );
                                        }
                                    }),
                            )
                            .child(
                                Button::new("member-report")
                                    .label(t("context.reportUser"))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.report(window, cx)),
                                    ),
                            )
                            .when(gone && can_ban, |this| {
                                this.child(
                                    Button::new("member-unban")
                                        .label(tf("room.unbanMember", &[("name", &name)]))
                                        .disabled(busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.moderate(RoomModerationAction::Unban, cx)
                                        })),
                                )
                            })
                            .when(!gone && can_kick, |this| {
                                this.child(
                                    Button::new("member-kick")
                                        .danger()
                                        .label(tf("room.kickMember", &[("name", &name)]))
                                        .disabled(busy)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.confirm_moderation(
                                                RoomModerationAction::Kick,
                                                &kick_name,
                                                window,
                                                cx,
                                            )
                                        })),
                                )
                            })
                            .when(!gone && can_ban, |this| {
                                this.child(
                                    Button::new("member-ban")
                                        .danger()
                                        .label(tf("room.banMember", &[("name", &name)]))
                                        .disabled(busy)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.confirm_moderation(
                                                RoomModerationAction::Ban,
                                                &ban_name,
                                                window,
                                                cx,
                                            )
                                        })),
                                )
                            }),
                    )
                    .when(failed, |this| {
                        this.child(problem(t("room.operationFailed"), cx))
                    }),
            );
        }
        let _ = window;
        view
    }
}

/// Asks for an optional reason, then reports the person to the homeserver.
struct ReportDialog {
    store: Entity<Store>,
    user_id: String,
    reason: Entity<InputState>,
    focus_pending: bool,
    _subscriptions: Vec<Subscription>,
}

impl ReportDialog {
    fn new(
        store: Entity<Store>,
        user_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let reason = crate::ui::text_input("action.report", window, cx);
        let typing = cx.subscribe_in(&reason, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && !input.update(cx, |input, _| input.is_composing())
            {
                this.submit(window, cx);
            }
        });
        Self {
            store,
            user_id,
            reason,
            focus_pending: true,
            _subscriptions: vec![typing],
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reason = self.reason.read(cx).value().trim().to_owned();
        let user_id = self.user_id.clone();
        dispatch(&self.store, cx, "report the user", |request_id| {
            CoreCommand::Account(AccountCommand::ReportUser {
                request_id,
                user_id,
                reason,
            })
        });
        crate::ui::close_dialog(window, cx);
    }
}

#[cfg(test)]
mod tests {
    #[core::prelude::v1::test]
    fn every_area_three_contact_security_id_exists_in_all_languages() {
        for id in [
            "people.security.devicesDehydratedCount",
            "people.security.devicesHowItWorks",
            "people.security.devicesUnavailableExplain",
        ] {
            crate::i18n::assert_in_every_catalogue(id);
        }
    }
}

impl Render for ReportDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            self.reason.update(cx, |input, cx| input.focus(window, cx));
        }
        v_flex()
            .w_full()
            .gap_4()
            .child(Input::new(&self.reason))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("report-cancel")
                            .label(t("action.cancel"))
                            .on_click(|_, window, cx| crate::ui::close_dialog(window, cx)),
                    )
                    .child(
                        Button::new("report-send")
                            .danger()
                            .label(t("action.report"))
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    #[core::prelude::v1::test]
    fn the_present_role_leads_when_core_does_not_list_it() {
        assert_eq!(super::role_selection(&[50, 0], Some(0)), (0, 1));
        assert_eq!(super::role_selection(&[50], Some(0)), (1, 0));
        assert_eq!(super::role_selection(&[], None), (1, 0));
    }
}
