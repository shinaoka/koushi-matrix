// A release build must not open a console window next to the app; debug and
// test builds keep stderr visible.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

extern crate gpui_kit as gpui;

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod startup_dialog;

use std::path::PathBuf;

use gpui_kit::*;
use koushi_gpui_bridge::{
    accounts::{Accounts, Credentials},
    assistants::Assistants,
    updates::Updates,
};
use koushi_gpui_client::{
    Login, OFFICIAL,
    accounts::AccountTabs,
    assistants::AssistantCenter,
    data_dir, instance, predecessor, resident,
    updates::{self, UpdateCenter},
};

#[cfg(test)]
#[path = "../../../../crates/koushi-core-testkit/tests/support/oauth_fixture.rs"]
mod oauth_fixture;

const USAGE: &str = if LOCAL_QA {
    "usage: koushi-gpui-client [--data-dir DIR] [--login FILE] [--quit]"
} else {
    "usage: koushi-gpui-client [--data-dir DIR] [--quit]"
};

/// Built for checks against a disposable server on this computer. Only then
/// are credentials kept in files and read from one.
const LOCAL_QA: bool = cfg!(feature = "local-qa");

fn credentials() -> Credentials {
    #[cfg(feature = "local-qa")]
    return Credentials::Files;
    #[cfg(not(feature = "local-qa"))]
    Credentials::System(std::sync::Arc::new(koushi_gpui_client::keychain::Keychain))
}

#[derive(Default)]
struct Arguments {
    data_dir: Option<PathBuf>,
    login: Option<PathBuf>,
    returns: Vec<String>,
    quit: bool,
}

fn parse_args(
    args: impl IntoIterator<Item = String>,
    official: bool,
) -> Result<Arguments, &'static str> {
    let args: Vec<String> = args.into_iter().collect();
    // A browser return is the whole request. Options next to it are ignored,
    // so that a protocol launch cannot change the data folder or login file.
    let returns: Vec<String> = args
        .iter()
        .filter(|arg| koushi_gpui_bridge::sign_in::is_browser_return(arg))
        .cloned()
        .collect();
    if !returns.is_empty() {
        return Ok(Arguments {
            returns,
            ..Default::default()
        });
    }
    let mut args = args.into_iter();
    let mut parsed = Arguments::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--data-dir" => match args.next() {
                Some(dir) => parsed.data_dir = Some(PathBuf::from(dir)),
                None => return Err(USAGE),
            },
            "--login" if LOCAL_QA => match args.next() {
                Some(file) => parsed.login = Some(PathBuf::from(file)),
                None => return Err(USAGE),
            },
            "--quit" => parsed.quit = true,
            // What the Tauri client was started with is passed on by its updater.
            _ if official => {}
            _ => return Err(USAGE),
        }
    }
    Ok(parsed)
}

fn queue_returns(
    asks: &futures::channel::mpsc::UnboundedSender<resident::Ask>,
    returns: impl IntoIterator<Item = String>,
) {
    for url in returns {
        let _ = asks.unbounded_send(resident::Ask::Return(resident::Address(url)));
    }
}

fn main() {
    // The Tauri client, updated to this one, waits to be followed by it.
    #[cfg(target_os = "macos")]
    if let Some(code) = koushi_gpui_bridge::updates::relaunch_for_predecessor() {
        std::process::exit(code)
    }
    let Arguments {
        data_dir,
        login,
        returns,
        quit,
    } = parse_args(std::env::args().skip(1), OFFICIAL).unwrap_or_else(|message| fail(message));
    if quit {
        // The installer asks the running client to close its stores and end.
        let Some(folder) = data_dir::folder(data_dir) else {
            fail("no folder for application data; pass --data-dir DIR")
        };
        std::process::exit(if instance::quit(&folder) { 0 } else { 1 });
    }
    // Held until the process ends.
    let data = data_dir::claim(data_dir.clone()).unwrap_or_else(|refusal| {
        // The window of the running one may have been put away, or it may wait
        // for the browser, which started this one with the answer.
        if refusal == data_dir::Refusal::InUse
            && ((OFFICIAL && predecessor::hand_over())
                || data_dir::folder(data_dir)
                    .is_some_and(|folder| instance::call(&folder, &returns)))
        {
            std::process::exit(0)
        }
        fail(refusal.message())
    });
    let asks = futures::channel::mpsc::unbounded();
    let predecessor = OFFICIAL.then(|| predecessor::claim(asks.0.clone()));
    if let Some(claim) = predecessor {
        match claim {
            predecessor::Claim::Ours | predecessor::Claim::WithoutMark => {}
            // It shows its window now.
            predecessor::Claim::Running => std::process::exit(0),
            predecessor::Claim::Unknown => fail("Another Koushi may be running"),
        }
    }
    // Without it a second start only says that the app is running.
    let _instance = instance::listen(&data.path, asks.0.clone())
        .unwrap_or_else(|_| fail("could not listen for another start"));
    // The browser started this process; handle the answer once the app runs.
    queue_returns(&asks.0, returns);
    let login: Option<Login> = login.map(|path| {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_else(|| fail("the --login file is not readable JSON"))
    });
    // After the folder's lock and, in an official build, the Tauri client's
    // mark: `root` is `Exclusive` only when both are held.
    let root = data.store_root(predecessor);
    let (accounts, events) = Accounts::start_in(data.path.clone(), root, credentials())
        .unwrap_or_else(|_| fail("could not start Core"));

    koushi_gpui_bridge::migration::sweep_at_startup();

    let folder = data.path.clone();
    let application = gpui_kit::application().with_assets(gpui_kit::assets::AllAssets);
    let browser = accounts.browser_return();
    application.on_open_urls(move |urls| {
        for url in urls {
            browser.open(&url);
        }
    });
    // The Dock icon, while no window is in sight.
    application.on_reopen(resident::show);
    application.run(move |cx| {
        gpui_kit::init(cx);
        koushi_gpui_client::theme::init(cx);
        koushi_gpui_client::shortcuts::init(cx);
        cx.set_global(koushi_gpui_client::layout::Remembered::load(folder.clone()));

        accounts.restore();
        let version = env!("CARGO_PKG_VERSION");
        let (updates, messages) = Updates::start(&accounts, updates::PUBLIC_KEY, version);
        // The build for checks shows the dialog, without a key to update with.
        let shows_updates = OFFICIAL || cfg!(feature = "driver");
        let updates = shows_updates.then(|| UpdateCenter::start(updates, messages, cx));
        let (assistants, states) = Assistants::start(&accounts, folder.clone());
        let tabs = cx.new(|cx| AccountTabs::new(accounts, events, cx));
        let assistants = AssistantCenter::start(assistants, states, tabs.clone(), cx);
        cx.on_app_quit({
            let tabs = tabs.clone();
            move |cx| {
                koushi_gpui_client::layout::write(cx);
                if let Some(updates) = &updates {
                    updates.read(cx).stop();
                }
                assistants.read(cx).assistants().stop();
                tabs.update(cx, |tabs, _| tabs.shutdown());
                async {}
            }
        })
        .detach();
        resident::start(tabs, login, asks, cx);
    });
}

fn fail(message: &str) -> ! {
    eprintln!("{message}");
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    startup_dialog::show(koushi_gpui_client::NAME, message);
    std::process::exit(2)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use futures::channel::mpsc;
    use gpui_kit::{AppContext as _, TestAppContext};
    use koushi_gpui_bridge::{
        Bridge, BridgeMsg,
        accounts::{Accounts, Credentials},
        protocol::{AccountEvent, CoreEvent},
        sign_in::REDIRECT_URI,
        state::DelegatedAuthMethod,
    };
    use koushi_gpui_client::{accounts::AccountTabs, instance, resident};

    use crate::oauth_fixture::{OAUTH_USER_ID, OauthFixture, with_state};

    use super::{parse_args, queue_returns};

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "koushi-gpui-browser-return-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn wait_for(cx: &mut TestAppContext, what: &str, mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        loop {
            cx.executor().advance_clock(Duration::from_millis(20));
            cx.run_until_parked();
            if done() {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "timed out waiting for {what}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn pending_answer(
        fixture: &OauthFixture,
        bridge: &Bridge,
        rx: &mut mpsc::UnboundedReceiver<BridgeMsg>,
    ) -> String {
        let request_id = bridge
            .start_browser_sign_in(
                fixture.homeserver.clone(),
                DelegatedAuthMethod::OAuth,
                false,
                None,
            )
            .expect("browser sign-in is allowed");
        let start = Instant::now();
        let (authorization_url, state) = loop {
            let mut found = None;
            while let Ok(message) = rx.try_recv() {
                if let BridgeMsg::Event(CoreEvent::Account(
                    AccountEvent::OidcAuthorizationCreated {
                        request_id: id,
                        authorization_url,
                        state,
                    },
                )) = message
                    && id == request_id
                {
                    found = Some((authorization_url, state));
                }
            }
            if let Some(found) = found {
                break found;
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "timed out waiting for the browser authorization"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        bridge
            .expect_browser(&authorization_url, state)
            .expect("the fixture's authorization URL is accepted");
        fixture
            .authorize(&authorization_url)
            .expect("the fixture returns an answer")
    }

    fn signed_in(bridge: &Bridge) -> bool {
        bridge
            .snapshot()
            .session
            .account_info()
            .is_some_and(|info| info.user_id == OAUTH_USER_ID)
    }

    #[test]
    fn a_browser_return_ignores_other_options_and_quit_is_its_own_mode() {
        let answer = format!("{REDIRECT_URI}?code=synthetic&state=synthetic");
        let parsed = parse_args(
            [
                "--data-dir".to_owned(),
                "/tmp/other".to_owned(),
                "--login".to_owned(),
                "/tmp/login".to_owned(),
                answer.clone(),
            ],
            true,
        )
        .unwrap();
        assert_eq!(parsed.returns, vec![answer]);
        assert_eq!(parsed.data_dir, None);
        assert_eq!(parsed.login, None);
        assert!(!parsed.quit);

        let parsed = parse_args(["--quit".to_owned()], true).unwrap();
        assert!(parsed.quit);
        assert!(parsed.returns.is_empty());

        let parsed = parse_args(
            [
                "--data-dir".to_owned(),
                "/tmp/other".to_owned(),
                "--quit".to_owned(),
            ],
            false,
        )
        .unwrap();
        assert!(parsed.quit);
        assert_eq!(
            parsed.data_dir,
            Some(std::path::PathBuf::from("/tmp/other"))
        );
    }

    #[gpui::test]
    fn a_new_process_takes_the_browsers_answer_from_its_arguments(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let fixture = OauthFixture::start();
        let dir = temp_dir("new");
        let (accounts, events) = Accounts::start(dir.clone(), Credentials::Files).unwrap();
        let (bridge, mut bridge_rx) = accounts.open();
        let tabs = cx.new(|cx| AccountTabs::new(accounts, events, cx));
        let answer = pending_answer(&fixture, &bridge, &mut bridge_rx);

        // Both the official build and the check build accept the address.
        for official in [false, true] {
            let parsed =
                parse_args([answer.clone()], official).expect("a browser return is not USAGE");
            assert_eq!(parsed.returns, vec![answer.clone()]);
        }

        let debug = format!(
            "{:?}",
            resident::Ask::Return(resident::Address(answer.clone()))
        );
        assert_eq!(debug, "Return(Address(..))");
        assert!(!debug.contains(&answer));

        let parsed = parse_args([answer.clone()], false).expect("a browser return is not USAGE");
        let (asks, asked) = mpsc::unbounded();
        queue_returns(&asks, parsed.returns);
        cx.update(|cx| resident::start(tabs.clone(), None, (asks, asked), cx));
        wait_for(cx, "the new process to finish the sign-in", || {
            signed_in(&bridge)
        });

        tabs.update(cx, |tabs, _| tabs.shutdown());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn the_running_process_takes_the_browsers_answer_from_the_asks_channel(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let fixture = OauthFixture::start();
        let dir = temp_dir("running");
        let folder = temp_dir("running-folder");
        let (accounts, events) = Accounts::start(dir.clone(), Credentials::Files).unwrap();
        let (bridge, mut bridge_rx) = accounts.open();
        let tabs = cx.new(|cx| AccountTabs::new(accounts, events, cx));

        let (asks, asked) = mpsc::unbounded();
        let _instance = instance::listen(&folder, asks.clone()).unwrap();
        cx.update(|cx| resident::start(tabs.clone(), None, (asks, asked), cx));
        cx.run_until_parked();

        // An unsolicited callback and one that repeats a wrong state are ignored.
        let unsolicited = format!("{REDIRECT_URI}?code=synthetic&state=unsolicited");
        assert!(instance::call(&folder, &[unsolicited]));
        std::thread::sleep(Duration::from_millis(100));
        cx.run_until_parked();
        assert!(!signed_in(&bridge));

        let answer = pending_answer(&fixture, &bridge, &mut bridge_rx);
        assert!(instance::call(&folder, &[with_state(&answer, "forged")]));
        std::thread::sleep(Duration::from_millis(100));
        cx.run_until_parked();
        assert!(!signed_in(&bridge));

        // The answer the waiting tab expects completes its sign-in.
        assert!(instance::call(&folder, std::slice::from_ref(&answer)));
        wait_for(cx, "the running process to finish the sign-in", || {
            signed_in(&bridge)
        });
        assert_eq!(fixture.observations().token_request_count(), 1);

        // An answer that was already used is ignored too.
        assert!(instance::call(&folder, &[answer]));
        std::thread::sleep(Duration::from_millis(100));
        cx.run_until_parked();
        assert_eq!(fixture.observations().token_request_count(), 1);

        tabs.update(cx, |tabs, _| tabs.shutdown());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
