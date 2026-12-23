extern crate gpui_kit as gpui;

#[cfg(all(target_os = "linux", not(feature = "local-qa")))]
mod linux_callback;

use std::path::PathBuf;

use gpui_kit::*;
use koushi_gpui_bridge::accounts::{Accounts, Credentials};
use koushi_gpui_client::{
    Login,
    accounts::AccountTabs,
    data_dir,
    shell::{self, Shell},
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
    #[cfg(all(target_os = "linux", not(feature = "local-qa")))]
    linux_callback::handle_launch();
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
    #[cfg(all(target_os = "linux", not(feature = "local-qa")))]
    let default_profile = data_dir.is_none();
    let data = data_dir::claim(data_dir).unwrap_or_else(|refusal| fail(refusal.message()));
    let login: Option<Login> = login.map(|path| {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_else(|| fail("the --login file is not readable JSON"))
    });
    let (accounts, events) = Accounts::start(data.path.clone(), credentials())
        .unwrap_or_else(|_| fail("could not start Core"));

    koushi_gpui_bridge::migration::sweep_at_startup();

    let application = gpui_kit::application().with_assets(gpui_kit::assets::AllAssets);
    let browser = accounts.browser_return();
    #[cfg(all(target_os = "linux", not(feature = "local-qa")))]
    let _callback_bus = default_profile.then(|| {
        linux_callback::listen(browser.clone())
            .unwrap_or_else(|_| fail("Could not register browser sign-in on the session bus"))
    });
    application.on_open_urls(move |urls| {
        for url in urls {
            browser.open(&url);
        }
    });
    application.run(move |cx| {
        gpui_kit::init(cx);
        koushi_gpui_client::theme::init(cx);
        koushi_gpui_client::shortcuts::init(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);

        accounts.restore();
        let tabs = cx.new(|cx| AccountTabs::new(accounts, events, cx));
        cx.on_app_quit({
            let tabs = tabs.clone();
            move |cx| {
                tabs.update(cx, |tabs, _| tabs.shutdown());
                async {}
            }
        })
        .detach();
        let bounds = Bounds::centered(None, gpui_kit::size(px(1200.), px(800.)), cx);
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(gpui_kit::size(px(640.), px(420.))),
                ..shell::window_options()
            },
            cx,
            move |window, cx| cx.new(|cx| Shell::new(tabs, login, window, cx)),
        )
        .detach_and_log_err(cx);
    });
}

fn fail(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(2)
}
