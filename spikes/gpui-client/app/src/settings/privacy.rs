//! What this account tells others and fetches for them: link previews, read
//! receipts and typing. Core owns the values; the switches read them back
//! each frame, so a change Core refused never looks set.

use gpui_kit::{component::v_flex, prelude::FluentBuilder as _, *};
use koushi_gpui_bridge::state::{DisplaySettings, NotificationSettings, SettingsPatch};

use super::ui;
use crate::{i18n::t, store::Store};

pub struct PrivacyPage {
    store: Entity<Store>,
    _observe: Subscription,
}

impl PrivacyPage {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            _observe: observe,
        }
    }

    fn save_display(&self, change: impl FnOnce(&mut DisplaySettings), cx: &mut App) {
        let mut next = self.store.read(cx).state().settings.values.display.clone();
        change(&mut next);
        ui::update_settings(
            &self.store,
            cx,
            SettingsPatch {
                display: Some(next),
                ..Default::default()
            },
        );
    }

    fn save_notifications(&self, change: impl FnOnce(&mut NotificationSettings), cx: &mut App) {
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

impl Render for PrivacyPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let values = self.store.read(cx).state().settings.values.clone();
        let (display, notifications) = (values.display, values.notifications);
        let this = cx.entity();
        let display_row = |id: &'static str,
                           icon: &'static str,
                           label: &'static str,
                           description: Option<&'static str>,
                           checked: bool,
                           change: fn(&mut DisplaySettings, bool),
                           cx: &App| {
            let this = this.clone();
            ui::switch_card(
                id,
                Some(icon),
                t(label),
                description.map(t),
                checked,
                false,
                move |value, _, cx| {
                    this.update(cx, |this, cx| this.save_display(|d| change(d, value), cx))
                },
                cx,
            )
        };
        let notification_row = |id: &'static str,
                                icon: &'static str,
                                label: &'static str,
                                checked: bool,
                                change: fn(&mut NotificationSettings, bool),
                                cx: &App| {
            let this = this.clone();
            ui::switch_card(
                id,
                Some(icon),
                t(label),
                None,
                checked,
                false,
                move |value, _, cx| {
                    this.update(cx, |this, cx| {
                        this.save_notifications(|n| change(n, value), cx)
                    })
                },
                cx,
            )
        };
        v_flex().gap_5().child(
            ui::section(t("settings.messagingPrivacy"), cx)
                .child(display_row(
                    "url-previews",
                    "icons/link.svg",
                    "settings.urlPreviewsUnencrypted",
                    Some("settings.urlPreviewsUnencryptedDescription"),
                    display.url_previews_enabled,
                    |d, v| d.url_previews_enabled = v,
                    cx,
                ))
                .child(display_row(
                    "url-previews-encrypted",
                    "icons/link.svg",
                    "settings.urlPreviewsEncrypted",
                    Some("settings.urlPreviewsEncryptedDescription"),
                    display.encrypted_url_previews_enabled,
                    |d, v| d.encrypted_url_previews_enabled = v,
                    cx,
                ))
                .when(display.encrypted_url_previews_enabled, |this| {
                    this.child(crate::ui::muted(
                        t("settings.urlPreviewsEncryptedNotice"),
                        cx,
                    ))
                })
                .child(notification_row(
                    "send-receipts",
                    "icons/check.svg",
                    "settings.sendReadReceipts",
                    notifications.send_read_receipts,
                    |n, v| n.send_read_receipts = v,
                    cx,
                ))
                .child(notification_row(
                    "send-typing",
                    "icons/pencil.svg",
                    "settings.sendTypingNotifications",
                    notifications.send_typing_notifications,
                    |n, v| n.send_typing_notifications = v,
                    cx,
                )),
        )
    }
}
