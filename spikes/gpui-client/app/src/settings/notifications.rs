//! What this device does when Core raises attention: banners, sound, the Dock
//! badge, and whether a banner may show the message text. Core decides what
//! is worth a notification; these switches only say how it reaches the user.

//! Notifications, in the shipped client's three tabs, in the order a
//! notification leaves: what this device shows (banners, sound, badge), what
//! Koushi itself forwards from this device, and what the homeserver sends for
//! every device of the account. Core decides what is worth a notification;
//! these switches only say how it reaches the user.

use gpui_kit::{
    component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::state::{NotificationSettings, SessionState, SettingsPatch};

use super::{delivery::DeliveryPage, homeserver::HomeserverPage, ui};
use crate::{i18n::t, store::Store};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Os,
    Device,
    Homeserver,
}

const TABS: [(Tab, &str, &str); 3] = [
    (Tab::Os, "notifications-tab-os", "settings.notificationsOs"),
    (
        Tab::Device,
        "notifications-tab-device",
        "settings.notificationDelivery",
    ),
    (
        Tab::Homeserver,
        "notifications-tab-homeserver",
        "settings.notificationsTabHomeserver",
    ),
];

pub struct NotificationsPage {
    store: Entity<Store>,
    tab: Tab,
    delivery: Entity<DeliveryPage>,
    homeserver: Entity<HomeserverPage>,
    _observe: Subscription,
}

impl NotificationsPage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let delivery = cx.new(|cx| DeliveryPage::new(store.clone(), cx));
        let homeserver = cx.new(|cx| HomeserverPage::new(store.clone(), window, cx));
        Self {
            store,
            tab: Tab::Os,
            delivery,
            homeserver,
            _observe: observe,
        }
    }

    /// Opening the page re-reads the account's server-owned settings, so a
    /// change made in another client shows on every visit. Read only.
    pub fn on_show(&self, cx: &mut Context<Self>) {
        if matches!(self.store.read(cx).state().session, SessionState::Ready(_)) {
            self.homeserver
                .update(cx, |homeserver, cx| homeserver.load(cx));
        }
    }

    fn save(&self, change: impl FnOnce(&mut NotificationSettings), cx: &mut App) {
        let mut next = self
            .store
            .read(cx)
            .state()
            .settings
            .values
            .notifications
            .clone();
        change(&mut next);
        ui::update_settings(
            &self.store,
            cx,
            SettingsPatch {
                notifications: Some(next),
                ..Default::default()
            },
        );
    }
}

impl Render for NotificationsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let values = self
            .store
            .read(cx)
            .state()
            .settings
            .values
            .notifications
            .clone();
        let this = cx.entity();
        let row = |id: &'static str,
                   label: &'static str,
                   description: Option<&'static str>,
                   checked: bool,
                   change: fn(&mut NotificationSettings, bool),
                   cx: &App| {
            let this = this.clone();
            ui::switch_row(
                id,
                t(label),
                description.map(t),
                checked,
                move |value, _, cx| this.update(cx, |this, cx| this.save(|n| change(n, value), cx)),
                cx,
            )
        };
        let tabs = h_flex()
            .gap_1()
            .flex_wrap()
            .children(TABS.map(|(tab, id, label)| {
                let button = Button::new(id).small().label(t(label));
                let button = if self.tab == tab {
                    button.primary()
                } else {
                    button.outline()
                };
                button.on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = tab;
                    cx.notify();
                }))
            }));
        let os = crate::ui::section(t("settings.notificationsOs"), cx)
            .gap_3()
            .child(crate::ui::muted(
                t("settings.notificationsOsDescription"),
                cx,
            ))
            // No catalogue id exists for this notice (reported).
            .when(!cfg!(target_os = "macos"), |this| {
                this.child(crate::ui::muted(
                    SharedString::from(
                        "Banners, sounds and the badge are not available on this platform yet.",
                    ),
                    cx,
                ))
            })
            .child(row(
                "notify-desktop",
                "settings.notificationDesktop",
                Some("settings.notificationDesktopDescription"),
                values.desktop_notifications,
                |n, v| n.desktop_notifications = v,
                cx,
            ))
            .child(row(
                "notify-previews",
                "settings.notificationMessagePreviews",
                Some("settings.notificationMessagePreviewsDescription"),
                values.message_previews,
                |n, v| n.message_previews = v,
                cx,
            ))
            .child(row(
                "notify-sound",
                "settings.notificationSound",
                None,
                values.sound,
                |n, v| n.sound = v,
                cx,
            ))
            .child(row(
                "notify-badge",
                "settings.notificationBadges",
                None,
                values.badges,
                |n, v| n.badges = v,
                cx,
            ));
        v_flex().gap_4().child(tabs).child(match self.tab {
            Tab::Os => os.into_any_element(),
            Tab::Device => self.delivery.clone().into_any_element(),
            Tab::Homeserver => self.homeserver.clone().into_any_element(),
        })
    }
}
