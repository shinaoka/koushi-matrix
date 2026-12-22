//! Help: how to ask for help, as the shipped Help page and dialog show it.
//! The address has the shipped "Copy GitHub URL" button. The rule against
//! writing the clipboard binds tests and QA runs, not the product: they check
//! the button through the test clipboard and never press it for real.

use gpui_kit::{
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::i18n::t;

pub const HELP_REPOSITORY_URL: &str = "https://github.com/shinaoka/koushi-matrix";

/// The body of the Help page and of the Help dialog.
#[derive(Default)]
pub struct HelpPage {
    copied: bool,
}

impl Render for HelpPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let copied = self.copied;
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
            .child(
                h_flex().child(
                    Button::new("help-copy-url")
                        .primary()
                        .icon(gpui_kit::component::Icon::empty().path("icons/copy.svg"))
                        .label(t("help.copyRepositoryUrl"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                HELP_REPOSITORY_URL.to_string(),
                            ));
                            this.copied = true;
                            cx.notify();
                        })),
                ),
            )
            .when(copied, |this| {
                this.child(div().text_sm().child(t("help.urlCopied")))
            })
    }
}

/// Opens Help as its own dialog (for a menu entry).
pub fn open_help(window: &mut Window, cx: &mut App) {
    let view = cx.new(|_| HelpPage::default());
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(t("help.title"))
            .w(px(440.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}
