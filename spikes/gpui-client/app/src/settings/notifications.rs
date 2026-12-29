//! Notifications, in the shipped client's three tabs, in the order a
//! notification leaves: what this device shows (banners, sound, badge), what
//! Koushi itself forwards from this device, and what the homeserver sends for
//! every device of the account. Core decides what is worth a notification;
//! these switches only say how it reaches the user.

use gpui_kit::{
    base::TestTextExt as _,
    component::{Sizable as _, button::Button, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::state::{NotificationSettings, SessionState, SettingsPatch};

use super::{delivery::DeliveryPage, homeserver::HomeserverPage, ui};
use crate::{
    i18n::t,
    notification_permission::{CONSEQUENCES, Permission, Status},
    notifications,
    store::Store,
};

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

const OS_NOTIFICATIONS_SUPPORTED: bool =
    cfg!(any(target_os = "macos", target_os = "linux", windows));

pub struct NotificationsPage {
    store: Entity<Store>,
    tab: Tab,
    os_notifications_supported: bool,
    delivery: Entity<DeliveryPage>,
    homeserver: Entity<HomeserverPage>,
    _observe_permission: Option<Subscription>,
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
            os_notifications_supported: OS_NOTIFICATIONS_SUPPORTED,
            delivery,
            homeserver,
            _observe_permission: crate::accounts::tabs(cx)
                .map(|tabs| cx.observe(&tabs, |_, _, cx| cx.notify())),
            _observe: observe,
        }
    }

    pub fn set_os_notifications_supported(&mut self, supported: bool, cx: &mut Context<Self>) {
        self.os_notifications_supported = supported;
        cx.notify();
    }

    /// Opening the page re-reads the account's server-owned settings, so a
    /// change made in another client shows on every visit. Read only.
    pub fn on_show(&mut self, cx: &mut Context<Self>) {
        if let Some(tabs) = crate::accounts::tabs(cx) {
            tabs.update(cx, |tabs, cx| tabs.refresh_permission(false, cx));
        }
        if matches!(self.store.read(cx).state().session, SessionState::Ready(_)) {
            self.homeserver
                .update(cx, |homeserver, cx| homeserver.load(cx));
        }
    }

    fn permission_action(permission: Permission) -> Option<Button> {
        let ask = permission.status == Status::Undecided;
        if !ask && !(0..3).any(|i| permission.blocked(i)) {
            return None;
        }
        Some(
            Button::new("notify-permission")
                .small()
                .outline()
                .label(t(if ask {
                    "settings.notificationOsPermissionAllow"
                } else {
                    "settings.notificationOsPermissionOpenSettings"
                }))
                .on_click(move |_, _, cx| {
                    if ask {
                        if let Some(tabs) = crate::accounts::tabs(cx) {
                            tabs.update(cx, |tabs, cx| tabs.refresh_permission(true, cx));
                        }
                    } else {
                        notifications::open_system_settings();
                    }
                }),
        )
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
        let permission = crate::accounts::tabs(cx)
            .map_or_else(Permission::default, |tabs| tabs.read(cx).permission());
        let status_text = |i| permission.blocked(i).then(|| CONSEQUENCES[i]);
        let this = cx.entity();
        let row = |id: &'static str,
                   label: &'static str,
                   description: Option<&'static str>,
                   checked: bool,
                   change: fn(&mut NotificationSettings, bool),
                   cx: &App| {
            let this = this.clone();
            ui::switch_card(
                id,
                Some("icons/bell.svg"),
                t(label),
                description.map(t),
                checked,
                false,
                move |value, _, cx| this.update(cx, |this, cx| this.save(|n| change(n, value), cx)),
                cx,
            )
        };
        let tabs = {
            let this = cx.entity();
            ui::segmented(
                "notifications-tab",
                TABS.map(|(_, _, label)| t(label)),
                TABS.iter().position(|(tab, _, _)| *tab == self.tab),
                move |index, _, cx| {
                    this.update(cx, |this, cx| {
                        this.tab = TABS[index].0;
                        cx.notify();
                    })
                },
                cx,
            )
        };
        let os = ui::section(t("settings.notificationsOs"), cx)
            .child(crate::ui::muted(
                t("settings.notificationsOsDescription"),
                cx,
            ))
            .when(permission.status == Status::Undecided, |this| {
                this.child(crate::ui::muted(
                    t("settings.notificationOsPermissionNotDetermined"),
                    cx,
                ))
            })
            .children(Self::permission_action(permission).map(|button| button.self_start()))
            .when(!self.os_notifications_supported, |this| {
                let notice = t("settings.notificationsOsUnsupported");
                this.child(crate::ui::muted(notice.clone(), cx).test_text(notice))
            })
            .child(row(
                "notify-desktop",
                "settings.notificationDesktop",
                status_text(0).or(Some("settings.notificationDesktopDescription")),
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
                status_text(1),
                values.sound,
                |n, v| n.sound = v,
                cx,
            ))
            .child(row(
                "notify-badge",
                "settings.notificationBadges",
                status_text(2),
                values.badges,
                |n, v| n.badges = v,
                cx,
            ));
        v_flex()
            .gap_4()
            .child(ui::section(t("settings.notifications"), cx).child(tabs))
            .child(match self.tab {
                Tab::Os => os.into_any_element(),
                Tab::Device => self.delivery.clone().into_any_element(),
                Tab::Homeserver => self.homeserver.clone().into_any_element(),
            })
    }
}

#[cfg(test)]
mod tests {
    #[core::prelude::v1::test]
    fn unsupported_platform_notice_exists_in_every_catalogue() {
        crate::i18n::assert_in_every_catalogue("settings.notificationsOsUnsupported");
    }
}
