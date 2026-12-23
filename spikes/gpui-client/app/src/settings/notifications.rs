//! Notifications, in the shipped client's three tabs, in the order a
//! notification leaves: what this device shows (banners, sound, badge), what
//! Koushi itself forwards from this device, and what the homeserver sends for
//! every device of the account. Core decides what is worth a notification;
//! these switches only say how it reaches the user.

use gpui_kit::{
    component::{ActiveTheme as _, Sizable as _, button::Button, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::state::{NotificationSettings, SessionState, SettingsPatch};

use super::{delivery::DeliveryPage, homeserver::HomeserverPage, ui};
use crate::{
    i18n::t,
    notifications::{self, Permission},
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

pub struct NotificationsPage {
    store: Entity<Store>,
    tab: Tab,
    delivery: Entity<DeliveryPage>,
    homeserver: Entity<HomeserverPage>,
    permission: Permission,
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
            permission: Permission::Unknown,
            _observe: observe,
        }
    }

    /// Opening the page re-reads the account's server-owned settings, so a
    /// change made in another client shows on every visit. Read only.
    pub fn on_show(&mut self, cx: &mut Context<Self>) {
        self.follow(notifications::permission(), cx);
        if matches!(self.store.read(cx).state().session, SessionState::Ready(_)) {
            self.homeserver
                .update(cx, |homeserver, cx| homeserver.load(cx));
        }
    }

    /// Shows what the system allows once it is known.
    fn follow(
        &self,
        permission: impl Future<Output = Permission> + 'static,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let permission = permission.await;
            this.update(cx, |this, cx| this.set_permission(permission, cx))
                .ok();
        })
        .detach();
    }

    pub fn set_permission(&mut self, permission: Permission, cx: &mut Context<Self>) {
        self.permission = permission;
        cx.notify();
    }

    /// The system hides banners and the badge without its permission.
    fn permission_notice(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (text, action) = match self.permission {
            Permission::Allowed | Permission::Unknown => return None,
            Permission::Denied => (
                "settings.notificationOsPermissionDenied",
                "settings.notificationOsPermissionOpenSettings",
            ),
            Permission::Undecided => (
                "settings.notificationOsPermissionNotDetermined",
                "settings.notificationOsPermissionAllow",
            ),
        };
        let denied = self.permission == Permission::Denied;
        Some(
            v_flex()
                .gap_2()
                .items_start()
                .child(
                    div()
                        .text_sm()
                        .text_color(if denied {
                            cx.theme().danger
                        } else {
                            cx.theme().muted_foreground
                        })
                        .child(t(text)),
                )
                .child(
                    Button::new("notify-permission")
                        .small()
                        .outline()
                        .label(t(action))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if denied {
                                notifications::open_system_settings();
                            } else {
                                this.follow(notifications::ask_permission(), cx);
                            }
                        })),
                ),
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
            .children(
                (values.desktop_notifications || values.badges)
                    .then(|| self.permission_notice(cx))
                    .flatten(),
            )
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
