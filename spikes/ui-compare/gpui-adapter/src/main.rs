extern crate gpui_kit as gpui;
use gpui_adapter::App;
use gpui_kit::*;

fn main() {
    gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(|cx| {
        gpui_kit::init(cx);
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| cx.new(|cx| App::new(840.0, 760.0, window, cx)))
            .detach_and_log_err(cx);
    });
}
