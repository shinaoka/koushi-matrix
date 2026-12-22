//! Help: how to ask for help, as the shipped Help page and dialog show it.
//! The shipped "copy URL" button is left out: this client never writes to the
//! system clipboard, so the address is shown to be read or selected.

use gpui_kit::{
    component::{ActiveTheme as _, WindowExt as _, v_flex},
    *,
};

use crate::i18n::t;

pub const HELP_REPOSITORY_URL: &str = "https://github.com/shinaoka/koushi-matrix";

/// The body of the Help page and of the Help dialog.
pub struct HelpPage;

impl Render for HelpPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .child(div().text_sm().child(t("help.askAi")))
            .child(
                div()
                    .text_sm()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(HELP_REPOSITORY_URL),
            )
    }
}

/// Opens Help as its own dialog (for a menu entry).
pub fn open_help(window: &mut Window, cx: &mut App) {
    let view = cx.new(|_| HelpPage);
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(t("help.title"))
            .w(px(440.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}
