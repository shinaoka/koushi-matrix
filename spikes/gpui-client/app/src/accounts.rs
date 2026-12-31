//! The accounts of this window: which tabs there are, which one is shown, and
//! what the others have to announce. Core decides all of it; see
//! `koushi_gpui_bridge::accounts`.

use futures::StreamExt as _;
use gpui_kit::*;
use koushi_gpui_bridge::accounts::{
    AccountTabId, AccountTabStatus, AccountTabSummary, AccountTabsSnapshot, Accounts, AccountsMsg,
    Banner,
};

use crate::{
    i18n::t,
    notification_permission::{Permission, Reminder},
    notifications,
};

pub enum AccountsEvent {
    /// The tab to show changed.
    Show(AccountTabId),
    IdentityMismatch,
    /// The user clicked a banner; see [`AccountTabs::take_clicked`].
    Clicked,
    /// Show the settings of the account on this tab.
    Settings(AccountTabId),
    /// Closing this tab did not remove it.
    CloseFailed(AccountTabId),
}

pub struct AccountTabs {
    accounts: Accounts,
    tabs: AccountTabsSnapshot,
    /// The tab to show, once there is one. The first may come before the
    /// window that shows it.
    show: Option<AccountTabId>,
    /// The clicked banner, until a window opens what it announced.
    clicked: Option<Banner>,
    permission: Permission,
    reminder: Reminder,
    permission_pending: bool,
    refresh_again: Option<bool>,
    _pump: Task<()>,
    // Replacing the task cancels a stale count while the session bus connects.
    #[cfg(target_os = "linux")]
    badge_update: Option<Task<()>>,
    #[cfg(target_os = "macos")]
    _activation: Option<(notifications::ActivationObserver, Task<()>)>,
}

struct Shared(WeakEntity<AccountTabs>);
impl Global for Shared {}

impl EventEmitter<AccountsEvent> for AccountTabs {}

impl AccountTabs {
    pub fn new(
        accounts: Accounts,
        mut rx: impl futures::Stream<Item = AccountsMsg> + Unpin + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.set_global(Shared(cx.weak_entity()));
        let pump = cx.spawn(async move |this, cx| {
            while let Some(msg) = rx.next().await {
                if this.update(cx, |this, cx| this.apply(msg, cx)).is_err() {
                    return;
                }
            }
        });
        #[cfg(target_os = "macos")]
        notifications::use_executor(cx.background_executor().clone());
        #[cfg(target_os = "macos")]
        let activation = notifications::observe_activation().map(|(observer, mut activated)| {
            let task = cx.spawn(async move |this, cx| {
                while activated.next().await.is_some() {
                    if this
                        .update(cx, |this, cx| this.refresh_permission(false, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            });
            (observer, task)
        });
        Self {
            tabs: accounts.tabs(),
            accounts,
            show: None,
            clicked: None,
            permission: Permission::default(),
            reminder: Reminder {
                suppressed: notifications::load_suppression(),
                ..Default::default()
            },
            permission_pending: false,
            refresh_again: None,
            _pump: pump,
            #[cfg(target_os = "linux")]
            badge_update: None,
            #[cfg(target_os = "macos")]
            _activation: activation,
        }
    }

    pub fn accounts(&self) -> &Accounts {
        &self.accounts
    }

    pub fn tabs(&self) -> &AccountTabsSnapshot {
        &self.tabs
    }

    pub fn tab(&self, id: &str) -> Option<&AccountTabSummary> {
        self.tabs.tabs.iter().find(|tab| tab.id == id)
    }

    /// Goes to the account on `tab` and opens its settings.
    pub fn open_settings(&self, tab: &AccountTabSummary, cx: &mut Context<Self>) {
        let tab = AccountTabId::from_string(tab.id.clone());
        cx.emit(AccountsEvent::Settings(tab));
    }

    pub fn to_show(&self) -> Option<AccountTabId> {
        self.show.clone()
    }

    /// A banner that was clicked and is still good.
    pub fn take_clicked(&mut self) -> Option<Banner> {
        let banner = self.clicked.take()?;
        self.accounts.is_current(&banner).then_some(banner)
    }

    pub fn permission(&self) -> Permission {
        self.permission
    }

    pub fn missing_notifications(&self, enabled: [bool; 3]) -> [bool; 3] {
        self.reminder.missing(self.permission, enabled)
    }

    pub fn dismiss_notification_notice(
        &mut self,
        permanently: Option<[bool; 3]>,
        cx: &mut Context<Self>,
    ) {
        if let Some(missing) = permanently {
            self.reminder.suppress(std::array::from_fn(|i| {
                missing[i] && self.permission.blocked(i)
            }));
            notifications::save_suppression(self.reminder.suppressed);
        } else {
            self.reminder.not_now = true;
        }
        cx.notify();
    }

    pub fn refresh_permission(&mut self, ask: bool, cx: &mut Context<Self>) {
        if self.permission_pending {
            self.refresh_again = Some(ask || self.refresh_again == Some(true));
            return;
        }
        self.permission_pending = true;
        cx.spawn(async move |this, cx| {
            let permission = if ask {
                notifications::ask_permission().await
            } else {
                notifications::permission().await
            };
            this.update(cx, |this, cx| {
                this.permission_pending = false;
                this.observe_permission(permission, cx);
                if let Some(ask) = this.refresh_again.take() {
                    this.refresh_permission(ask, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn observe_permission(&mut self, permission: Permission, cx: &mut Context<Self>) {
        let badge_changed = self.permission.blocked(2) != permission.blocked(2);
        self.permission = permission;
        if badge_changed && self.tabs.badge_count > 0 {
            self.set_badge(self.tabs.badge_count, cx);
        }
        let before = self.reminder.suppressed;
        self.reminder.observe(permission);
        if self.reminder.suppressed != before {
            notifications::save_suppression(self.reminder.suppressed);
        }
        cx.notify();
    }

    pub fn shutdown(&mut self) -> bool {
        self.accounts.shutdown()
    }

    /// Applies the unread count to a window that has just appeared.
    #[cfg(windows)]
    pub fn refresh_badge(&self) {
        notifications::set_badge(self.shown_badge(self.tabs.badge_count));
    }

    /// The count to show: none while the system blocks the badge.
    fn shown_badge(&self, count: u64) -> u64 {
        if self.permission.blocked(2) { 0 } else { count }
    }

    fn set_badge(&mut self, count: u64, _cx: &mut Context<Self>) {
        let count = self.shown_badge(count);
        #[cfg(target_os = "linux")]
        {
            self.badge_update =
                Some(_cx.spawn(async move |_, _| notifications::set_badge(count).await));
        }
        #[cfg(not(target_os = "linux"))]
        notifications::set_badge(count);
    }

    fn apply(&mut self, msg: AccountsMsg, cx: &mut Context<Self>) {
        match msg {
            AccountsMsg::Tabs(tabs) => {
                if tabs.badge_count != self.tabs.badge_count {
                    self.set_badge(tabs.badge_count, cx);
                }
                let ready = |tabs: &AccountTabsSnapshot| {
                    tabs.tabs
                        .iter()
                        .any(|tab| tab.status == AccountTabStatus::Ready)
                };
                // Not before there is an account that could announce something.
                if ready(&tabs) && !ready(&self.tabs) {
                    self.refresh_permission(true, cx);
                }
                self.tabs = tabs;
                cx.notify();
            }
            AccountsMsg::Show(tab) => {
                self.show = Some(tab.clone());
                cx.emit(AccountsEvent::Show(tab));
            }
            AccountsMsg::IdentityMismatch => cx.emit(AccountsEvent::IdentityMismatch),
            AccountsMsg::Banner(banner) => {
                let clicked = notifications::show(banner.tab.clone(), banner.payload.clone());
                cx.spawn(async move |this, cx| {
                    if !clicked.await {
                        return;
                    }
                    this.update(cx, |this, cx| {
                        // The account may have signed out in the meantime.
                        if this.accounts.is_current(&banner) {
                            this.clicked = Some(banner);
                            crate::resident::show(cx);
                            cx.emit(AccountsEvent::Clicked);
                        }
                    })
                    .ok();
                })
                .detach();
            }
            AccountsMsg::Sound(done) => {
                cx.spawn(async move |_, _cx| {
                    let permission = notifications::permission().await;
                    if !done.is_canceled() {
                        let outcome = if permission.blocked(1) {
                            koushi_gpui_bridge::state::NativeAttentionSoundOutcome::Skipped
                        } else {
                            // Linux resolves theme files and starts external players.
                            #[cfg(target_os = "linux")]
                            {
                                _cx.background_executor()
                                    .spawn(notifications::play_sound())
                                    .await
                            }
                            #[cfg(not(target_os = "linux"))]
                            {
                                notifications::play_sound().await
                            }
                        };
                        let _ = done.send(outcome);
                    }
                })
                .detach();
            }
            AccountsMsg::ClearBanners(tab) => {
                let ready = self
                    .tab(tab.as_str())
                    .is_some_and(|tab| tab.status == AccountTabStatus::Ready);
                notifications::clear(&tab, !ready, cx);
            }
            AccountsMsg::CloseResult { tab, closed } => {
                if !closed {
                    cx.emit(AccountsEvent::CloseFailed(tab));
                }
            }
        }
    }
}

pub fn tabs(cx: &App) -> Option<Entity<AccountTabs>> {
    cx.try_global::<Shared>()
        .and_then(|shared| shared.0.upgrade())
}

/// How many accounts are signed in here. With more than one, whatever is sent
/// says which account sends it.
pub fn signed_in(cx: &App) -> usize {
    tabs(cx).map_or(0, |tabs| {
        let tabs = &tabs.read(cx).tabs.tabs;
        tabs.iter().filter(|tab| tab.account_key.is_some()).count()
    })
}

/// What a tab is called: the display name, or the user's part of the id.
pub fn tab_label(tab: &AccountTabSummary) -> SharedString {
    let name = tab.display_name.as_deref().map(str::trim);
    if let Some(name) = name.filter(|name| !name.is_empty()) {
        return name.to_owned().into();
    }
    let user = tab
        .account_key
        .as_deref()
        .and_then(|id| id.trim_start_matches('@').split(':').next());
    match user {
        Some(user) if !user.is_empty() => user.to_owned().into(),
        _ => t("accountTabs.addAccount"),
    }
}

/// The host of a homeserver address, without scheme and port.
pub fn server_name(homeserver: &str) -> &str {
    let rest = homeserver
        .split_once("://")
        .map_or(homeserver, |(_, rest)| rest);
    let host = rest.split('/').next().unwrap_or(rest);
    match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    }
}

#[cfg(test)]
mod tests {
    use super::server_name;

    #[core::prelude::v1::test]
    fn a_server_is_named_by_its_host() {
        assert_eq!(server_name("https://example.invalid/"), "example.invalid");
        assert_eq!(server_name("http://127.0.0.1:8008"), "127.0.0.1");
        assert_eq!(server_name("http://[::1]:8008/x"), "[::1]");
        assert_eq!(server_name("example.invalid"), "example.invalid");
    }
}
