//! Signing in: which servers this build may talk to, how a server wants to be
//! signed in to, and the way through the browser.
//!
//! Core makes the authorization and matches the answer to the tab that asked;
//! the desktop only opens the browser and hands back the address it returned.

use std::sync::{Arc, Weak};

use koushi_core::account_runtime_manager::{
    AccountTabId, OidcCallbackCorrelation, is_browser_authorization_url, is_oidc_callback,
};
use koushi_protocol::{AccountCommand, CoreCommand, RequestId};
use koushi_state::{AuthSecret, DelegatedAuthMethod, LoginRequest};

use crate::{
    Bridge,
    accounts::{Accounts, Inner, PLATFORM},
};

/// Where the browser returns to. An official build takes over the scheme of
/// the Tauri client. Any other build has its own, so that neither receives the
/// other's answers. `scripts/bundle-macos.sh` registers it.
pub const REDIRECT_URI: &str = if cfg!(feature = "official") {
    "com.github.shinaoka.koushi-matrix:/auth/callback"
} else {
    "com.github.shinaoka.koushi-gpui:/auth/callback"
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoginRefusal {
    /// This build keeps credentials in files, for disposable local servers.
    NotLoopback,
    /// The account has a tab already, which is shown instead.
    SignedInAlready,
}

/// The browser would not be given this address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnsafeAuthorizationUrl;

pub fn is_loopback(homeserver: &str) -> bool {
    let rest = homeserver
        .strip_prefix("http://")
        .or_else(|| homeserver.strip_prefix("https://"))
        .unwrap_or(homeserver);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return false;
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

impl Bridge {
    /// Whether only servers on this computer are allowed.
    pub fn is_local_only(&self) -> bool {
        self.local_only
    }

    fn admit(&self, homeserver: &str) -> Result<(), LoginRefusal> {
        if self.local_only && !is_loopback(homeserver) {
            return Err(LoginRefusal::NotLoopback);
        }
        Ok(())
    }

    /// Asks the server how it wants to be signed in to; the answer comes in
    /// `AppState::auth`.
    pub fn discover_login(&self, homeserver: String) -> Result<RequestId, LoginRefusal> {
        self.admit(&homeserver)?;
        Ok(self.send(|request_id| {
            CoreCommand::Account(AccountCommand::DiscoverLogin {
                request_id,
                homeserver,
            })
        }))
    }

    pub fn login(
        &self,
        homeserver: String,
        username: String,
        password: String,
        device_name: Option<String>,
    ) -> Result<RequestId, LoginRefusal> {
        self.admit(&homeserver)?;
        if (self.open_elsewhere)(&homeserver, &username) {
            return Err(LoginRefusal::SignedInAlready);
        }
        Ok(self.send(|request_id| {
            CoreCommand::Account(AccountCommand::LoginPassword {
                request_id,
                request: LoginRequest {
                    homeserver,
                    username,
                    password: AuthSecret::new(password),
                    device_display_name: device_name,
                },
                platform: PLATFORM,
            })
        }))
    }

    /// Asks for an authorization. Core answers this request with
    /// `OidcAuthorizationCreated`, which goes to [`Self::expect_browser`].
    /// With `create_account` the browser starts with the page for a new one.
    pub fn start_browser_sign_in(
        &self,
        homeserver: String,
        method: DelegatedAuthMethod,
        create_account: bool,
        device_name: Option<String>,
    ) -> Result<RequestId, LoginRefusal> {
        self.admit(&homeserver)?;
        Ok(self.send(|request_id| {
            CoreCommand::Account(AccountCommand::StartOidcLogin {
                request_id,
                homeserver,
                method,
                redirect_uri: REDIRECT_URI.to_owned(),
                create_account,
                device_display_name: device_name,
            })
        }))
    }

    /// Before the browser opens `authorization_url`: from now on an answer
    /// that repeats `state` signs this tab in.
    pub fn expect_browser(
        &self,
        authorization_url: &str,
        state: String,
    ) -> Result<(), UnsafeAuthorizationUrl> {
        if !is_browser_authorization_url(authorization_url) {
            return Err(UnsafeAuthorizationUrl);
        }
        if let Some(accounts) = self.accounts.upgrade() {
            accounts.manager.register_oidc_attempt(&self.tab, state);
        }
        Ok(())
    }

    /// An answer that still comes after this is ignored.
    pub fn cancel_browser_sign_in(&self) {
        if let Some(accounts) = self.accounts.upgrade() {
            accounts.manager.forget_oidc_attempts_for_tab(&self.tab);
        }
        self.send(|request_id| {
            CoreCommand::Account(AccountCommand::CancelOidcLogin { request_id })
        });
    }
}

/// Whether the browser returned to this build with `url`.
pub fn is_browser_return(url: &str) -> bool {
    is_oidc_callback(url, REDIRECT_URI)
}

/// Takes the addresses the system opens this app with.
#[derive(Clone)]
pub struct BrowserReturn(Weak<Inner>);

impl BrowserReturn {
    /// The tab `url` signs in, which is told to go on. `None` for anything
    /// that is not the one answer some tab waits for.
    pub fn open(&self, url: &str) -> Option<AccountTabId> {
        if !is_browser_return(url) {
            return None;
        }
        let accounts = self.0.upgrade()?;
        let correlation = OidcCallbackCorrelation::from_callback(url)?;
        let tab = accounts.manager.take_oidc_attempt(correlation)?;
        let connection = accounts.manager.tab_connection_without_events(&tab)?;
        let callback_url = url.to_owned();
        accounts.runtime.spawn(async move {
            let request_id = connection.next_request_id();
            let _ = connection
                .command(CoreCommand::Account(AccountCommand::CompleteOidcLogin {
                    request_id,
                    callback_url,
                    platform: PLATFORM,
                }))
                .await;
        });
        accounts.select(tab.clone());
        Some(tab)
    }
}

impl Accounts {
    pub fn browser_return(&self) -> BrowserReturn {
        BrowserReturn(Arc::downgrade(&self.inner))
    }
}
