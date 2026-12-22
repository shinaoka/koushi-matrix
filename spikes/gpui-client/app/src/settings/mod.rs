//! Settings: pages with a side list (stacked when the window is narrow). Every
//! preference is saved through Core's `UpdateSettings`; nothing is kept here
//! except which page is showing.

mod account;
mod appearance;
mod encryption;
mod keyboard;
mod language;
mod notifications;
mod sessions;
pub mod ui;
pub(crate) mod uia;

use gpui_kit::{
    component::{
        ActiveTheme as _, Selectable as _, Sizable as _, Theme, ThemeMode, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::state::{SessionState, ThemePreference};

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

/// Asks before signing out, naming what is lost.
pub fn confirm_sign_out(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    let account = match &store.read(cx).state().session {
        SessionState::Ready(info) | SessionState::Locked(info) => info.user_id.clone(),
        _ => String::new(),
    };
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let store = store.clone();
        dialog
            .title(tf("settings.signOutAccountTitle", &[("account", &account)]))
            .description(t("settings.signOutBody"))
            .ok_text(t("settings.signOutConfirmAction"))
            .ok_variant(ButtonVariant::Danger)
            .show_cancel(true)
            .cancel_text(t("action.cancel"))
            .on_ok(move |_, window, cx| {
                Sidebar::sign_out(&store, cx);
                window.close_all_dialogs(cx);
                true
            })
    });
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Page {
    Account,
    Sessions,
    Encryption,
    Notifications,
    Appearance,
    Language,
    Keyboard,
}

impl Page {
    pub const ALL: [Page; 7] = [
        Page::Account,
        Page::Sessions,
        Page::Encryption,
        Page::Notifications,
        Page::Appearance,
        Page::Language,
        Page::Keyboard,
    ];

    fn title(self) -> SharedString {
        t(match self {
            Page::Account => "settings.categoryAccount",
            Page::Sessions => "settings.categorySessions",
            Page::Encryption => "trust.encryption",
            Page::Notifications => "settings.notifications",
            Page::Appearance => "settings.appearance",
            Page::Language => "settings.language",
            Page::Keyboard => "settings.keyboard",
        })
    }

    fn id(self) -> &'static str {
        match self {
            Page::Account => "settings-account",
            Page::Sessions => "settings-sessions",
            Page::Encryption => "settings-encryption",
            Page::Notifications => "settings-notifications",
            Page::Appearance => "settings-appearance",
            Page::Language => "settings-language",
            Page::Keyboard => "settings-keyboard",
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
    page: Page,
    account: Entity<account::AccountPage>,
    sessions: Entity<sessions::SessionsPage>,
    encryption: Entity<encryption::EncryptionPage>,
    notifications: Entity<notifications::NotificationsPage>,
    appearance: Entity<appearance::AppearancePage>,
    language: Entity<language::LanguagePage>,
    keyboard: Entity<keyboard::KeyboardPage>,
}

impl SettingsDialog {
    pub fn open(store: Entity<Store>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        Self::open_page(store, Page::Account, window, cx)
    }

    pub fn open_page(
        store: Entity<Store>,
        page: Page,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        sessions::refresh(&store, cx);
        let view = cx.new(|cx| {
            let mut this = Self::new(store, window, cx);
            this.page = page;
            this
        });
        let content = view.clone();
        window.open_dialog(cx, move |dialog, window, _| {
            let width = (f32::from(window.viewport_size().width) - 48.).clamp(300., 800.);
            dialog
                .title(t("settings.accountSettings"))
                .w(px(width))
                .on_ok(|_, _, _| false)
                .child(content.clone())
        });
        view
    }

    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            page: Page::Account,
            account: cx.new(|cx| account::AccountPage::new(store.clone(), window, cx)),
            sessions: cx.new(|cx| sessions::SessionsPage::new(store.clone(), window, cx)),
            encryption: cx.new(|cx| encryption::EncryptionPage::new(store.clone(), window, cx)),
            notifications: cx.new(|cx| notifications::NotificationsPage::new(store.clone(), cx)),
            appearance: cx.new(|cx| appearance::AppearancePage::new(store.clone(), window, cx)),
            language: cx.new(|cx| language::LanguagePage::new(store.clone(), cx)),
            keyboard: cx.new(|cx| keyboard::KeyboardPage::new(store, cx)),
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
            .child(crate::ui::label(title))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.page = page;
                cx.notify();
            }))
    }
}

impl Render for SettingsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = window.viewport_size();
        let wide = side_by_side(f32::from(size.width));
        // The dialog does not scroll, and zoomed text makes pages tall.
        let room = (size.height - px(150.)).clamp(px(240.), px(620.));
        let page = match self.page {
            Page::Account => self.account.clone().into_any_element(),
            Page::Sessions => self.sessions.clone().into_any_element(),
            Page::Encryption => self.encryption.clone().into_any_element(),
            Page::Notifications => self.notifications.clone().into_any_element(),
            Page::Appearance => self.appearance.clone().into_any_element(),
            Page::Language => self.language.clone().into_any_element(),
            Page::Keyboard => self.keyboard.clone().into_any_element(),
        };
        let nav = if wide {
            v_flex()
                .id("settings-nav")
                .w(rems(10.))
                .flex_none()
                .gap_0p5()
                .children(Page::ALL.map(|p| self.nav_item(p, cx)))
        } else {
            h_flex()
                .id("settings-nav")
                .w_full()
                .flex_wrap()
                .gap_1()
                .children(Page::ALL.map(|p| div().w(rems(9.)).child(self.nav_item(p, cx))))
        };
        let body = div()
            .id("settings-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .pr_2()
            .child(page);
        div()
            .w_full()
            .h(room)
            .flex()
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
    fn every_page_has_its_own_id() {
        let mut ids: Vec<_> = Page::ALL.iter().map(|p| p.id()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), Page::ALL.len());
    }
}
