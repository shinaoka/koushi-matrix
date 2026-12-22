extern crate gpui_kit as gpui;

use std::path::PathBuf;

use gpui_kit::*;
use koushi_gpui_bridge::Bridge;
use koushi_gpui_client::{Login, app::KoushiApp, store::Store};

actions!(koushi, [Quit]);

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
    let (bridge, events) = Bridge::start(data_dir).unwrap_or_else(|_| fail("could not start Core"));

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
            cx.on_action(|_: &Quit, cx| cx.quit());
            cx.set_menus(vec![
                Menu::new("Koushi GPUI").items([MenuItem::action("Quit", Quit)]),
            ]);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.activate(true);

            bridge.restore_last_session();
            let store = cx.new(|cx| Store::new(bridge, events, cx));
            cx.on_app_quit({
                let store = store.clone();
                move |cx| {
                    store.update(cx, |store, _| store.shutdown());
                    async {}
                }
            })
            .detach();
            let bounds = Bounds::centered(None, gpui_kit::size(px(1200.), px(800.)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(gpui_kit::size(px(640.), px(420.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Koushi GPUI".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                move |window, cx| cx.new(|cx| KoushiApp::new(store, login, window, cx)),
            )
            .detach_and_log_err(cx);
        });
}

fn fail(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(2)
}
