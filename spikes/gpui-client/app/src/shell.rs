//! The window: the title bar with the account tabs, and the shown account
//! under it. Each account gets views of its own, made when its tab is shown and
//! dropped when another one is, so nothing of one account can linger in another.

use gpui_kit::base::TestTextExt as _;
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
use koushi_gpui_bridge::{
    accounts::{AccountTabId, AccountTabStatus as Status, AccountTabSummary, Banner},
    protocol::{AccountEvent, CoreEvent, RequestId},
};

use crate::{
    Login,
    accounts::{AccountTabs, AccountsEvent, server_name, tab_label},
    app::KoushiApp,
    assistants, avatar,
    i18n::{t, tf},
    notification_permission::CONSEQUENCES,
    notifications, settings,
    store::{Store, StoreEvent},
    theme, updates,
};

const HEIGHT: f32 = 44.;
pub const MACOS_LEADING_INSET: f32 = 96.;
const DEFAULT_LEADING_INSET: f32 = 12.;
const RIGHT_PADDING: f32 = 14.;
const WINDOW_BORDER_WIDTH: f32 = 1.;
const WINDOW_CONTROL_WIDTH: f32 = 34.;
const ADD_ACCOUNT_WIDTH: f32 = 32.;
const TAB_GAP: f32 = 5.;
const WIDE_TAB_MAX_WIDTH: f32 = 190.;
const COMPACT_TAB_MAX_WIDTH: f32 = 160.;
const MAX_TOOLS_FULL: f32 = 740.;
const FULL_SCOPE_MIN_TOOLS: f32 = 340.;
const SCOPE_MAX_WIDTH: f32 = 160.;
const FIELD_SEARCH_MIN_TOOLS: f32 = 200.;
const ICON_TOOLS_MIN: f32 = 120.;

/// Responsive width budget for the title bar row, derived from the window's
/// current viewport width, text zoom scale, and visible account tabs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TitleBarLayout {
    pub tab_max_width: f32,
    pub row_gap: f32,
    pub tools_width: f32,
    pub tools_gap: f32,
    pub scope_max_width: f32,
    pub compact_scope: bool,
    pub compact_search: bool,
}

impl TitleBarLayout {
    /// Computes the title bar allocation for `available_width` (window width
    /// minus platform leading inset, window controls, and right padding).
    pub(crate) fn compute(available_width: f32, scale: f32, visible_tabs: usize) -> Self {
        let scale = scale.max(0.5);
        let available = available_width.max(0.);
        let effective = available / scale;
        let row_gap = if effective < 600. { 8. } else { 12. };
        let tab_max_width = if effective < 650. {
            COMPACT_TAB_MAX_WIDTH
        } else {
            WIDE_TAB_MAX_WIDTH
        };
        let usable = (available - row_gap).max(0.);
        let tabs = visible_tabs.max(1) as f32;
        let strip_desired = (tabs * (tab_max_width + TAB_GAP) + ADD_ACCOUNT_WIDTH).min(usable);
        let strip_min = if visible_tabs <= 1 {
            (tab_max_width + TAB_GAP + ADD_ACCOUNT_WIDTH).min(usable * 0.48)
        } else {
            (260. * scale).min(usable * 0.50)
        };
        let max_tools_for_strip = (usable - strip_min).max(0.);
        let icon_floor = (ICON_TOOLS_MIN * scale).min(usable);
        let max_tools = MAX_TOOLS_FULL * scale;
        let leftover = (usable - strip_desired).max(0.);
        let tools_target = if leftover >= FULL_SCOPE_MIN_TOOLS * scale {
            leftover
        } else {
            (usable * 0.46).max(leftover)
        };
        let tools_width = tools_target
            .min(max_tools_for_strip)
            .min(max_tools)
            .max(icon_floor);
        let effective_tools = tools_width / scale;
        let compact_scope = effective_tools < FULL_SCOPE_MIN_TOOLS;
        let compact_search = effective_tools < FIELD_SEARCH_MIN_TOOLS;
        let tools_gap = if compact_scope { 6. } else { 8. };
        Self {
            tab_max_width,
            row_gap,
            tools_width,
            tools_gap,
            scope_max_width: SCOPE_MAX_WIDTH * scale,
            compact_scope,
            compact_search,
        }
    }
}

fn client_frame_horizontal_inset(window: &Window) -> f32 {
    match window.window_decorations() {
        Decorations::Server => 0.,
        Decorations::Client { tiling } => {
            let paddings = gpui_kit::component::window_paddings(window);
            let left_border = if tiling.left { 0. } else { WINDOW_BORDER_WIDTH };
            let right_border = if tiling.right {
                0.
            } else {
                WINDOW_BORDER_WIDTH
            };
            f32::from(paddings.left) + left_border + f32::from(paddings.right) + right_border
        }
    }
}

fn supported_window_control_count(
    buttons: [Option<WindowButton>; gpui_kit::MAX_BUTTONS_PER_SIDE],
    supported: WindowControls,
) -> usize {
    buttons
        .into_iter()
        .flatten()
        .filter(|button| match button {
            WindowButton::Minimize => supported.minimize,
            WindowButton::Maximize => supported.maximize,
            WindowButton::Close => true,
        })
        .count()
}

fn window_controls_width(window: &Window, cx: &App) -> f32 {
    if cfg!(target_os = "macos") || cfg!(target_family = "wasm") {
        return 0.;
    }
    #[cfg(target_os = "linux")]
    {
        if !matches!(window.window_decorations(), Decorations::Client { .. }) {
            return 0.;
        }
        let layout = cx
            .button_layout()
            .unwrap_or_else(WindowButtonLayout::linux_default);
        let supported = window.window_controls();
        let count = supported_window_control_count(layout.left, supported)
            + supported_window_control_count(layout.right, supported);
        count as f32 * WINDOW_CONTROL_WIDTH
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cx;
        let supported = window.window_controls();
        let count = supported_window_control_count(
            [
                Some(WindowButton::Minimize),
                Some(WindowButton::Maximize),
                Some(WindowButton::Close),
            ],
            supported,
        );
        count as f32 * WINDOW_CONTROL_WIDTH
    }
}

/// What to do once the tab it belongs to is shown.
enum Next {
    Open(Banner),
    Settings,
    SignOut,
    SignOutAndRemove,
}

/// State of a single confirmed "Sign out and remove" logout request on the
/// shown tab. Tied to that one `RequestId` on `Shown::store`, so a failed or
/// superseded logout can never leave a mark behind for a later plain sign-out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RemoveAfterLogout {
    /// Waiting for `AccountEvent::LoggedOut { request_id }` or
    /// `StoreEvent::Failed { request_id }` from Core.
    InFlight {
        request_id: RequestId,
        /// `Tabs` reported `SignedOut` before `LoggedOut` arrived; hold off
        /// re-opening the sign-in form until this request settles.
        saw_signed_out: bool,
    },
    /// Core confirmed `LoggedOut` for this request; waiting for `Tabs` to
    /// reflect `SignedOut` before closing the tab.
    Confirmed,
    /// `Accounts::close` has already been dispatched for this tab.
    Closing,
}

struct Shown {
    tab: AccountTabId,
    signed_out: bool,
    store: Entity<Store>,
    app: Entity<KoushiApp>,
    remove_after_logout: Option<RemoveAfterLogout>,
    _observe_store: Subscription,
    _store_events: Subscription,
}

#[cfg(feature = "local-qa")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TestTabAction {
    Add,
    Select(AccountTabId),
    Close(AccountTabId),
}

pub struct Shell {
    tabs: Entity<AccountTabs>,
    shown: Option<Shown>,
    /// Prefills the first sign-in form.
    login: Option<Login>,
    next: Option<(AccountTabId, Next)>,
    #[cfg(feature = "local-qa")]
    test_leading_inset: Option<f32>,
    #[cfg(feature = "local-qa")]
    test_tab_actions: Option<std::sync::Arc<std::sync::Mutex<Vec<TestTabAction>>>>,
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
                AccountsEvent::CloseFailed(tab) => {
                    this.reopen_after_failed_close(tab.clone(), window, cx)
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                let focused = window.is_window_active();
                this.tabs.read(cx).accounts().set_focused(focused);
                #[cfg(windows)]
                if focused {
                    this.tabs
                        .update(cx, |tabs, cx| tabs.refresh_permission(false, cx));
                }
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
            #[cfg(feature = "local-qa")]
            test_leading_inset: None,
            #[cfg(feature = "local-qa")]
            test_tab_actions: None,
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

    #[cfg(feature = "local-qa")]
    pub fn set_leading_inset(&mut self, inset: f32) {
        self.test_leading_inset = Some(inset);
    }

    #[cfg(feature = "local-qa")]
    pub fn set_tab_action_recorder(
        &mut self,
        recorder: std::sync::Arc<std::sync::Mutex<Vec<TestTabAction>>>,
    ) {
        self.test_tab_actions = Some(recorder);
    }

    #[cfg(feature = "local-qa")]
    pub fn mount_store(
        &mut self,
        tab: AccountTabId,
        store: Entity<Store>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mount(tab, store, None, window, cx);
    }

    fn close_tab(&self, tab: AccountTabId, cx: &App) {
        #[cfg(feature = "local-qa")]
        if let Some(recorder) = &self.test_tab_actions {
            recorder
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(TestTabAction::Close(tab.clone()));
        }
        self.tabs.read(cx).accounts().close(tab);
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
        let store_events = cx.subscribe_in(&store, window, Self::on_store_event);
        self.shown = Some(Shown {
            signed_out: signed_out(self.tabs.read(cx).tab(tab.as_str())),
            tab,
            store,
            app,
            remove_after_logout: None,
            _observe_store: observe_store,
            _store_events: store_events,
        });
        self.run_next(window, cx);
        cx.notify();
    }

    fn on_store_event(
        &mut self,
        store: &Entity<Store>,
        event: &StoreEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        if shown.store != *store {
            return;
        }
        let Some(RemoveAfterLogout::InFlight {
            request_id: pending,
            saw_signed_out,
        }) = shown.remove_after_logout
        else {
            return;
        };
        match event {
            StoreEvent::Core(CoreEvent::Account(AccountEvent::LoggedOut {
                request_id, ..
            })) if *request_id == pending => {
                let tab = shown.tab.clone();
                if saw_signed_out || signed_out(self.tabs.read(cx).tab(tab.as_str())) {
                    shown.remove_after_logout = Some(RemoveAfterLogout::Closing);
                    self.close_tab(tab, cx);
                } else {
                    shown.remove_after_logout = Some(RemoveAfterLogout::Confirmed);
                }
            }
            StoreEvent::Core(CoreEvent::Account(AccountEvent::LoggedOut { .. }))
            | StoreEvent::Lagged => {
                let tab = shown.tab.clone();
                shown.remove_after_logout = None;
                if saw_signed_out {
                    self.show(tab, window, cx);
                }
            }
            StoreEvent::Failed { request_id, .. } if *request_id == pending => {
                let tab = shown.tab.clone();
                shown.remove_after_logout = None;
                if saw_signed_out {
                    self.show(tab, window, cx);
                }
            }
            _ => {}
        }
    }

    /// An account that was just signed out gets a form that names it, or is
    /// removed if the user's confirmed "Sign out and remove" request succeeded.
    fn follow_sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = &mut self.shown else { return };
        let tab = shown.tab.clone();
        let tab_status = self.tabs.read(cx).tab(tab.as_str()).map(|t| t.status);
        if tab_status.is_none() {
            shown.remove_after_logout = None;
            return;
        }
        let is_signed_out = tab_status == Some(Status::SignedOut);
        let was_signed_out = std::mem::replace(&mut shown.signed_out, is_signed_out);
        match shown.remove_after_logout {
            Some(RemoveAfterLogout::Confirmed) if is_signed_out => {
                shown.remove_after_logout = Some(RemoveAfterLogout::Closing);
                self.close_tab(tab, cx);
                return;
            }
            Some(RemoveAfterLogout::InFlight { request_id, .. }) if is_signed_out => {
                shown.remove_after_logout = Some(RemoveAfterLogout::InFlight {
                    request_id,
                    saw_signed_out: true,
                });
                return;
            }
            Some(RemoveAfterLogout::Closing) if is_signed_out => {
                return;
            }
            Some(RemoveAfterLogout::Closing) => {
                shown.remove_after_logout = None;
            }
            _ => {}
        }
        if was_signed_out != is_signed_out && is_signed_out {
            self.show(tab, window, cx);
        }
    }

    /// The tab could not be removed after its confirmed sign-out: let it
    /// sign in again like a plain sign-out.
    fn reopen_after_failed_close(
        &mut self,
        tab: AccountTabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = &mut self.shown else { return };
        if shown.tab != tab
            || !matches!(shown.remove_after_logout, Some(RemoveAfterLogout::Closing))
        {
            return;
        }
        shown.remove_after_logout = None;
        self.show(tab, window, cx);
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
            Next::SignOut => {
                settings::confirm_sign_out_with_options(
                    store,
                    Some(tab.as_str().to_owned()),
                    false,
                    None,
                    window,
                    cx,
                );
            }
            Next::SignOutAndRemove => {
                let weak = cx.weak_entity();
                let tab_id = tab.clone();
                let expected_store = store.clone();
                let on_confirm =
                    std::rc::Rc::new(move |request_id: RequestId, _: &mut Window, cx: &mut App| {
                        weak.update(cx, |this, _| {
                            if let Some(shown) = &mut this.shown
                                && shown.tab == tab_id
                                && shown.store == expected_store
                            {
                                shown.remove_after_logout = Some(RemoveAfterLogout::InFlight {
                                    request_id,
                                    saw_signed_out: false,
                                });
                            }
                        })
                        .ok();
                    });
                settings::confirm_sign_out_with_options(
                    store,
                    Some(tab.as_str().to_owned()),
                    true,
                    Some(on_confirm),
                    window,
                    cx,
                );
            }
        }
    }

    fn visible_tab_count(&self, cx: &App) -> usize {
        let snapshot = self.tabs.read(cx).tabs();
        let selected = &snapshot.selected_tab_id;
        snapshot
            .tabs
            .iter()
            .filter(|tab| !tab.hidden || tab.id == *selected)
            .count()
    }

    fn leading_inset(&self) -> (f32, bool) {
        #[cfg(feature = "local-qa")]
        if let Some(inset) = self.test_leading_inset {
            return (inset, true);
        }
        if cfg!(target_os = "macos") {
            (MACOS_LEADING_INSET, true)
        } else {
            (DEFAULT_LEADING_INSET, false)
        }
    }

    fn strip(&self, layout: TitleBarLayout, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.tabs.read(cx).tabs().clone();
        let selected = snapshot.selected_tab_id;
        let closable = snapshot.tabs.len() > 1;
        let tabs: Vec<_> = snapshot
            .tabs
            .iter()
            .filter(|tab| !tab.hidden || tab.id == selected)
            .map(|tab| self.tab(tab, tab.id == selected, closable, layout.tab_max_width, cx))
            .collect();
        h_flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(TAB_GAP))
            .child(
                h_flex()
                    .id("account-tabs")
                    .test_support()
                    .role(Role::TabList)
                    .aria_label(t("settings.accountSettings"))
                    .min_w_0()
                    .overflow_x_scroll()
                    .gap(px(TAB_GAP))
                    .children(tabs),
            )
            .child(
                Button::new("add-account")
                    .ghost()
                    .flex_none()
                    .size(px(ADD_ACCOUNT_WIDTH))
                    .border_1()
                    .border_color(cx.theme().border)
                    .icon(IconName::Plus)
                    .tooltip(t("accountTabs.addAccount"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        #[cfg(feature = "local-qa")]
                        if let Some(recorder) = &this.test_tab_actions {
                            recorder
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(TestTabAction::Add);
                        }
                        this.tabs.read(cx).accounts().add();
                    })),
            )
    }

    fn tab(
        &self,
        tab: &AccountTabSummary,
        selected: bool,
        closable: bool,
        max_width: f32,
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
        let signed_in = tab.account_key.is_some()
            && matches!(
                tab.status,
                Status::Ready | Status::NeedsVerification | Status::Error
            );
        let has_settings = matches!(tab.status, Status::Ready | Status::NeedsVerification);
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
            .flex_shrink_0()
            .max_w(px(max_width))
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
                #[cfg(feature = "local-qa")]
                if let Some(recorder) = &this.test_tab_actions {
                    recorder
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(TestTabAction::Select(select.clone()));
                }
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
                            this.close_tab(close.clone(), cx);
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
            menu.when(has_settings, |menu| {
                menu.item(entry("accountTabs.menuAccountSettings", || Next::Settings))
                    .separator()
            })
            .item(entry("accountTabs.menuSignOut", || Next::SignOut))
            .item(entry("accountTabs.menuSignOutAndRemove", || {
                Next::SignOutAndRemove
            }))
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
                let label = tf(
                    "accountTabs.inviteCount",
                    &[("count", &invites.to_string())],
                );
                signals.push(
                    crate::ui::badge(invites, tokens.success)
                        .id(SharedString::from(format!("account-tab-invite-{}", tab.id)))
                        .test_support()
                        .aria_label(label.clone())
                        .test_text(label.clone())
                        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
                        .into_any_element(),
                );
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
        let (leading_inset, custom_leading) = self.leading_inset();
        let rem = f32::from(window.rem_size());
        let scale = rem / 16.;
        let fullscreen_inset = if window.is_fullscreen() && !custom_leading {
            0.75 * rem
        } else {
            0.
        };
        let frame_width = (f32::from(window.viewport_size().width)
            - client_frame_horizontal_inset(window))
        .max(0.);
        let bar_width =
            (frame_width - leading_inset - fullscreen_inset - window_controls_width(window, cx))
                .max(0.);
        let available_width = (bar_width - RIGHT_PADDING).max(0.);
        let layout = TitleBarLayout::compute(available_width, scale, self.visible_tab_count(cx));
        let tools = self
            .shown
            .as_ref()
            .and_then(|shown| shown.app.update(cx, |app, cx| app.title_tools(layout, cx)));
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(
                TitleBar::new()
                    .w_full()
                    .min_w_0()
                    .h(px(HEIGHT))
                    .bg(cx.theme().title_bar)
                    .when(custom_leading, |this| this.pl(px(leading_inset)))
                    .child(
                        h_flex()
                            .id("title-bar-row")
                            .test_support()
                            .w(px(bar_width))
                            .h_full()
                            .min_w_0()
                            .pr(px(RIGHT_PADDING))
                            .gap(px(layout.row_gap))
                            .child(self.strip(layout, cx))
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

#[cfg(test)]
mod title_bar_layout_tests {
    use super::TitleBarLayout;

    #[core::prelude::v1::test]
    fn layout_budget_reserves_strip_and_trailing_controls_across_widths_and_zoom() {
        for (label, chrome) in [
            ("macos", 110.),
            ("linux-csd", 128.),
            ("linux-csd-untiled", 170.),
            ("linux-ssd", 26.),
        ] {
            for scale in [1.0_f32, 1.3, 1.5] {
                for tabs in [1_usize, 3, 5] {
                    for width in [640.0_f32, 800., 940., 1280.] {
                        let available = width - chrome;
                        let layout = TitleBarLayout::compute(available, scale, tabs);
                        assert!(
                            layout.tools_width + layout.row_gap <= available + 0.5,
                            "{label} scale={scale} tabs={tabs} width={width}: {layout:?}"
                        );
                        assert!(
                            available - layout.tools_width - layout.row_gap >= 120.,
                            "{label} scale={scale} tabs={tabs} width={width}: strip starved: {layout:?}"
                        );
                    }
                }
            }
        }

        let narrow_1x = TitleBarLayout::compute(640. - 110., 1.0, 3);
        assert!(narrow_1x.compact_scope);
        assert!(!narrow_1x.compact_search);

        let narrow_zoom = TitleBarLayout::compute(640. - 110., 1.5, 3);
        assert!(narrow_zoom.compact_scope);
        assert!(narrow_zoom.compact_search);

        let mid = TitleBarLayout::compute(940. - 110., 1.0, 3);
        assert!(!mid.compact_scope);
        assert!(!mid.compact_search);

        let wide = TitleBarLayout::compute(1280. - 110., 1.0, 3);
        assert!(!wide.compact_scope);
        assert!(!wide.compact_search);
    }
}
