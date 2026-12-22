//! The password step a homeserver asks for in the middle of an account
//! operation (user-interactive authentication). Core drives it: when its state
//! says it is waiting, this view shows the password field and answers.

use gpui_kit::{
    component::{
        ActiveTheme as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::InputState,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AccountCommand, CoreCommand},
    state::{AccountManagementState, AuthFailureKind, AuthSecret, IdentityResetAuthRequest},
};

use super::ui;
use crate::{i18n::t, store::Store};

/// The text for a failed account operation.
pub fn failure_text(kind: AuthFailureKind) -> SharedString {
    t(match kind {
        AuthFailureKind::InvalidCredentials | AuthFailureKind::Forbidden => {
            "settings.notificationFailureAuthRejected"
        }
        AuthFailureKind::Network | AuthFailureKind::Timeout => {
            "settings.notificationFailureNetwork"
        }
        AuthFailureKind::RateLimited => "settings.notificationFailureRateLimited",
        AuthFailureKind::Unsupported => "settings.notificationFailureUnsupported",
        AuthFailureKind::Cancelled | AuthFailureKind::Store | AuthFailureKind::Sdk => {
            "settings.accountManagementFailed"
        }
    })
}

pub struct UiaPrompt {
    store: Entity<Store>,
    password: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl UiaPrompt {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let password = ui::secret_input("auth.password", window, cx);
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let typing = ui::watch_input(
            &password,
            window,
            cx,
            |_, _| {},
            |this, window, cx| this.submit(window, cx),
        );
        Self {
            store,
            password,
            _subscriptions: vec![observe, typing],
        }
    }

    fn waiting_flow(&self, cx: &App) -> Option<u64> {
        match &self.store.read(cx).state().account_management {
            AccountManagementState::AwaitingUia { flow_id, .. } => Some(*flow_id),
            _ => None,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(flow_id) = self.waiting_flow(cx) else {
            return;
        };
        let password = ui::take(&self.password, window, cx);
        if password.is_empty() {
            return;
        }
        ui::send(
            &self.store,
            cx,
            t("settings.accountManagementFailed"),
            |request_id| {
                CoreCommand::Account(AccountCommand::SubmitAccountManagementUia {
                    request_id,
                    flow_id,
                    auth: IdentityResetAuthRequest::UiaaPassword {
                        password: AuthSecret::new(password),
                    },
                })
            },
        );
    }
}

impl Render for UiaPrompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.waiting_flow(cx).is_none() {
            return div().into_any_element();
        }
        v_flex()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(div().text_sm().child(t("ownSessions.signOutPassword")))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            gpui_kit::component::input::Input::new(&self.password).content_type(
                                gpui_kit::component::input::InputContentType::Password,
                            ),
                        ),
                    )
                    .child(
                        Button::new("uia-submit")
                            .primary()
                            .label(t("action.continue"))
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
            .into_any_element()
    }
}
