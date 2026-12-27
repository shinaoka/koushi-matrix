//! Signing in through the browser, from the form to the session, against a
//! small OAuth server on this computer. The test plays the browser.

extern crate gpui_kit as gpui;

#[path = "../../../../crates/koushi-core-testkit/tests/support/oauth_fixture.rs"]
mod oauth_fixture;

use std::time::{Duration, Instant};

use futures::StreamExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext, VisualTestContext, component::Root};
use koushi_gpui_bridge::{
    accounts::{Accounts, AccountsMsg, Credentials},
    sign_in::REDIRECT_URI,
    state::SessionState,
};
use koushi_gpui_client::{
    Login,
    accounts::AccountTabs,
    resident::{self, Address, Ask},
    session::SessionView,
    store::Store,
};
use oauth_fixture::{OAUTH_USER_ID, OauthFixture, TokenExchangeMode, with_state};

fn exists(cx: &mut VisualTestContext, id: &'static str) -> bool {
    cx.update(|window, _| window.try_find(id).is_some())
}

/// Core works on threads of its own, the form on the test's clock.
fn until(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let start = Instant::now();
    loop {
        cx.executor().advance_clock(Duration::from_millis(20));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        if done(cx) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn the_browser_signs_in_the_tab_that_opened_it(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    let server = OauthFixture::start();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-browser-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut accounts, mut events) = Accounts::start(dir.clone(), Credentials::Files).unwrap();
    accounts.restore();
    futures::executor::block_on(async {
        while !matches!(events.next().await, Some(AccountsMsg::Show(_))) {}
    });
    let (bridge, rx) = accounts.open();
    let store = cx.new(|cx| Store::new(bridge, rx, cx));
    let login = Login {
        default_server: Some(server.homeserver.clone()),
        ..Login::default()
    };
    let shared = store.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| SessionView::new(shared, Some(login), window, cx));
        Root::new(view, window, cx)
    });

    // The server only signs in through the browser: nothing else is asked.
    until(cx, "the server's answer", |cx| {
        exists(cx, "browser-sign-in")
    });
    assert!(!exists(cx, "sign-in"));

    // The details are there for another server only, and can be left again.
    assert!(!exists(cx, "default-server") && !exists(cx, "server-from-id"));
    cx.update(|window, cx| window.click("other-server", cx));
    until(cx, "the details", |cx| exists(cx, "server-from-id"));
    assert!(!exists(cx, "browser-sign-in") && !exists(cx, "other-server"));
    cx.update(|window, cx| window.click("default-server", cx));
    until(cx, "the short form", |cx| exists(cx, "browser-sign-in"));

    // An attempt that was cancelled no longer counts.
    cx.update(|window, cx| window.click("browser-sign-in", cx));
    until(cx, "the browser", |cx| cx.opened_url().is_some());
    let sign_in = cx.opened_url().unwrap();
    assert!(!sign_in.contains("prompt="));
    let abandoned = server.authorize(&sign_in).unwrap();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.update(|window, cx| window.click("cancel-browser", cx));
    cx.run_until_parked();
    let browser = accounts.browser_return();
    assert!(browser.open(&abandoned).is_none());

    // A server that refuses the answer is reported, and there is a next time.
    let before = cx.opened_url();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.update(|window, cx| window.click("browser-sign-in", cx));
    until(cx, "the browser to be refused", |cx| {
        cx.opened_url() != before
    });
    server.set_token_exchange_mode(TokenExchangeMode::Reject);
    let refused = server.authorize(&cx.opened_url().unwrap()).unwrap();
    assert!(browser.open(&refused).is_some());
    until(cx, "the refusal", |cx| {
        store.read_with(cx, |store, _| {
            let state = store.state();
            matches!(state.session, SessionState::SignedOut) && !state.errors.is_empty()
        }) && exists(cx, "session-problem")
            && exists(cx, "browser-sign-in")
    });
    server.set_token_exchange_mode(TokenExchangeMode::Issue);

    let before = cx.opened_url();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.update(|window, cx| window.click("create-account", cx));
    until(cx, "the browser again", |cx| cx.opened_url() != before);
    // A new account starts with the server's page for one, and comes back here.
    assert!(cx.opened_url().unwrap().contains("prompt=create"));
    let answer = server.authorize(&cx.opened_url().unwrap()).unwrap();
    assert!(answer.starts_with(REDIRECT_URI));

    // Neither a forged answer nor one for the other client is taken.
    assert!(browser.open(&with_state(&answer, "forged")).is_none());
    let other = answer.replace("koushi-gpui:", "koushi-matrix:");
    assert!(browser.open(&other).is_none());

    assert!(browser.open(&answer).is_some());
    assert!(browser.open(&answer).is_none(), "an answer counts once");
    until(cx, "the session", |cx| {
        store.read_with(cx, |store, _| {
            let account = store.state().session.account_info();
            account.is_some_and(|info| info.user_id == OAUTH_USER_ID)
        })
    });
    accounts.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

/// On Windows the browser starts the app a second time, and that one passes on
/// the address (`predecessor.rs`).
#[gpui::test]
fn an_answer_passed_on_by_a_second_start_goes_to_the_tab_that_waits(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-second-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut accounts, mut events) = Accounts::start(dir.clone(), Credentials::Files).unwrap();
    accounts.restore();
    futures::executor::block_on(async {
        while !matches!(events.next().await, Some(AccountsMsg::Show(_))) {}
    });
    let (bridge, _rx) = accounts.open();
    let browser = accounts.browser_return();
    let tabs = cx.new(|cx| AccountTabs::new(accounts, events, cx));
    let answer = |state: &str| format!("{REDIRECT_URI}?code=synthetic&state={state}");
    let wait_for = |state: &str| {
        let page = "https://example.invalid/authorize";
        bridge.expect_browser(page, state.to_owned()).unwrap();
    };
    let pass_on = |cx: &mut TestAppContext, state: &str| {
        let ask = Ask::Return(Address(answer(state)));
        cx.update(|cx| resident::answer(ask, &tabs, cx));
    };

    wait_for("one");
    pass_on(cx, "forged");
    assert!(
        browser.open(&answer("one")).is_some(),
        "the tab still waits"
    );

    wait_for("two");
    pass_on(cx, "two");
    assert!(browser.open(&answer("two")).is_none(), "the tab has it");
    tabs.update(cx, |tabs, _| tabs.shutdown());
    let _ = std::fs::remove_dir_all(&dir);
}
