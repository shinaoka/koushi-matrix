// A release build must not open a console window next to the app; debug and
// test builds keep stderr visible.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

extern crate gpui_kit as gpui;

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod startup_dialog;

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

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
    data_dir, instance,
    predecessor::{self, Handed},
    resident,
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

/// For a client that is closing: on Windows it takes nothing any more, least of
/// all an address, and this one starts as soon as that one ended.
const CLOSING: Duration = if cfg!(windows) {
    Duration::from_secs(5)
} else {
    Duration::ZERO
};

/// What `claim` claims, or `None` when the client that has it was reached.
fn claim_or_reach<T>(
    patience: Duration,
    mut claim: impl FnMut() -> Result<T, data_dir::Refusal>,
    mut reach: impl FnMut() -> bool,
) -> Result<Option<T>, data_dir::Refusal> {
    let begin = Instant::now();
    loop {
        match claim() {
            Err(data_dir::Refusal::InUse) => {
                if reach() {
                    return Ok(None);
                }
                if begin.elapsed() >= patience {
                    return Err(data_dir::Refusal::InUse);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            claimed => return claimed.map(Some),
        }
    }
}

/// Has the client that uses the data folder show its window, and gives it the
/// browser's answers. `false` when it did not take all of that. Ends this
/// process when it runs and will not take them.
fn reach(folder: Option<PathBuf>, returns: &[String]) -> bool {
    if OFFICIAL {
        match predecessor::hand_over() {
            Handed::Over => return true,
            Handed::Undelivered => fail(predecessor::UNDELIVERED),
            Handed::Nobody => {}
        }
    }
    let Some(folder) = folder else { return false };
    // The answers go through the pipe of `hand_over` or not at all. Who has
    // some does not leave as if they had been taken.
    #[cfg(windows)]
    return returns.is_empty() && instance::show(&folder);
    #[cfg(not(windows))]
    instance::call(&folder, returns)
}

/// None of them is named when one is refused: it may sign an account in.
fn arguments() -> Option<Vec<String>> {
    std::env::args_os()
        .skip(1)
        .map(|argument| argument.into_string().ok())
        .collect()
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
    } = arguments()
        .ok_or(USAGE)
        .and_then(|arguments| parse_args(arguments, OFFICIAL))
        .unwrap_or_else(|message| fail(message));
    if quit {
        // The installer asks the running client to close its stores and end.
        let Some(folder) = data_dir::folder(data_dir) else {
            fail("no folder for application data; pass --data-dir DIR")
        };
        std::process::exit(if instance::quit(&folder) { 0 } else { 1 });
    }
    // Held until the process ends. The window of the one that has it may have
    // been put away, or it may wait for the browser, which started this one with
    // the answer.
    let data = claim_or_reach(
        CLOSING,
        || data_dir::claim(data_dir.clone()),
        || reach(data_dir::folder(data_dir.clone()), &returns),
    )
    .unwrap_or_else(|refusal| fail(refusal.message()))
    .unwrap_or_else(|| std::process::exit(0));
    let asks = futures::channel::mpsc::unbounded();
    let predecessor = OFFICIAL.then(|| predecessor::claim(asks.0.clone()));
    if let Some(claim) = predecessor {
        if claim == predecessor::Claim::Running {
            // It shows its window now, and took what it can be given.
            std::process::exit(0)
        }
        if let Some(reason) = claim.refusal() {
            fail(&reason)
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
        #[cfg(windows)]
        resident::hear_nothing_when_closing(asks.0.clone(), cx);
        cx.on_app_quit({
            let tabs = tabs.clone();
            move |cx| {
                koushi_gpui_client::layout::write(cx);
                if let Some(updates) = &updates {
                    updates.read(cx).stop();
                }
                assistants.read(cx).assistants().stop();
                let stores_closed = tabs.update(cx, |tabs, _| tabs.shutdown());
                #[cfg(windows)]
                if let Some(updates) = &updates {
                    let center = updates.read(cx);
                    if center.has_pending_install()
                        && (!stores_closed || center.finish_install().is_err())
                    {
                        koushi_gpui_bridge::diagnostics::record(
                            koushi_gpui_bridge::diagnostics::DiagnosticEvent::new(
                                koushi_gpui_bridge::diagnostics::DiagnosticLevel::Warn,
                                "desktop.lifecycle",
                                "windows_update_failed",
                            ),
                        );
                    }
                }
                #[cfg(not(windows))]
                let _ = stores_closed;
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

    use super::{claim_or_reach, data_dir::Refusal, parse_args, queue_returns};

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

    /// What a second start does with an address. On Windows the pipe asks the
    /// running process for this (`predecessor`), and `instance` takes none.
    fn bring(
        folder: &std::path::Path,
        asks: &mpsc::UnboundedSender<resident::Ask>,
        answer: String,
    ) {
        #[cfg(not(windows))]
        {
            let _ = asks;
            assert!(instance::call(folder, &[answer]));
        }
        #[cfg(windows)]
        {
            queue_returns(asks, [answer]);
            assert!(instance::show(folder));
        }
    }

    #[test]
    fn a_second_start_leaves_only_when_the_first_was_reached() {
        const LONG: Duration = Duration::from_secs(60);
        // Nobody uses the folder.
        let free = claim_or_reach(LONG, || Ok(1), || unreachable!());
        assert_eq!(free, Ok(Some(1)));
        // The first runs, however late it answers.
        let mut tries = 0;
        let reached = claim_or_reach(
            LONG,
            || Err::<(), _>(Refusal::InUse),
            || {
                tries += 1;
                tries == 3
            },
        );
        assert_eq!((reached, tries), (Ok(None), 3));
        // It is closing: it takes nothing, and ends.
        let mut tries = 0;
        let ended = claim_or_reach(
            LONG,
            || {
                tries += 1;
                if tries < 3 {
                    Err(Refusal::InUse)
                } else {
                    Ok(tries)
                }
            },
            || false,
        );
        assert_eq!(ended, Ok(Some(3)));
        // It neither answers nor ends.
        let stuck = || Err::<(), _>(Refusal::InUse);
        let refused = claim_or_reach(Duration::ZERO, stuck, || false);
        assert_eq!(refused, Err(Refusal::InUse));
        // Waiting would not help.
        let unusable = || Err::<(), _>(Refusal::Unusable);
        let refused = claim_or_reach(LONG, unusable, || unreachable!());
        assert_eq!(refused, Err(Refusal::Unusable));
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

    /// The client that asked for it ended in the meantime: the one that the
    /// browser starts runs as usual, and does not go to the server with it.
    #[gpui::test]
    fn a_new_process_runs_as_usual_with_an_address_nobody_waits_for(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let fixture = OauthFixture::start();
        let dir = temp_dir("nobody");
        let (accounts, events) = Accounts::start(dir.clone(), Credentials::Files).unwrap();
        let (bridge, mut bridge_rx) = accounts.open();
        let tabs = cx.new(|cx| AccountTabs::new(accounts, events, cx));
        let answer = pending_answer(&fixture, &bridge, &mut bridge_rx);
        bridge.cancel_browser_sign_in();

        let parsed = parse_args([answer], true).expect("a browser return is not USAGE");
        let (asks, asked) = mpsc::unbounded();
        queue_returns(&asks, parsed.returns);
        cx.update(|cx| resident::start(tabs.clone(), None, (asks.clone(), asked), cx));
        wait_for(cx, "the address to be looked at", || asks.is_empty());
        std::thread::sleep(Duration::from_millis(100));
        cx.run_until_parked();
        assert!(!signed_in(&bridge));
        assert_eq!(fixture.observations().token_request_count(), 0);
        assert_eq!(cx.windows().len(), 1, "its window is there");

        tabs.update(cx, |tabs, _| tabs.shutdown());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// From then on a second start is not told that anything was taken, so that
    /// it waits and starts by itself.
    #[cfg(windows)]
    #[gpui::test]
    fn a_closing_process_takes_nothing_from_a_second_start(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let dir = temp_dir("closing");
        let folder = temp_dir("closing-folder");
        let (accounts, events) = Accounts::start(dir.clone(), Credentials::Files).unwrap();
        let tabs = cx.new(|cx| AccountTabs::new(accounts, events, cx));
        let (asks, asked) = mpsc::unbounded();
        let _instance = instance::listen(&folder, asks.clone()).unwrap();
        let heard_late = std::rc::Rc::new(std::cell::Cell::new(None));
        cx.update(|cx| {
            resident::hear_nothing_when_closing(asks.clone(), cx);
            // As the stores, which are closed after that.
            let (asks, heard_late) = (asks.clone(), heard_late.clone());
            cx.on_app_quit(move |_| {
                heard_late.set(Some(asks.unbounded_send(resident::Ask::Show).is_ok()));
                async {}
            })
            .detach();
        });
        cx.update(|cx| resident::start(tabs.clone(), None, (asks.clone(), asked), cx));
        cx.run_until_parked();
        assert!(instance::show(&folder));

        cx.quit();
        assert_eq!(heard_late.get(), Some(false));
        assert!(!instance::show(&folder));

        tabs.update(cx, |tabs, _| tabs.shutdown());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&folder);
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
        cx.update(|cx| resident::start(tabs.clone(), None, (asks.clone(), asked), cx));
        cx.run_until_parked();

        // An unsolicited callback and one that repeats a wrong state are ignored.
        let unsolicited = format!("{REDIRECT_URI}?code=synthetic&state=unsolicited");
        bring(&folder, &asks, unsolicited);
        std::thread::sleep(Duration::from_millis(100));
        cx.run_until_parked();
        assert!(!signed_in(&bridge));

        let answer = pending_answer(&fixture, &bridge, &mut bridge_rx);
        bring(&folder, &asks, with_state(&answer, "forged"));
        std::thread::sleep(Duration::from_millis(100));
        cx.run_until_parked();
        assert!(!signed_in(&bridge));

        // The answer the waiting tab expects completes its sign-in.
        bring(&folder, &asks, answer.clone());
        wait_for(cx, "the running process to finish the sign-in", || {
            signed_in(&bridge)
        });
        assert_eq!(fixture.observations().token_request_count(), 1);

        // An answer that was already used is ignored too.
        bring(&folder, &asks, answer);
        std::thread::sleep(Duration::from_millis(100));
        cx.run_until_parked();
        assert_eq!(fixture.observations().token_request_count(), 1);

        tabs.update(cx, |tabs, _| tabs.shutdown());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
