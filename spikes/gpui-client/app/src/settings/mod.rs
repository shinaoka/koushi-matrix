//! Settings: pages with a side list (stacked when the window is narrow). Every
//! preference is saved through Core's `UpdateSettings`; nothing is kept here
//! except which page is showing.

mod account;
mod appearance;
mod assistants;
mod delivery;
pub(crate) mod encryption;
mod gif;
mod help;
mod history;
mod history_export;
mod homeserver;
mod image_packs;
mod keyboard;
mod language;
pub mod migration;
mod notifications;
pub use notifications::NotificationsPage;
mod preferences;
mod privacy;
mod search;
mod sessions;
pub(crate) use account::account_url;
pub use help::{HELP_REPOSITORY_URL, open_help};
pub use history_export::{Target as HistoryExportTarget, open_history_export};
pub use sessions::SessionsPage;
pub(crate) use sessions::{device_title, unverified_others};
pub mod ui;
pub(crate) mod uia;

use gpui_kit::{
    component::{
        ActiveTheme as _, Theme, ThemeMode, WindowExt as _, button::ButtonVariant,
        checkbox::Checkbox, h_flex, scroll::ScrollableElement as _, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::{RequestId, command::KeptRecoveryKeyOperation},
    state::{FontPreference, KeptRecoveryKeyState, SessionState, ThemePreference},
};

use crate::{
    i18n::{t, tf},
    sidebar::Sidebar,
    store::Store,
};

/// Text scales, with 1.0 at index `DEFAULT_ZOOM`.
const ZOOM_STEPS: [f32; 6] = [0.8, 0.9, 1.0, 1.15, 1.3, 1.5];
const DEFAULT_ZOOM: usize = 2;

/// The zoom step and the sizes it scales, as the theme had them at the start.
struct Zoom {
    index: usize,
    font: Pixels,
    mono: Pixels,
}

impl Global for Zoom {}

fn zoom_state(cx: &mut App) -> &mut Zoom {
    if !cx.has_global::<Zoom>() {
        let theme = cx.theme();
        let zoom = Zoom {
            index: DEFAULT_ZOOM,
            font: theme.font_size,
            mono: theme.mono_font_size,
        };
        cx.set_global(zoom);
    }
    cx.global_mut::<Zoom>()
}

/// The interface face the theme had at the start, for "System".
struct BaseFont(SharedString);

impl Global for BaseFont {}

/// The UI font the window follows. "Inter" is used only when it is installed;
/// the client does not bundle it, so otherwise the platform face stays.
pub fn apply_typography(font: &FontPreference, cx: &mut App) {
    if !cx.has_global::<BaseFont>() {
        let base = BaseFont(cx.theme().font_family.clone());
        cx.set_global(base);
    }
    let base = cx.global::<BaseFont>().0.clone();
    let family = match font {
        FontPreference::System => base,
        FontPreference::Inter => {
            let installed = cx
                .text_system()
                .all_font_names()
                .iter()
                .any(|name| name == "Inter");
            if installed { "Inter".into() } else { base }
        }
    };
    Theme::update(cx, |theme| theme.font_family = family);
    cx.refresh_windows();
}

/// Sets the text size of the whole window through the theme.
pub fn reapply_zoom(cx: &mut App) {
    let Zoom { index, font, mono } = {
        let zoom = zoom_state(cx);
        Zoom {
            index: zoom.index,
            font: zoom.font,
            mono: zoom.mono,
        }
    };
    let scale = ZOOM_STEPS[index];
    Theme::update(cx, |theme| {
        theme.font_size = font * scale;
        theme.mono_font_size = mono * scale;
    });
    cx.refresh_windows();
}

fn zoom_to(index: usize, cx: &mut App) {
    zoom_state(cx).index = index.min(ZOOM_STEPS.len() - 1);
    reapply_zoom(cx);
}

pub fn zoom_in(cx: &mut App) {
    let index = zoom_state(cx).index;
    zoom_to(index + 1, cx);
}

pub fn zoom_out(cx: &mut App) {
    let index = zoom_state(cx).index;
    zoom_to(index.saturating_sub(1), cx);
}

pub fn zoom_reset(cx: &mut App) {
    zoom_to(DEFAULT_ZOOM, cx);
}

/// Applies Core's appearance preference to the window theme. Call it when the
/// session becomes ready and whenever `settings.values.appearance` changes.
pub fn apply_theme(preference: ThemePreference, window: &mut Window, cx: &mut App) {
    match preference {
        ThemePreference::System => Theme::sync_system_appearance(Some(window), cx),
        ThemePreference::Light => Theme::change(ThemeMode::Light, Some(window), cx),
        ThemePreference::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
    }
    reapply_zoom(cx);
}

/// The localized copy of a sign-out confirmation dialog (#1504): names the
/// target account and homeserver, notes whether the tab is also removed, and
/// says other signed-in accounts stay signed in when there is at least one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignOutConfirmation {
    pub title: SharedString,
    pub description: SharedString,
    pub ok_label: SharedString,
}

/// Builds the title, message body and action label for signing out an account.
pub fn sign_out_confirmation(
    user_id: &str,
    homeserver: &str,
    remove_tab: bool,
    others_signed_in: bool,
) -> SignOutConfirmation {
    let target = tf(
        "settings.signOutTarget",
        &[("userId", user_id), ("homeserver", homeserver)],
    );
    let body = t(if remove_tab {
        "settings.signOutAndRemoveBody"
    } else {
        "settings.signOutBody"
    });
    let mut parts = vec![target, body];
    if others_signed_in {
        parts.push(t("settings.signOutOthersStay"));
    }
    let description: SharedString = parts
        .iter()
        .map(SharedString::as_ref)
        .collect::<Vec<_>>()
        .join("\n\n")
        .into();
    let title = tf(
        if remove_tab {
            "settings.signOutAndRemoveTitle"
        } else {
            "settings.signOutAccountTitle"
        },
        &[("account", user_id)],
    );
    let ok_label = t(if remove_tab {
        "settings.signOutAndRemoveAction"
    } else {
        "settings.signOutConfirmAction"
    });
    SignOutConfirmation {
        title,
        description,
        ok_label,
    }
}

fn is_signed_in_tab(tab: &koushi_gpui_bridge::accounts::AccountTabSummary) -> bool {
    use koushi_gpui_bridge::accounts::AccountTabStatus as Status;
    tab.account_key.is_some() && !matches!(tab.status, Status::SignedOut | Status::AddAccount)
}

fn other_accounts_signed_in(target_tab: Option<&str>, target_user: &str, cx: &App) -> bool {
    let Some(tabs) = crate::accounts::tabs(cx) else {
        return false;
    };
    let snapshot = tabs.read(cx).tabs();
    let current_id = target_tab.or_else(|| {
        (!snapshot.selected_tab_id.is_empty()).then_some(snapshot.selected_tab_id.as_str())
    });
    snapshot.tabs.iter().any(|other| {
        if !is_signed_in_tab(other) {
            return false;
        }
        match current_id {
            Some(id) => other.id != id,
            None => other.account_key.as_deref() != Some(target_user),
        }
    })
}

fn sign_out_target_info(
    store: &Entity<Store>,
    target_tab: Option<&str>,
    cx: &App,
) -> (String, String) {
    match &store.read(cx).state().session {
        SessionState::Ready(info) | SessionState::Locked(info) => {
            return (info.user_id.clone(), info.homeserver.clone());
        }
        _ => {}
    }
    if let Some(tabs) = crate::accounts::tabs(cx) {
        let tabs = tabs.read(cx);
        let tab = target_tab
            .and_then(|id| tabs.tab(id))
            .or_else(|| tabs.tab(tabs.tabs().selected_tab_id.as_str()));
        if let Some(tab) = tab {
            let user_id = tab
                .account_key
                .clone()
                .unwrap_or_else(|| crate::accounts::tab_label(tab).to_string());
            let homeserver = tab.homeserver.clone().unwrap_or_default();
            return (user_id, homeserver);
        }
    }
    (String::new(), String::new())
}

/// Asks before signing out, naming what is lost.
pub fn confirm_sign_out(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    confirm_sign_out_with_options(store, None, false, None, window, cx);
}

/// Asks before signing out, optionally also removing the account tab once
/// Core reports the tab as signed out.
pub fn confirm_sign_out_with_options(
    store: Entity<Store>,
    target_tab: Option<String>,
    remove_tab: bool,
    on_confirm: Option<std::rc::Rc<dyn Fn(RequestId, &mut Window, &mut App)>>,
    window: &mut Window,
    cx: &mut App,
) {
    let (user_id, homeserver) = sign_out_target_info(&store, target_tab.as_deref(), cx);
    let others_signed_in = other_accounts_signed_in(target_tab.as_deref(), &user_id, cx);
    let copy = sign_out_confirmation(&user_id, &homeserver, remove_tab, others_signed_in);
    store
        .read(cx)
        .bridge()
        .kept_recovery_key(KeptRecoveryKeyOperation::Inspect);
    let keep = cx.new(|cx| KeepKey {
        store: store.clone(),
        keep: true,
        _observe: cx.observe(&store, |_, _, cx| cx.notify()),
    });
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let store = store.clone();
        let choice = keep.clone();
        let on_confirm = on_confirm.clone();
        dialog
            .title(copy.title.clone())
            .child(keep.clone())
            .description(copy.description.clone())
            .ok_text(copy.ok_label.clone())
            .ok_variant(ButtonVariant::Danger)
            .show_cancel(true)
            .cancel_text(t("action.cancel"))
            .on_ok(move |_, window, cx| {
                let choice = choice.read(cx);
                if choice.is_kept(cx) && !choice.keep {
                    store
                        .read(cx)
                        .bridge()
                        .kept_recovery_key(KeptRecoveryKeyOperation::Forget);
                }
                let request_id = Sidebar::sign_out(&store, cx);
                if let Some(on_confirm) = &on_confirm {
                    on_confirm(request_id, window, cx);
                }
                window.close_all_dialogs(cx);
                true
            })
    });
}

/// Asks a user who signs out whether the recovery key stays on this computer.
/// Shown only where there is one.
struct KeepKey {
    store: Entity<Store>,
    keep: bool,
    _observe: Subscription,
}

impl KeepKey {
    fn is_kept(&self, cx: &App) -> bool {
        let state = self.store.read(cx).state();
        state.e2ee_trust.key_management.kept_recovery_key == KeptRecoveryKeyState::Kept
    }
}

impl Render for KeepKey {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().when(self.is_kept(cx), |this| {
            this.child(
                Checkbox::new("sign-out-keep-key")
                    .checked(self.keep)
                    .label(t("settings.signOutKeepKey"))
                    .on_click(cx.listener(|this, keep: &bool, _, cx| {
                        this.keep = *keep;
                        cx.notify();
                    })),
            )
        })
    }
}

/// The two dialogs of the shipped client: what belongs to this account, and
/// what belongs to this app on this device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Scope {
    Account,
    App,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Page {
    Account,
    Sessions,
    Appearance,
    Notifications,
    Preferences,
    Keyboard,
    Privacy,
    Encryption,
    Search,
    Assistants,
    Help,
}

impl Page {
    /// In the order of the shipped navigation.
    pub const ALL: [Page; 11] = [
        Page::Account,
        Page::Sessions,
        Page::Appearance,
        Page::Notifications,
        Page::Preferences,
        Page::Keyboard,
        Page::Privacy,
        Page::Encryption,
        Page::Search,
        Page::Assistants,
        Page::Help,
    ];

    pub fn in_scope(self, scope: Scope) -> bool {
        match scope {
            Scope::App => matches!(
                self,
                Page::Appearance
                    | Page::Preferences
                    | Page::Keyboard
                    | Page::Search
                    | Page::Assistants
                    | Page::Help
            ),
            Scope::Account => matches!(
                self,
                Page::Account
                    | Page::Sessions
                    | Page::Notifications
                    | Page::Privacy
                    | Page::Encryption
                    | Page::Search
            ),
        }
    }

    fn title(self) -> SharedString {
        t(match self {
            Page::Account => "settings.categoryAccount",
            Page::Sessions => "settings.categorySessions",
            Page::Appearance => "settings.appearance",
            Page::Notifications => "settings.notifications",
            Page::Preferences => "settings.categoryPreferences",
            Page::Keyboard => "settings.keyboard",
            Page::Privacy => "settings.securityPrivacy",
            Page::Encryption => "trust.encryption",
            Page::Search => "settings.searchHistory",
            Page::Assistants => "settings.categoryAssistants",
            Page::Help => "settings.categoryHelp",
        })
    }

    fn id(self) -> &'static str {
        match self {
            Page::Account => "settings-account",
            Page::Sessions => "settings-sessions",
            Page::Appearance => "settings-appearance",
            Page::Notifications => "settings-notifications",
            Page::Preferences => "settings-preferences",
            Page::Keyboard => "settings-keyboard",
            Page::Privacy => "settings-privacy",
            Page::Encryption => "settings-encryption",
            Page::Search => "settings-search",
            Page::Assistants => "settings-assistants",
            Page::Help => "settings-help",
        }
    }
}

/// Below this width the page list moves above the page.
const SIDE_LIST_MIN_WIDTH: f32 = 640.;

/// Whether the page list sits beside the page for a window this wide.
fn side_by_side(window_width: f32) -> bool {
    window_width >= SIDE_LIST_MIN_WIDTH
}

pub struct SettingsDialog {
    scope: Scope,
    page: Page,
    account: Entity<account::AccountPage>,
    sessions: Entity<sessions::SessionsPage>,
    encryption: Entity<encryption::EncryptionPage>,
    notifications: Entity<notifications::NotificationsPage>,
    appearance: Entity<appearance::AppearancePage>,
    preferences: Entity<preferences::PreferencesPage>,
    keyboard: Entity<keyboard::KeyboardPage>,
    assistants: Entity<assistants::AssistantsPage>,
    help: Entity<help::HelpPage>,
    privacy: Entity<privacy::PrivacyPage>,
    search_account: Entity<search::SearchPage>,
    search_app: Entity<search::SearchPage>,
}

impl SettingsDialog {
    pub fn open(store: Entity<Store>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        Self::open_page(store, Page::Account, window, cx)
    }

    /// The settings of the app, which every account shares.
    pub fn open_app(store: Entity<Store>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        Self::open_page(store, Page::Appearance, window, cx)
    }

    pub fn open_page(
        store: Entity<Store>,
        page: Page,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        sessions::refresh(&store, cx);
        let scope = if page.in_scope(Scope::Account) {
            Scope::Account
        } else {
            Scope::App
        };
        let view = cx.new(|cx| {
            let mut this = Self::new(store, window, cx);
            this.scope = scope;
            this.page = page;
            this
        });
        view.update(cx, |this, cx| this.on_page_shown(cx));
        let content = view.clone();
        window.open_dialog(cx, move |dialog, window, cx| {
            let width = (f32::from(window.viewport_size().width) - 48.).clamp(300., 800.);
            let title = match content.read(cx).scope {
                Scope::Account => "settings.accountSettings",
                Scope::App => "settings.appSettings",
            };
            dialog
                .title(t(title))
                .w(px(width))
                .on_ok(|_, _, _| false)
                .child(content.clone())
        });
        view
    }

    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            scope: Scope::Account,
            page: Page::Account,
            account: cx.new(|cx| account::AccountPage::new(store.clone(), window, cx)),
            sessions: cx.new(|cx| sessions::SessionsPage::new(store.clone(), window, cx)),
            encryption: cx.new(|cx| encryption::EncryptionPage::new(store.clone(), window, cx)),
            notifications: cx
                .new(|cx| notifications::NotificationsPage::new(store.clone(), window, cx)),
            appearance: cx.new(|cx| appearance::AppearancePage::new(store.clone(), window, cx)),
            preferences: cx.new(|cx| preferences::PreferencesPage::new(store.clone(), window, cx)),
            keyboard: cx.new(|cx| keyboard::KeyboardPage::new(store.clone(), cx)),
            assistants: cx.new(|cx| assistants::AssistantsPage::new(store.clone(), window, cx)),
            help: cx.new(|_| help::HelpPage::default()),
            privacy: cx.new(|cx| privacy::PrivacyPage::new(store.clone(), cx)),
            search_account: cx.new(|cx| search::SearchPage::new(store.clone(), Scope::Account, cx)),
            search_app: cx.new(|cx| search::SearchPage::new(store, Scope::App, cx)),
        }
    }

    fn on_page_shown(&self, cx: &mut Context<Self>) {
        if self.page == Page::Notifications {
            self.notifications.update(cx, |page, cx| page.on_show(cx));
        }
    }

    fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page == Page::Sessions && page != Page::Sessions {
            self.sessions.update(cx, |sessions, cx| sessions.leave(cx));
        }
        self.page = page;
        self.on_page_shown(cx);
        cx.notify();
    }

    fn switch_scope(&mut self, cx: &mut Context<Self>) {
        self.scope = match self.scope {
            Scope::Account => Scope::App,
            Scope::App => Scope::Account,
        };
        if let Some(first) = Page::ALL.into_iter().find(|p| p.in_scope(self.scope)) {
            self.show(first, cx);
        }
    }

    /// One entry of the page list: a row, not a Button, so its text sits at the
    /// left like the room list.
    fn nav_item(&self, page: Page, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = page.title();
        crate::ui::list_row(page.id(), self.page == page, cx)
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(title.clone())
            // Wraps: a long translation shows whole instead of being cut.
            .py_1()
            .when(self.page == page, |this| {
                this.text_color(cx.theme().primary)
                    .font_weight(FontWeight::BOLD)
            })
            .child(div().flex_1().min_w_0().child(title))
            .on_click(cx.listener(move |this, _, _, cx| this.show(page, cx)))
    }

    /// The entry that moves to the other dialog, below the pages.
    fn scope_item(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = t(match self.scope {
            Scope::Account => "settings.appSettings",
            Scope::App => "settings.accountSettings",
        });
        crate::ui::list_row("settings-scope", false, cx)
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(title.clone())
            .py_1()
            .text_color(cx.theme().primary)
            .child(div().flex_1().min_w_0().child(title))
            .on_click(cx.listener(|this, _, _, cx| this.switch_scope(cx)))
    }
}

impl Render for SettingsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::refresh_placeholders(window, cx);
        let size = window.viewport_size();
        let wide = side_by_side(f32::from(size.width));
        // The dialog does not scroll, and zoomed text makes pages tall.
        let room = (size.height - px(150.)).clamp(px(240.), px(620.));
        let page = match (self.page, self.scope) {
            (Page::Account, _) => self.account.clone().into_any_element(),
            (Page::Sessions, _) => self.sessions.clone().into_any_element(),
            (Page::Appearance, _) => self.appearance.clone().into_any_element(),
            (Page::Notifications, _) => self.notifications.clone().into_any_element(),
            (Page::Preferences, _) => self.preferences.clone().into_any_element(),
            (Page::Keyboard, _) => self.keyboard.clone().into_any_element(),
            (Page::Assistants, _) => self.assistants.clone().into_any_element(),
            (Page::Help, _) => self.help.clone().into_any_element(),
            (Page::Privacy, _) => self.privacy.clone().into_any_element(),
            (Page::Encryption, _) => self.encryption.clone().into_any_element(),
            (Page::Search, Scope::Account) => self.search_account.clone().into_any_element(),
            (Page::Search, Scope::App) => self.search_app.clone().into_any_element(),
        };
        let pages: Vec<Page> = Page::ALL
            .into_iter()
            .filter(|p| p.in_scope(self.scope))
            .collect();
        let nav = if wide {
            v_flex()
                .id("settings-nav")
                .w(rems(10.5))
                .h_full()
                .flex_none()
                .gap_0p5()
                .pt_2()
                .pr_3()
                .border_r_1()
                .border_color(cx.theme().border)
                .children(pages.iter().map(|p| self.nav_item(*p, cx)))
                .child(div().flex_1().min_h_2())
                .child(
                    div()
                        .pt_2()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(self.scope_item(cx)),
                )
        } else {
            h_flex()
                .id("settings-nav")
                .w_full()
                .flex_wrap()
                .gap_1()
                .children(
                    pages
                        .iter()
                        .map(|p| div().w(rems(9.)).child(self.nav_item(*p, cx))),
                )
                .child(div().w(rems(9.)).child(self.scope_item(cx)))
        };
        let body = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .id("settings-scroll")
            // The scroll area clips what sticks out of it, and a focus ring is
            // drawn outside its control: leave room on every side.
            .pl(px(4.))
            .pt(px(4.))
            .pb(px(4.))
            .pr_2()
            .child(page);
        div()
            .w_full()
            .h(room)
            .flex()
            .border_t_1()
            .border_color(cx.theme().border)
            .when(wide, |this| this.flex_row().gap_4())
            .when(!wide, |this| this.flex_col().gap_3())
            .child(nav)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn the_page_list_stacks_when_narrow() {
        assert!(side_by_side(1200.));
        assert!(side_by_side(SIDE_LIST_MIN_WIDTH));
        assert!(!side_by_side(639.));
    }

    #[core::prelude::v1::test]
    fn each_dialog_shows_its_own_pages() {
        let in_scope = |scope| -> Vec<Page> {
            Page::ALL
                .into_iter()
                .filter(|p| p.in_scope(scope))
                .collect()
        };
        assert_eq!(
            in_scope(Scope::Account),
            [
                Page::Account,
                Page::Sessions,
                Page::Notifications,
                Page::Privacy,
                Page::Encryption,
                Page::Search
            ]
        );
        assert_eq!(
            in_scope(Scope::App),
            [
                Page::Appearance,
                Page::Preferences,
                Page::Keyboard,
                Page::Search,
                Page::Assistants,
                Page::Help
            ]
        );
    }

    #[core::prelude::v1::test]
    fn every_page_has_its_own_id() {
        let mut ids: Vec<_> = Page::ALL.iter().map(|p| p.id()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), Page::ALL.len());
    }
}
