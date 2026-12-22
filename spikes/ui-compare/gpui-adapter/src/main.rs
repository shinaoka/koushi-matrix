extern crate gpui_kit as gpui;
use gpui_adapter::App;
use gpui_kit::*;
use std::time::Instant;

fn main() {
    let start = Instant::now();
    let bench = std::env::args().any(|a| a == "--bench");
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.activate(true);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                        None,
                        gpui_kit::size(px(1280.0), px(800.0)),
                        cx,
                    ))),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    cx.new(|cx| {
                        let mut app = App::new(840.0, 760.0, window, cx);
                        if bench {
                            app.bench = Some(compare_core::bench::Bench::new("gpui-kit", start));
                        }
                        app
                    })
                },
            )
            .detach_and_log_err(cx);
        });
}
