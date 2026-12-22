//! `.message-send-action`: the small outlined button under a message.

use gpui_kit::{
    component::{ActiveTheme as _, h_flex},
    *,
};

use super::actions;

pub(crate) fn action(
    id: String,
    icon: &'static str,
    label: SharedString,
    danger: bool,
    cx: &App,
) -> impl StatefulInteractiveElement + IntoElement {
    let theme = cx.theme().clone();
    let colour = if danger {
        theme.danger
    } else {
        theme.foreground
    };
    h_flex()
        .id(SharedString::from(id))
        .test_support()
        .role(Role::Button)
        .aria_label(label.clone())
        .h(px(28.))
        .px(px(8.))
        .gap(px(5.))
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .text_color(colour)
        .text_size(px(12.))
        .font_weight(FontWeight::BOLD)
        .cursor_pointer()
        .hover(|s| {
            s.bg(theme.muted)
                .border_color(if danger { theme.danger } else { theme.border })
        })
        .child(actions::icon(icon).size(px(13.)))
        .child(label)
}

/// `.message-send-actions`: a wrapping row of them.
pub(crate) fn row() -> Div {
    h_flex().mt(px(6.)).gap(px(6.)).flex_wrap().items_center()
}
