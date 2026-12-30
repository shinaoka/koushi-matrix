//! Several accounts at once, against the disposable local homeserver. See
//! `features.rs` for how to run it.

mod common;

use std::time::{Duration, Instant};

use common::{Client, TempDir, WAIT, fresh_viewer};
use futures_channel::mpsc::UnboundedReceiver;
use koushi_gpui_bridge::{
    LoginRefusal,
    accounts::{
        AccountTabId, AccountTabStatus, AccountTabsSnapshot, Accounts, AccountsMsg, Banner,
        Credentials,
    },
    state::{NativeAttentionSoundOutcome, SessionState},
};

/// The part of the app that draws the account tabs.
struct Shell {
    accounts: Accounts,
    rx: UnboundedReceiver<AccountsMsg>,
    tabs: AccountTabsSnapshot,
    show: Option<AccountTabId>,
    banners: Vec<Banner>,
    sounds: usize,
}

impl Shell {
    fn start(dir: &TempDir) -> Self {
        let (accounts, rx) = Accounts::start(dir.0.clone(), Credentials::Files).unwrap();
        accounts.restore();
        Self {
            tabs: accounts.tabs(),
            accounts,
            rx,
            show: None,
            banners: Vec::new(),
            sounds: 0,
        }
    }

    fn until(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let start = Instant::now();
        loop {
            while let Ok(msg) = self.rx.try_recv() {
                match msg {
                    AccountsMsg::Tabs(tabs) => self.tabs = tabs,
                    AccountsMsg::Show(tab) => self.show = Some(tab),
                    AccountsMsg::Banner(banner) => self.banners.push(banner),
                    AccountsMsg::Sound(done) => {
                        self.sounds += 1;
                        let _ = done.send(NativeAttentionSoundOutcome::Played);
                    }
                    AccountsMsg::ClearBanners(tab) => self.banners.retain(|b| b.tab != tab),
                    AccountsMsg::CloseResult { .. } => {}
                    AccountsMsg::IdentityMismatch => panic!("identity mismatch"),
                }
            }
            if done(self) {
                eprintln!("{what}: {} ms", start.elapsed().as_millis());
                return;
            }
            assert!(
                start.elapsed() < WAIT,
                "timed out waiting for {what}: {:?}",
                self.tabs
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The client of the tab Core says to show next.
    fn shown(&mut self) -> Client {
        self.until("a tab to show", |this| this.show.is_some());
        self.show = None;
        let (bridge, rx) = self.accounts.open();
        Client::over(bridge, rx)
    }

    fn unread(&self, tab: &str) -> u64 {
        let tab = self.tabs.tabs.iter().find(|t| t.id == tab);
        tab.expect("the tab exists").unread_count
    }
}

fn user(client: &Client) -> String {
    match client.bridge.snapshot().session {
        SessionState::Ready(info) => info.user_id,
        other => panic!("not signed in: {other:?}"),
    }
}

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn two_accounts_side_by_side() {
    let dir = TempDir::new("accounts");
    let (one, two) = (fresh_viewer("one"), fresh_viewer("two"));
    let mut shell = Shell::start(&dir);
    let mut client = shell.shown();
    client.sign_in_new(&one);
    let first_user = user(&client);
    shell.until("the first account's tab", |s| {
        s.tabs
            .tabs
            .iter()
            .any(|t| t.status == AccountTabStatus::Ready)
    });
    let first = shell.tabs.selected_tab_id.clone();

    // A second account; the first goes on receiving behind it.
    shell.accounts.add();
    drop(client);
    let mut client = shell.shown();
    assert!(matches!(
        client.bridge.snapshot().session,
        SessionState::SignedOut
    ));
    let (state, _) = client.sign_in_new(&two);
    let second_user = user(&client);
    assert_ne!(first_user, second_user);
    let second = shell.accounts.tabs().selected_tab_id;
    assert_ne!(first, second);
    shell.accounts.set_focused(true);

    let before = shell.unread(&first);
    let key = client.open(&state, "General");
    client.until("General", |c, _| c.views[&key].model.loaded);
    client.say(&key, &format!("for {first_user}"));
    shell.until("the hidden account to count it", |s| {
        s.unread(&first) > before
    });
    shell.until("a banner for the hidden account", |s| {
        s.banners
            .iter()
            .any(|b| b.tab.as_str() == first && b.account.0 == first_user)
    });
    shell.until("its sound", |s| s.sounds > 0);
    assert!(shell.accounts.is_current(&shell.banners[0]));

    shell
        .accounts
        .select(AccountTabId::from_string(first.clone()));
    drop(client);
    let client = shell.shown();
    assert_eq!(user(&client), first_user);

    // Signing in to it again shows the tab it has.
    shell.accounts.add();
    drop(client);
    let client = shell.shown();
    let spare = shell.accounts.tabs().selected_tab_id;
    let again = client.bridge.login(
        one.homeserver.clone(),
        one.username.clone(),
        one.password.clone(),
        None,
    );
    assert_eq!(again, Err(LoginRefusal::SignedInAlready));
    drop(client);
    let client = shell.shown();
    assert_eq!(user(&client), first_user);
    shell.accounts.close(AccountTabId::from_string(spare));
    shell.until("the spare tab to go", |s| s.tabs.tabs.len() == 2);

    // Both come back, with the one last used in front.
    drop(client);
    shell.accounts.shutdown();
    let mut shell = Shell::start(&dir);
    let mut client = shell.shown();
    client.until("the restored session", |_, s| {
        matches!(s.session, SessionState::Ready(_))
    });
    assert_eq!(user(&client), first_user);
    shell.until("both accounts to be ready", |s| {
        s.tabs.tabs.len() == 2
            && s.tabs
                .tabs
                .iter()
                .all(|t| t.status == AccountTabStatus::Ready)
    });

    // A signed-out account leaves with its tab.
    client.bridge.logout();
    client.until("signed out", |_, s| {
        matches!(s.session, SessionState::SignedOut)
    });
    let gone = shell.accounts.tabs().selected_tab_id;
    shell.accounts.close(AccountTabId::from_string(gone));
    drop(client);
    let client = shell.shown();
    assert_eq!(user(&client), second_user);
    shell.until("one account to be left", |s| s.tabs.tabs.len() == 1);
}
