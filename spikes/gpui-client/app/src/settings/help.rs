//! Help: how to ask for help, as the shipped Help page and dialog show it.
//! The address has the shipped "Copy GitHub URL" button. The rule against
//! writing the clipboard binds tests and QA runs, not the product: they check
//! the button through the test clipboard and never press it for real.

use gpui_kit::{
    base::TestTextExt as _,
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

/// The three user-trust states explained in Help, matching `TrustHelp.tsx`.
const USER_TRUST_STATES: [(&str, &str); 3] = [
    (
        "help.userTrust.unverifiedTitle",
        "help.userTrust.unverifiedBody",
    ),
    (
        "help.userTrust.verifiedTitle",
        "help.userTrust.verifiedBody",
    ),
    (
        "help.userTrust.identityResetTitle",
        "help.userTrust.identityResetBody",
    ),
];

/// The body of the Help page and of the Help dialog.
#[derive(Default)]
pub struct HelpPage {
    copied: bool,
}

impl Render for HelpPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let copied = self.copied;
        let theme = cx.theme();
        let trust_title = t("help.userTrust.title");
        v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .child(div().text_sm().child(t("help.askAi")))
            .child(
                div()
                    .text_sm()
                    .font_family(theme.mono_font_family.clone())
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
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .pt_3()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.muted_foreground)
                            .child(trust_title.clone())
                            .test_text(trust_title),
                    )
                    .children(USER_TRUST_STATES.into_iter().map(|(title_id, body_id)| {
                        let title = t(title_id);
                        let body = t(body_id);
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(title.clone())
                                    .test_text(title),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(body.clone())
                                    .test_text(body),
                            )
                    })),
            )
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

#[cfg(test)]
mod tests {
    use super::USER_TRUST_STATES;

    #[core::prelude::v1::test]
    fn user_trust_help_texts_are_in_every_catalogue() {
        crate::i18n::assert_in_every_catalogue("help.userTrust.title");
        for (title, body) in USER_TRUST_STATES {
            crate::i18n::assert_in_every_catalogue(title);
            crate::i18n::assert_in_every_catalogue(body);
        }
    }
}
