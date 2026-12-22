extern crate gpui_kit as gpui;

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
    let mut args = std::env::args().skip(1);
    let (mut data_dir, mut login) = (None, None);
    while let Some(arg) = args.next() {
        match (arg.as_str(), args.next()) {
            ("--data-dir", Some(dir)) => data_dir = Some(PathBuf::from(dir)),
            ("--login", Some(file)) if LOCAL_QA => login = Some(PathBuf::from(file)),
            _ => fail(USAGE),
        }
    }
    // Held until the process ends.
    let data = data_dir::claim(data_dir.clone()).unwrap_or_else(|refusal| {
        // The window of the running one may have been put away.
        if refusal == data_dir::Refusal::InUse
            && data_dir::folder(data_dir).is_some_and(|folder| instance::call(&folder))
        {
            std::process::exit(0)
        }
        fail(refusal.message())
    });
    let asks = futures::channel::mpsc::unbounded();
    if OFFICIAL {
        match predecessor::claim(asks.0.clone()) {
            predecessor::Claim::Ours => {}
            // It shows its window now.
            predecessor::Claim::Running => std::process::exit(0),
            predecessor::Claim::Unknown => fail("cannot tell whether another Koushi is running"),
        }
    }
    // Without it a second start only says that the app is running.
    let _ = instance::listen(&data.path, asks.0.clone());
    let login: Option<Login> = login.map(|path| {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_else(|| fail("the --login file is not readable JSON"))
    });
    let (accounts, events) = Accounts::start(data.path.clone(), credentials())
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

        accounts.restore();
        let version = env!("CARGO_PKG_VERSION");
        let (updates, messages) = Updates::start(&accounts, updates::PUBLIC_KEY, version);
        // The build for checks shows the dialog, without a key to update with.
        let shows_updates = OFFICIAL || cfg!(feature = "driver");
        let updates = shows_updates.then(|| UpdateCenter::start(updates, messages, cx));
        let (assistants, states) = Assistants::start(&accounts, folder);
        let tabs = cx.new(|cx| AccountTabs::new(accounts, events, cx));
        let assistants = AssistantCenter::start(assistants, states, tabs.clone(), cx);
        cx.on_app_quit({
            let tabs = tabs.clone();
            move |cx| {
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
    std::process::exit(2)
}
