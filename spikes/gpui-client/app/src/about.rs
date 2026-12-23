//! The About dialog: the product, its version, licence and home page, as the
//! shipped client's About panel shows them.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{ActiveTheme as _, WindowExt as _, v_flex},
    *,
};

use crate::i18n::t;

const LICENSE: &str = "MIT OR Apache-2.0";

pub fn open(window: &mut Window, cx: &mut App) {
    window.close_all_dialogs(cx);
    window.open_dialog(cx, |dialog, _, cx| {
        let muted = cx.theme().muted_foreground;
        let lines = [
            format!("{} {}", crate::NAME, env!("CARGO_PKG_VERSION")),
            LICENSE.to_owned(),
            crate::settings::HELP_REPOSITORY_URL.to_owned(),
        ];
        dialog
            .title(t("menu.aboutKoushi"))
            .w(px(360.))
            .on_ok(|_, _, _| true)
            .child(v_flex().w_full().min_w_0().gap_1().text_sm().children(
                lines.into_iter().enumerate().map(|(index, line)| {
                    div()
                        .min_w_0()
                        .truncate()
                        .when(index > 0, |this| this.text_color(muted))
                        .child(line)
                }),
            ))
    });
}
