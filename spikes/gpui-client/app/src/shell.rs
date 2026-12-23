//! The window: the title bar with the account tabs, and the shown account
//! under it. Each account gets views of its own, made when its tab is shown and
//! dropped when another one is, so nothing of one account can linger in another.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Icon, IconName, Sizable as _, Size, TitleBar, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{ContextMenuExt as _, PopupMenuItem},
        spinner::Spinner,
        tooltip::Tooltip,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::accounts::{
    AccountTabId, AccountTabStatus as Status, AccountTabSummary, Banner,
};

use crate::{
    Login,
    accounts::{AccountTabs, AccountsEvent, server_name, tab_label},
    app::KoushiApp,
    assistants, avatar,
    i18n::{t, tf},
    notification_permission::CONSEQUENCES,
    notifications, settings,
    store::Store,
    theme, updates,
};

const HEIGHT: f32 = 44.;

/// What to do once the tab it belongs to is shown.
enum Next {
    Open(Banner),
    Settings,
    SignOut,
}

struct Shown {
    tab: AccountTabId,
    signed_out: bool,
    store: Entity<Store>,
    app: Entity<KoushiApp>,
    _observe_store: Subscription,
}

pub struct Shell {
    tabs: Entity<AccountTabs>,
    shown: Option<Shown>,
    /// Prefills the first sign-in form.
    login: Option<Login>,
    next: Option<(AccountTabId, Next)>,
    _subscriptions: Vec<Subscription>,
}

/// The options of a window whose title bar is ours.
pub fn window_options() -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(crate::NAME.into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(16.), px(HEIGHT / 2. - 7.))),
        }),
        ..TitleBar::window_options()
    }
}

impl Shell {
    pub fn new(
        tabs: Entity<AccountTabs>,
        login: Option<Login>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subscriptions = vec![
            cx.observe_in(&tabs, window, |this, _, window, cx| {
                this.follow_sign_out(window, cx);
                cx.notify()
            }),
            cx.subscribe_in(&tabs, window, |this, _, event, window, cx| match event {
                AccountsEvent::Show(tab) => this.show(tab.clone(), window, cx),
                AccountsEvent::IdentityMismatch => {
                    window.push_notification(t("accountTabs.identityMismatch"), cx)
                }
                AccountsEvent::Clicked => this.open_clicked(window, cx),
                AccountsEvent::Settings(tab) => this.then(tab.clone(), Next::Settings, window, cx),
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                let focused = window.is_window_active();
                this.tabs.read(cx).accounts().set_focused(focused);
            }),
        ];
        if let Some(updates) = updates::center(cx) {
            subscriptions.push(cx.subscribe_in(&updates, window, Self::offer_update));
        }
        if let Some(center) = assistants::center(cx) {
            subscriptions.push(cx.observe_in(&center, window, |this, _, window, cx| {
                this.follow_assistants(window, cx)
            }));
        }
        tabs.read(cx)
            .accounts()
            .set_focused(window.is_window_active());
        let first = tabs.read(cx).to_show();
        let mut this = Self {
            tabs,
            shown: None,
            login,
            next: None,
            _subscriptions: subscriptions,
        };
        if let Some(tab) = first {
            this.show(tab, window, cx);
        }
        this.open_clicked(window, cx);
        // The window it would stand in is still being made.
        cx.defer_in(window, Self::follow_assistants);
        this
    }

    /// Asks what an assistant wants to know, over whatever is on screen: it
    /// waits, and gives up after a while.
    fn follow_assistants(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(center) = assistants::center(cx) else {
            return;
        };
        let request = center.read(cx).current();
        let asking = assistants::asking(cx);
        if asking.map(|asking| asking.request) == request {
            return;
        }
        if let Some(asking) = asking {
            window.close_dialog_by_id(asking.dialog, cx);
            assistants::set_asking(None, cx);
        }
        let Some(request) = request else { return };
        let Some(approval) = assistants::Approval::open(request, center, cx) else {
            return;
        };
        // Other dialogs are closed from many places, and this one with them.
        // Without an answer it is asked again.
        let id = approval.entity_id();
        let released = move |this: &mut Self,
                             _: &mut assistants::Approval,
                             window: &mut Window,
                             cx: &mut Context<Self>| {
            if assistants::asking(cx).is_some_and(|asking| asking.approval == id) {
                assistants::set_asking(None, cx);
                this.follow_assistants(window, cx);
            }
        };
        cx.observe_release_in(&approval, window, released).detach();
        let dialog = window.open_dialog(cx, move |dialog, _, cx| {
            let closed = approval.clone();
            dialog
                .title(approval.read(cx).title())
                .w(px(480.))
                // A press beside it is meant for something else.
                .overlay_closable(false)
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    closed.update(cx, |approval, cx| approval.dismiss(cx));
                })
                .child(approval.clone())
        });
        let asking = assistants::Asking {
            request,
            dialog,
            approval: id,
        };
        assistants::set_asking(Some(asking), cx);
    }

    /// Nothing the user is in the middle of is covered: the next check offers
    /// it again, and the menu shows it at any time.
    fn offer_update(
        &mut self,
        _: &Entity<updates::UpdateCenter>,
        _: &updates::Offered,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(shown) = &self.shown
            && !window.has_active_dialog(cx)
        {
            updates::open(shown.store.clone(), window, cx);
        }
    }

    fn open_clicked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(banner) = self.tabs.update(cx, |tabs, _| tabs.take_clicked()) {
            self.then(banner.tab.clone(), Next::Open(banner), window, cx);
        }
    }

    /// Whether the close button leaves the app in the tray, where there is one.
    pub fn close_to_tray(&self, cx: &App) -> bool {
        self.shown.as_ref().is_some_and(|shown| {
            let state = shown.store.read(cx).state();
            state.settings.values.window.close_to_tray
        })
    }

    fn show(&mut self, tab: AccountTabId, window: &mut Window, cx: &mut Context<Self>) {
        // The first account is shown while the window is still being made.
        if self.shown.is_some() {
            window.close_all_dialogs(cx);
            // The question of an assistant is about no account in particular.
            assistants::set_asking(None, cx);
            cx.defer_in(window, Self::follow_assistants);
        }
        // The old views go first: they give back their drafts and pictures.
        self.shown = None;
        avatar::reset(cx);
        let summary = self.tabs.read(cx).tab(tab.as_str()).cloned();
        // `--login` is for the first tab only, not for an account added later.
        let given = self.login.take();
        let login = summary.as_ref().and_then(sign_in_again).or_else(|| {
            // A tab without an account is a place to sign in.
            let empty = summary.is_none_or(|tab| tab.account_key.is_none());
            empty.then_some(given).flatten()
        });
        let (bridge, rx) = self.tabs.read(cx).accounts().open();
        let store = cx.new(|cx| Store::new(bridge, rx, cx));
        self.mount(tab, store, login, window, cx);
    }

    fn mount(
        &mut self,
        tab: AccountTabId,
        store: Entity<Store>,
        login: Option<Login>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let app = cx.new(|cx| KoushiApp::new(store.clone(), login, window, cx));
        let observe_store = cx.observe(&store, |_, _, cx| cx.notify());
        self.shown = Some(Shown {
            signed_out: signed_out(self.tabs.read(cx).tab(tab.as_str())),
            tab,
            store,
            app,
            _observe_store: observe_store,
        });
        self.run_next(window, cx);
        cx.notify();
    }

    /// An account that was just signed out gets a form that names it.
    fn follow_sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = &mut self.shown else { return };
        let tab = shown.tab.clone();
        let signed_out = signed_out(self.tabs.read(cx).tab(tab.as_str()));
        if std::mem::replace(&mut shown.signed_out, signed_out) != signed_out && signed_out {
            self.show(tab, window, cx);
        }
    }

    /// Shows `tab` and does `next` there.
    fn then(&mut self, tab: AccountTabId, next: Next, window: &mut Window, cx: &mut Context<Self>) {
        self.next = Some((tab.clone(), next));
        if self.shown.as_ref().is_some_and(|shown| shown.tab == tab) {
            self.run_next(window, cx);
        } else {
            self.tabs.read(cx).accounts().select(tab);
        }
    }

    fn run_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(shown), Some((tab, next))) = (&self.shown, self.next.take()) else {
            return;
        };
        if shown.tab != tab {
            return;
        }
        let store = shown.store.clone();
        match next {
            Next::Open(banner) => {
                let target = banner.payload.target;
                shown
                    .app
                    .update(cx, |app, cx| app.open_notified(target, window, cx));
            }
            Next::Settings => {
                settings::SettingsDialog::open(store, window, cx);
            }
            Next::SignOut => settings::confirm_sign_out(store, window, cx),
        }
    }

    fn strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.tabs.read(cx).tabs().clone();
        let selected = snapshot.selected_tab_id;
        let closable = snapshot.tabs.len() > 1;
        let tabs: Vec<_> = snapshot
            .tabs
            .iter()
            .filter(|tab| !tab.hidden || tab.id == selected)
            .map(|tab| self.tab(tab, tab.id == selected, closable, cx))
            .collect();
        h_flex()
            .id("account-tabs")
            .role(Role::TabList)
            .aria_label(t("settings.accountSettings"))
            .min_w_0()
            .overflow_x_scroll()
            .gap(px(5.))
            .children(tabs)
            .child(
                Button::new("add-account")
                    .ghost()
                    .flex_none()
                    .size(px(32.))
                    .border_1()
                    .border_color(cx.theme().border)
                    .icon(IconName::Plus)
                    .tooltip(t("accountTabs.addAccount"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.tabs.read(cx).accounts().add();
                    })),
            )
    }

    fn tab(
        &self,
        tab: &AccountTabSummary,
        selected: bool,
        closable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = tab_label(tab);
        let status = t(match tab.status {
            Status::AddAccount => "accountTabs.addAccount",
            Status::Restoring => "accountTabs.restoring",
            Status::Authenticating => "accountTabs.authenticating",
            Status::NeedsVerification => "accountTabs.needsVerification",
            Status::Ready => "accountTabs.ready",
            Status::SignedOut => "accountTabs.signedOut",
            Status::LoggingOut => "accountTabs.loggingOut",
            Status::Error => "accountTabs.error",
        });
        let server = tab.homeserver.as_deref().map(server_name);
        let title: SharedString = match server {
            Some(server) => format!("{label} · {server}").into(),
            None => label.clone(),
        };
        let id = AccountTabId::from_string(tab.id.clone());
        let removable =
            tab.status == Status::SignedOut || (tab.status == Status::AddAccount && closable);
        let picture = avatar::known(
            tab.avatar_source_ref.as_deref(),
            &label,
            tab.account_key.as_deref().unwrap_or(&tab.id),
            22.,
            cx,
        );
        let signals = signals(tab, cx);
        let (accessible, count) = (
            tf(
                "accountTabs.select",
                &[("account", &label), ("status", &status)],
            ),
            tab.unread_count,
        );
        let theme = cx.theme();
        let weak = cx.entity().downgrade();
        let signed_in = tab.account_key.is_some() && tab.status != Status::SignedOut;
        let (select, close) = (id.clone(), id.clone());
        let body = h_flex()
            .id(SharedString::from(format!("account-tab-{}", tab.id)))
            .test_support()
            .role(Role::Tab)
            .aria_selected(selected)
            .aria_label(if count > 0 && tab.shows_counts {
                SharedString::from(format!("{accessible}, {count}"))
            } else {
                accessible
            })
            .h(px(32.))
            .max_w(px(190.))
            .min_w_0()
            .px(px(9.))
            .gap(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(transparent_black())
            .text_color(theme.muted_foreground)
            .cursor_pointer()
            .map(|this| {
                if selected {
                    this.border_color(theme.border)
                        .bg(theme.background)
                        .text_color(theme.foreground)
                } else {
                    this.hover(|style| style.bg(theme.list_hover))
                }
            })
            .map(|this| {
                crate::ui::tooltip_beside_menu(
                    this,
                    SharedString::from(format!("tab-{}", tab.id)),
                    move |window, cx| Tooltip::new(title.clone()).build(window, cx),
                    cx,
                )
            })
            // The press belongs to the tab, not to moving the window.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tabs.read(cx).accounts().select(select.clone());
            }))
            .child(picture)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label.clone()),
            )
            .children(server.map(|server| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(rgb(theme::tokens(cx).faint))
                    .child(server.to_owned())
            }))
            .children(signals)
            .when(removable, |this| {
                let text = if tab.status == Status::AddAccount {
                    t("accountTabs.cancelAddAccount")
                } else {
                    tf("accountTabs.removeFromList", &[("account", &label)])
                };
                this.child(
                    Button::new("close-account-tab")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip(text)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.tabs.read(cx).accounts().close(close.clone());
                        })),
                )
            });
        if !signed_in {
            return body.into_any_element();
        }
        body.context_menu(move |menu, _, _| {
            let entry = |text: &str, next: fn() -> Next| {
                let (weak, id) = (weak.clone(), id.clone());
                PopupMenuItem::new(t(text)).on_click(move |_, window, cx| {
                    weak.update(cx, |this, cx| this.then(id.clone(), next(), window, cx))
                        .ok();
                })
            };
            menu.item(entry("accountTabs.menuAccountSettings", || Next::Settings))
                .separator()
                .item(entry("accountTabs.menuSignOut", || Next::SignOut))
        })
        .into_any_element()
    }
}

/// The signals at the end of a tab: counts, or what the account is waiting for.
fn signals(tab: &AccountTabSummary, cx: &App) -> Vec<AnyElement> {
    let tokens = theme::tokens(cx);
    let dot = |colour: u32| {
        div()
            .size(px(8.))
            .flex_none()
            .rounded_full()
            .bg(rgb(colour))
            .into_any_element()
    };
    match tab.status {
        Status::Ready => {
            let (unread, invites) = if tab.shows_counts {
                (tab.unread_count, tab.invite_count)
            } else {
                (0, 0)
            };
            let mut signals = Vec::new();
            if unread > 0 {
                signals.push(crate::ui::badge(unread, tokens.mention).into_any_element());
            }
            if invites > 0 {
                signals.push(crate::ui::badge(invites, tokens.success).into_any_element());
            }
            if signals.is_empty() {
                signals.push(dot(tokens.success));
            }
            signals
        }
        Status::NeedsVerification => vec![
            Icon::new(IconName::TriangleAlert)
                .with_size(Size::Small)
                .text_color(cx.theme().warning)
                .into_any_element(),
        ],
        Status::Restoring | Status::Authenticating | Status::LoggingOut => {
            vec![Spinner::new().with_size(Size::XSmall).into_any_element()]
        }
        Status::Error => vec![dot(tokens.mention)],
        Status::SignedOut => vec![dot(tokens.faint)],
        Status::AddAccount => Vec::new(),
    }
}

/// The form of an account that signed out here: only its password is missing.
fn signed_out(tab: Option<&AccountTabSummary>) -> bool {
    tab.is_some_and(|tab| tab.status == Status::SignedOut)
}

fn sign_in_again(tab: &AccountTabSummary) -> Option<Login> {
    if tab.status != Status::SignedOut {
        return None;
    }
    Some(Login {
        homeserver: tab.homeserver.clone()?,
        username: tab.account_key.clone()?,
        ..Login::default()
    })
}

impl Shell {
    fn notification_notice(&self, cx: &Context<Self>) -> Option<Div> {
        let state = self.shown.as_ref()?.store.read(cx).state();
        if !matches!(
            state.session,
            koushi_gpui_bridge::state::SessionState::Ready(_)
        ) {
            return None;
        }
        let n = &state.settings.values.notifications;
        let missing =
            self.tabs
                .read(cx)
                .missing_notifications([n.desktop_notifications, n.sound, n.badges]);
        if !missing.contains(&true) {
            return None;
        }
        let tabs = self.tabs.clone();
        let dismiss = move |permanently, cx: &mut App| {
            tabs.update(cx, |tabs, cx| {
                tabs.dismiss_notification_notice(permanently, cx)
            });
        };
        let not_now = dismiss.clone();
        Some(
            v_flex()
                .px_4()
                .py_2()
                .gap_2()
                .bg(cx.theme().muted)
                .children(
                    CONSEQUENCES
                        .into_iter()
                        .zip(missing)
                        .filter(|(_, blocked)| *blocked)
                        .map(|(key, _)| {
                            use gpui_kit::base::TestTextExt as _;
                            let text = t(key);
                            div().text_sm().child(text.clone()).test_text(text)
                        }),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            Button::new("notification-notice-settings")
                                .small()
                                .outline()
                                .label(t("settings.notificationOsPermissionOpenSettings"))
                                .on_click(|_, _, _| notifications::open_system_settings()),
                        )
                        .child(
                            Button::new("notification-notice-later")
                                .small()
                                .label(t("settings.notificationOsNotNow"))
                                .on_click(move |_, _, cx| not_now(None, cx)),
                        )
                        .child(
                            Button::new("notification-notice-never")
                                .small()
                                .label(t("settings.notificationOsDontRemind"))
                                .on_click(move |_, _, cx| dismiss(Some(missing), cx)),
                        ),
                ),
        )
    }
}

#[cfg(test)]
#[path = "notification_notice_tests.rs"]
mod notification_notice_tests;

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::refresh_placeholders(window, cx);
        let tools = self
            .shown
            .as_ref()
            .and_then(|shown| shown.app.update(cx, |app, cx| app.title_tools(cx)));
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(
                TitleBar::new()
                    .h(px(HEIGHT))
                    .bg(cx.theme().title_bar)
                    .when(cfg!(target_os = "macos"), |this| this.pl(px(96.)))
                    .child(
                        h_flex()
                            .size_full()
                            .pr(px(14.))
                            .gap_3()
                            .child(h_flex().flex_1().min_w_0().child(self.strip(cx)))
                            .children(tools),
                    ),
            )
            .children(self.notification_notice(cx))
            .child(div().flex_1().min_h_0().w_full().map(|this| {
                match &self.shown {
                    Some(shown) => this.child(shown.app.clone()),
                    None => this
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Spinner::new()),
                }
            }))
    }
}
