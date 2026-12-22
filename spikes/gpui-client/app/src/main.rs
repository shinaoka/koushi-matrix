extern crate gpui_kit as gpui;

use std::path::PathBuf;

use gpui_kit::*;
use koushi_gpui_bridge::accounts::Accounts;
use koushi_gpui_client::{
    Login,
    accounts::AccountTabs,
    shell::{self, Shell},
};

const USAGE: &str = "usage: koushi-gpui-client --data-dir DIR [--login FILE]";

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut data_dir, mut login) = (None, None);
    while let Some(arg) = args.next() {
        match (arg.as_str(), args.next()) {
            ("--data-dir", Some(dir)) => data_dir = Some(PathBuf::from(dir)),
            ("--login", Some(file)) => login = Some(PathBuf::from(file)),
            _ => fail(USAGE),
        }
    }
    // Always explicit, so the experiment cannot open the real app's profile.
    let data_dir = data_dir.unwrap_or_else(|| fail(USAGE));
    let login: Option<Login> = login.map(|path| {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_else(|| fail("the --login file is not readable JSON"))
    });
    let (accounts, events) =
        Accounts::start(data_dir).unwrap_or_else(|_| fail("could not start Core"));

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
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
