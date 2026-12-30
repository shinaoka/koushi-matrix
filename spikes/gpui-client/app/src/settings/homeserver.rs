//! What the homeserver sends for every device of the account: which kinds of
//! message notify, the keywords, and the e-mail digest. Every value is a read
//! of the server through Core; a switch moves only after Core confirms, so a
//! refused change never looks saved.

use gpui_kit::{
    base::TestTextExt as _,
    component::{
        Disableable as _, IconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::{AccountCommand, AccountNotificationsRequest, CoreCommand},
    state::{
        AccountNotificationsFailureKind, AccountNotificationsLoadState,
        AccountNotificationsOperation, AccountNotificationsOperationState,
        AccountNotificationsState, AuthSecret, IdentityResetAuthRequest, NotificationCategory,
        NotificationCategoryState, NotificationEmailManagement, ServerEmailDelivery,
    },
};

use super::ui;
use crate::{
    i18n::{self, t, tf},
    store::Store,
};

const CATEGORIES: [(NotificationCategory, &str); 4] = [
    (
        NotificationCategory::DirectMessages,
        "settings.notificationCategoryDirectMessages",
    ),
    (
        NotificationCategory::GroupMessages,
        "settings.notificationCategoryGroupMessages",
    ),
    (
        NotificationCategory::MentionsAndReplies,
        "settings.notificationCategoryMentions",
    ),
    (
        NotificationCategory::Invites,
        "settings.notificationCategoryInvites",
    ),
];

/// The catalogue id of a failure, as the shipped client words it.
pub(crate) fn failure_id(kind: AccountNotificationsFailureKind) -> &'static str {
    use AccountNotificationsFailureKind as K;
    match kind {
        K::Unsupported => "settings.notificationFailureUnsupported",
        K::EmailInUse => "settings.notificationFailureEmailInUse",
        K::EmailDenied => "settings.notificationFailureEmailDenied",
        K::InvalidEmail => "settings.notificationFailureInvalidEmail",
        K::EmailNotVerified => "settings.notificationFailureEmailNotVerified",
        K::EmailNotRegistered => "settings.notificationFailureEmailNotRegistered",
        K::AuthRejected => "settings.notificationFailureAuthRejected",
        K::Forbidden => "settings.notificationFailureForbidden",
        K::RateLimited => "settings.notificationFailureRateLimited",
        K::Network => "settings.notificationFailureNetwork",
        K::Server | K::SessionRequired => "settings.notificationFailureServer",
        K::EmptyPattern => "settings.notificationKeywordErrorEmpty",
        K::PatternTooLong => "settings.notificationKeywordErrorTooLong",
        K::Duplicate => "settings.notificationKeywordErrorDuplicate",
        K::LimitReached => "settings.notificationKeywordErrorLimit",
        K::UnknownRule => "settings.notificationKeywordErrorUnknownRule",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Category,
    Keyword,
    Email,
}

fn kind_of(operation: &AccountNotificationsOperation) -> Kind {
    use AccountNotificationsOperation as O;
    match operation {
        O::SetCategory { .. } | O::SetAccountPush { .. } => Kind::Category,
        O::AddNotificationKeyword { .. } | O::RemoveNotificationKeyword { .. } => Kind::Keyword,
        _ => Kind::Email,
    }
}

fn busy(state: &AccountNotificationsState) -> bool {
    matches!(
        state.operation,
        AccountNotificationsOperationState::Working { .. }
            | AccountNotificationsOperationState::AwaitingUia { .. }
    )
}

/// The failure of the last operation of `kind`, if that is what last happened.
fn failure_of(
    state: &AccountNotificationsState,
    kind: Kind,
) -> Option<AccountNotificationsFailureKind> {
    match &state.operation {
        AccountNotificationsOperationState::Failed {
            operation,
            failure_kind,
            ..
        } if kind_of(operation) == kind => Some(*failure_kind),
        _ => None,
    }
}

pub struct HomeserverPage {
    store: Entity<Store>,
    keyword: Entity<InputState>,
    keyword_error: Option<SharedString>,
    address: Entity<InputState>,
    adding_address: bool,
    email_why_open: bool,
    chosen_address: Option<String>,
    password: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl HomeserverPage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let keyword = ui::text_input("settings.notificationKeywordAdd", window, cx);
        let address = ui::text_input("settings.emailAddressLabel", window, cx);
        let password = ui::secret_input("auth.password", window, cx);
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let typing = ui::watch_input(
            &keyword,
            window,
            cx,
            |this, _| this.keyword_error = None,
            |this, window, cx| this.add_keyword(window, cx),
        );
        let address_typing = ui::watch_input(
            &address,
            window,
            cx,
            |_, _| {},
            |this, window, cx| this.request_token(window, cx),
        );
        let password_typing = ui::watch_input(
            &password,
            window,
            cx,
            |_, _| {},
            |this, window, cx| this.submit_password(window, cx),
        );
        Self {
            store,
            keyword,
            keyword_error: None,
            address,
            adding_address: false,
            email_why_open: false,
            chosen_address: None,
            password,
            _subscriptions: vec![observe, typing, address_typing, password_typing],
        }
    }

    fn state(&self, cx: &App) -> AccountNotificationsState {
        self.store.read(cx).state().account_notifications.clone()
    }

    fn request(
        &self,
        cx: &mut App,
        request: AccountNotificationsRequest,
    ) -> koushi_gpui_bridge::protocol::RequestId {
        ui::send(
            &self.store,
            cx,
            t("settings.notifications"),
            move |request_id| {
                CoreCommand::Account(AccountCommand::AccountNotifications {
                    request_id,
                    request,
                })
            },
        )
    }

    /// Reads the account's settings from the server; changes nothing.
    pub fn load(&self, cx: &mut App) {
        self.request(cx, AccountNotificationsRequest::Load);
    }

    fn add_keyword(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state(cx);
        let draft = self.keyword.read(cx).value().to_string();
        let existing = state
            .snapshot
            .as_ref()
            .map(|s| s.keywords.as_slice())
            .unwrap_or_default();
        // The same refusals Core makes, before a request is spent on them.
        match koushi_gpui_bridge::state::normalize_notification_keyword(&draft, existing) {
            Ok(pattern) => {
                self.keyword
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.keyword_error = None;
                self.request(cx, AccountNotificationsRequest::AddKeyword { pattern });
            }
            Err(kind) => self.keyword_error = Some(t(failure_id(kind))),
        }
        cx.notify();
    }

    fn request_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.address.read(cx).value().to_string();
        let Some(address) = koushi_gpui_bridge::state::normalize_notification_email(&text) else {
            self.keyword_error = None;
            return;
        };
        self.address
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.adding_address = false;
        self.request(
            cx,
            AccountNotificationsRequest::RequestEmailToken {
                address,
                lang: i18n::language_tag().to_string(),
            },
        );
        cx.notify();
    }

    fn submit_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let AccountNotificationsOperationState::AwaitingUia { flow_id, .. } =
            self.state(cx).operation
        else {
            return;
        };
        let password = ui::take(&self.password, window, cx);
        if password.is_empty() {
            return;
        }
        self.request(
            cx,
            AccountNotificationsRequest::SubmitUia {
                flow_id,
                auth: IdentityResetAuthRequest::UiaaPassword {
                    password: AuthSecret::new(password),
                },
            },
        );
    }

    fn categories(&self, state: &AccountNotificationsState, cx: &mut Context<Self>) -> Div {
        let busy = busy(state);
        let mut section = crate::ui::section(t("settings.notificationCategories"), cx)
            .gap_3()
            .child(crate::ui::muted(
                t("settings.notificationCategoriesDescription"),
                cx,
            ));
        let Some(snapshot) = &state.snapshot else {
            return section;
        };
        if !snapshot.account_push_enabled {
            section = section.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(crate::ui::muted(t("settings.notificationAccountMuted"), cx))
                    .child(
                        Button::new("account-unmute")
                            .small()
                            .outline()
                            .disabled(busy)
                            .label(t("settings.notificationAccountUnmute"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.request(
                                    cx,
                                    AccountNotificationsRequest::SetAccountPush { enabled: true },
                                );
                            })),
                    ),
            );
        }
        for (ix, (category, label)) in CATEGORIES.into_iter().enumerate() {
            let value = snapshot.categories.get(category);
            let pending = matches!(
                &state.operation,
                AccountNotificationsOperationState::Working {
                    operation: AccountNotificationsOperation::SetCategory { category: c, .. },
                    ..
                } if *c == category
            );
            let description = match value {
                _ if pending => Some(t("settings.saving")),
                NotificationCategoryState::Mixed => Some(t("settings.notificationCategoryMixed")),
                NotificationCategoryState::Unavailable => {
                    Some(t("settings.notificationCategoryUnavailable"))
                }
                _ => None,
            };
            let on = value == NotificationCategoryState::On;
            let this = cx.entity();
            section = section.child(ui::switch_row_when(
                ("notify-category", ix),
                t(label),
                description,
                on,
                busy || value == NotificationCategoryState::Unavailable,
                move |enabled, _, cx| {
                    this.update(cx, |this, cx| {
                        this.request(
                            cx,
                            AccountNotificationsRequest::SetCategory { category, enabled },
                        );
                    })
                },
                cx,
            ));
        }
        if snapshot.categories.group_messages != NotificationCategoryState::On {
            section = section.child(crate::ui::muted(
                t(if snapshot.encrypted_event_push {
                    "settings.notificationEncryptedEventPushCaveat"
                } else {
                    "settings.notificationEncryptedMentionsCaveat"
                }),
                cx,
            ));
        }
        if let Some(kind) = failure_of(state, Kind::Category) {
            section = section.child(crate::ui::problem(t(failure_id(kind)), cx));
        }
        section
    }

    fn keywords(&self, state: &AccountNotificationsState, cx: &mut Context<Self>) -> Div {
        let Some(snapshot) = &state.snapshot else {
            return div();
        };
        let working = matches!(
            &state.operation,
            AccountNotificationsOperationState::Working { operation, .. }
                if kind_of(operation) == Kind::Keyword
        );
        let rows = snapshot.keywords.iter().enumerate().map(|(ix, rule)| {
            let (rule_id, pattern) = (rule.rule_id.clone(), rule.pattern.clone());
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().child(pattern.clone()))
                        .when(!rule.enabled, |this| {
                            this.child(crate::ui::muted(
                                t("settings.notificationKeywordDisabled"),
                                cx,
                            ))
                        }),
                )
                .child(
                    Button::new(("keyword-remove", ix))
                        .small()
                        .ghost()
                        .disabled(working)
                        .label(t("settings.notificationDeliverySinkRemove"))
                        .accessibility_label(tf(
                            "settings.notificationKeywordRemove",
                            &[("keyword", &pattern)],
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.request(
                                cx,
                                AccountNotificationsRequest::RemoveKeyword {
                                    rule_id: rule_id.clone(),
                                },
                            );
                        })),
                )
        });
        let error = self
            .keyword_error
            .clone()
            .or_else(|| failure_of(state, Kind::Keyword).map(|k| t(failure_id(k))));
        crate::ui::section(t("settings.notificationKeywordHeading"), cx)
            .gap_2()
            .children(rows)
            .when(snapshot.keywords.is_empty(), |this| {
                this.child(crate::ui::muted(t("settings.notificationKeywordEmpty"), cx))
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.keyword).disabled(working)),
                    )
                    .child(
                        Button::new("keyword-add")
                            .small()
                            .disabled(working)
                            .label(t("action.add"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.add_keyword(window, cx)),
                            ),
                    ),
            )
            .when_some(error, |this, text| this.child(crate::ui::problem(text, cx)))
            .child(crate::ui::muted(t("settings.notificationKeywordHint"), cx))
    }

    fn email(&self, state: &AccountNotificationsState, cx: &mut Context<Self>) -> Div {
        let mut section = crate::ui::section(t("settings.emailNotifications"), cx)
            .gap_3()
            .child(crate::ui::muted(
                t("settings.emailNotificationsDescription"),
                cx,
            ))
            .child(crate::ui::muted(
                t("settings.emailNotificationsServerSupport"),
                cx,
            ));
        let Some(snapshot) = &state.snapshot else {
            return section;
        };
        let busy = busy(state);
        if snapshot.server_email_delivery == ServerEmailDelivery::KnownUnavailable {
            section = section.child(crate::ui::problem(
                t("settings.emailNotificationsServerUnavailable"),
                cx,
            ));
        }
        let verified = &snapshot.emails;
        let active: Vec<_> = verified.iter().filter(|e| e.notifications_active).collect();
        let on = snapshot.email_notifications_active();
        let target = self
            .chosen_address
            .as_ref()
            .filter(|a| verified.iter().any(|e| &e.address == *a))
            .cloned()
            .or_else(|| active.first().map(|e| e.address.clone()))
            .or_else(|| verified.first().map(|e| e.address.clone()));
        let management = snapshot.email_management;
        let description = if on {
            if !active.is_empty() && verified.len() > 1 {
                t("settings.emailNotificationsOn")
            } else if !active.is_empty() {
                let list = active
                    .iter()
                    .map(|e| e.address.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                tf(
                    "settings.emailNotificationsSendingTo",
                    &[("address", &list)],
                )
            } else {
                t("settings.emailNotificationsUnverifiedTarget")
            }
        } else if target.is_some() {
            t("settings.emailNotificationsOff")
        } else if management == NotificationEmailManagement::Available {
            t("settings.emailNotificationsNeedsEmail")
        } else {
            t("settings.emailNotificationsNeedsRegisteredEmail")
        };
        let this = cx.entity();
        let switch_target = target.clone();
        section = section.child(ui::switch_row_when(
            "email-notifications",
            t("settings.emailNotificationsToggle"),
            Some(description),
            on,
            busy || (!on && target.is_none()),
            move |enabled, _, cx| {
                let target = switch_target.clone();
                this.update(cx, |this, cx| {
                    if !enabled {
                        this.request(cx, AccountNotificationsRequest::DisableEmailNotifications);
                    } else if let Some(address) = target {
                        this.request(
                            cx,
                            AccountNotificationsRequest::EnableEmailNotifications {
                                address,
                                lang: i18n::language_tag().to_string(),
                            },
                        );
                    }
                })
            },
            cx,
        ));
        if snapshot.unverified_email_pusher_count > 0 {
            section = section.child(crate::ui::muted(
                tf(
                    "settings.emailNotificationsUnverifiedPushers",
                    &[("count", &snapshot.unverified_email_pusher_count.to_string())],
                ),
                cx,
            ));
        }
        if verified.len() > 1 {
            let chips = verified.iter().enumerate().map(|(ix, email)| {
                let address = email.address.clone();
                let selected = target.as_deref() == Some(address.as_str());
                let button = Button::new(("email-target", ix))
                    .small()
                    .disabled(busy)
                    .label(address.clone());
                let button = if selected {
                    button.primary()
                } else {
                    button.outline()
                };
                button.on_click(cx.listener(move |this, _, _, cx| {
                    this.chosen_address = Some(address.clone());
                    if on {
                        this.request(
                            cx,
                            AccountNotificationsRequest::EnableEmailNotifications {
                                address: address.clone(),
                                lang: i18n::language_tag().to_string(),
                            },
                        );
                    }
                    cx.notify();
                }))
            });
            section = section.child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .child(t("settings.emailNotificationsTarget")),
                    )
                    .child(h_flex().flex_wrap().gap_1().children(chips)),
            );
        }
        // Registered addresses.
        section = section.child(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(t("settings.emailRegisteredHeading")),
                )
                .when(!verified.is_empty(), |this| {
                    this.child(crate::ui::muted(
                        t("settings.emailRegisteredDescription"),
                        cx,
                    ))
                })
                .children(verified.iter().map(|email| {
                    crate::ui::fact(
                        email.address.clone(),
                        t(if email.notifications_active {
                            "settings.emailVerifiedActive"
                        } else {
                            "settings.emailVerified"
                        }),
                        cx,
                    )
                }))
                .when(verified.is_empty(), |this| {
                    this.child(crate::ui::muted(t("settings.emailRegisteredNone"), cx))
                })
                .when(!verified.is_empty(), |this| {
                    let open = self.email_why_open;
                    let summary = t("settings.emailWhyShown");
                    let detail = t("settings.emailWhyShownDetail");
                    this.child(
                        v_flex()
                            .gap_1()
                            .child(
                                h_flex().child(
                                    Button::new("email-why-shown")
                                        .ghost()
                                        .xsmall()
                                        .icon(if open {
                                            IconName::ChevronDown
                                        } else {
                                            IconName::ChevronRight
                                        })
                                        .label(summary.clone())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.email_why_open = !this.email_why_open;
                                            cx.notify();
                                        }))
                                        .test_text(summary),
                                ),
                            )
                            .when(open, |this| {
                                this.child(
                                    crate::ui::muted(detail.clone(), cx)
                                        .id("email-why-shown-detail")
                                        .test_support()
                                        .test_text(detail),
                                )
                            }),
                    )
                }),
        );
        match management {
            NotificationEmailManagement::DelegatedToAccountManagement => {
                section = section.child(crate::ui::muted(t("settings.emailManagedByAccount"), cx));
            }
            NotificationEmailManagement::Unsupported => {
                section = section.child(crate::ui::muted(t("settings.emailUnsupported"), cx));
                if !verified.is_empty() {
                    section =
                        section.child(crate::ui::muted(t("settings.emailUnsupportedExisting"), cx));
                }
            }
            NotificationEmailManagement::Available => {
                section = section.child(self.add_email(state, busy, cx));
            }
        }
        if matches!(
            &state.operation,
            AccountNotificationsOperationState::Working { operation, .. }
                if kind_of(operation) == Kind::Email
        ) {
            section = section.child(crate::ui::muted(t("settings.saving"), cx));
        }
        if let Some(kind) = failure_of(state, Kind::Email) {
            section = section.child(crate::ui::problem(t(failure_id(kind)), cx));
        }
        section
    }

    /// Adding an address, and confirming the one that is waiting for its link.
    fn add_email(
        &self,
        state: &AccountNotificationsState,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let verified = state.snapshot.as_ref().map_or(0, |s| s.emails.len());
        if let Some(pending) = &state.pending_email {
            let awaiting = matches!(
                &state.operation,
                AccountNotificationsOperationState::AwaitingUia {
                    operation: AccountNotificationsOperation::ConfirmEmail,
                    ..
                }
            );
            return v_flex()
                .gap_2()
                .child(div().text_sm().child(tf(
                    "settings.emailPending",
                    &[("address", &pending.address)],
                )))
                .when(pending.resend_count > 0, |this| {
                    this.child(crate::ui::muted(t("settings.emailResent"), cx))
                })
                .child(if awaiting {
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(
                            Input::new(&self.password).content_type(
                                gpui_kit::component::input::InputContentType::Password,
                            ),
                        ))
                        .child(
                            Button::new("email-uia")
                                .small()
                                .primary()
                                .label(t("action.continue"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_password(window, cx)
                                })),
                        )
                } else {
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            Button::new("email-cancel")
                                .small()
                                .outline()
                                .disabled(busy)
                                .label(t("action.cancel"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.request(
                                        cx,
                                        AccountNotificationsRequest::CancelPendingEmail,
                                    );
                                })),
                        )
                        .child(
                            Button::new("email-resend")
                                .small()
                                .outline()
                                .disabled(busy)
                                .label(t("settings.emailResend"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.request(cx, AccountNotificationsRequest::ResendEmailToken);
                                })),
                        )
                        .child(
                            Button::new("email-confirm")
                                .small()
                                .primary()
                                .disabled(busy)
                                .label(t("settings.emailConfirm"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.request(cx, AccountNotificationsRequest::ConfirmEmail);
                                })),
                        )
                });
        }
        if !self.adding_address {
            return h_flex().child(
                Button::new("email-add")
                    .small()
                    .outline()
                    .disabled(busy)
                    .label(t(if verified > 0 {
                        "settings.emailAddAnother"
                    } else {
                        "settings.emailAdd"
                    }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.adding_address = true;
                        cx.notify();
                    })),
            );
        }
        v_flex()
            .gap_2()
            .child(ui::labelled(
                t("settings.emailAddressLabel"),
                &self.address,
                busy,
            ))
            .child(crate::ui::muted(t("settings.emailAddHint"), cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("email-add-cancel")
                            .small()
                            .outline()
                            .label(t("action.cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.adding_address = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("email-send-verification")
                            .small()
                            .primary()
                            .disabled(busy)
                            .label(t("settings.emailSendVerification"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.request_token(window, cx)),
                            ),
                    ),
            )
    }
}

impl Render for HomeserverPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state(cx);
        let status = match &state.load {
            AccountNotificationsLoadState::Failed { failure_kind, .. } => {
                Some((t(failure_id(*failure_kind)), true))
            }
            _ if state.snapshot.is_none() => Some((t("settings.notificationLoading"), false)),
            _ => None,
        };
        v_flex()
            .gap_5()
            .child(
                crate::ui::section(t("settings.notificationsHomeserver"), cx).child(
                    crate::ui::muted(t("settings.notificationHomeserverSource"), cx),
                ),
            )
            .when_some(status, |this, (text, retry)| {
                this.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .flex_wrap()
                        .child(crate::ui::muted(text, cx))
                        .when(retry, |this| {
                            this.child(
                                Button::new("notifications-retry")
                                    .small()
                                    .outline()
                                    .label(t("settings.notificationRetry"))
                                    .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                            )
                        }),
                )
            })
            .child(self.email(&state, cx))
            .child(self.categories(&state, cx))
            .child(self.keywords(&state, cx))
    }
}
