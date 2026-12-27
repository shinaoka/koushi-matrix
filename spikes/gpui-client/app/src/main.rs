extern crate gpui_kit as gpui;

#[cfg(target_os = "linux")]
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

const USAGE: &str = if LOCAL_QA {
    "usage: koushi-gpui-client [--data-dir DIR] [--login FILE]"
} else {
    "usage: koushi-gpui-client [--data-dir DIR]"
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

fn main() {
    // The Tauri client, updated to this one, waits to be followed by it.
    #[cfg(target_os = "macos")]
    if let Some(code) = koushi_gpui_bridge::updates::relaunch_for_predecessor() {
        std::process::exit(code)
    }
    let mut args = std::env::args().skip(1);
    let (mut data_dir, mut login) = (None, None);
    let mut returns = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--data-dir" => match args.next() {
                Some(dir) => data_dir = Some(PathBuf::from(dir)),
                None => fail(USAGE),
            },
            "--login" if LOCAL_QA => match args.next() {
                Some(file) => login = Some(PathBuf::from(file)),
                None => fail(USAGE),
            },
            // What the browser returned to, on Windows and Linux.
            _ if koushi_gpui_bridge::sign_in::is_browser_return(&arg) => returns.push(arg),
            // What the Tauri client was started with is passed on by its updater.
            _ if OFFICIAL => {}
            _ => fail(USAGE),
        }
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
            predecessor::Claim::Unknown => fail("another Koushi may be running"),
        }
    }
    // Without it a second start only says that the app is running.
    let _ = instance::listen(&data.path, asks.0.clone());
    // The browser started this process; handle the answer once the app runs.
    for url in returns {
        let _ = asks
            .0
            .unbounded_send(resident::Ask::Return(resident::Address(url)));
    }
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
    #[cfg(target_os = "linux")]
    startup_dialog::show(koushi_gpui_client::NAME, message);
    std::process::exit(2)
}
