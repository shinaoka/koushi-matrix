//! The pieces every view builds its layout from.
//!
//! Rows were laid out by hand in each view, and each forgot something else:
//! a row that does not ask for the full width is only as wide as its text, so
//! its background stops short, trailing buttons float in the middle and a long
//! name is cut instead of shortened. Use these instead of a bare `h_flex`.

use gpui_kit::{
    component::{ActiveTheme as _, h_flex, v_flex},
    prelude::FluentBuilder as _,
    *,
};

/// A row of a list: fills the width, and is marked when selected or hovered.
/// Put [`label`] in it for the text that gives way, and anything that keeps
/// its size after it; that ends up at the right edge.
pub fn list_row(id: impl Into<ElementId>, selected: bool, cx: &App) -> Stateful<Div> {
    let (accent, hover) = (cx.theme().accent, cx.theme().list_hover);
    h_flex()
        .id(id)
        .w_full()
        .min_w_0()
        // Never squeezed when the list is taller than its panel: it scrolls.
        .flex_none()
        .min_h(rems(2.))
        .px_2()
        .gap_2()
        .items_center()
        .rounded_md()
        .text_sm()
        .cursor_pointer()
        .when(selected, |this| this.bg(accent))
        .when(!selected, |this| this.hover(move |this| this.bg(hover)))
}

/// One line of text that takes the free width and ends in an ellipsis.
pub fn label(text: impl Into<SharedString>) -> Div {
    div().flex_1().min_w_0().truncate().child(text.into())
}

/// A place for a picture `width` by `height`; `picture` fills it. In a narrower
/// column it shrinks in both directions and takes no more height than it shows.
///
/// Two boxes, because a ratio on a box with limits is applied to the size
/// before the limits: the outer one limits, the inner one has the ratio.
pub fn picture_frame(width: f32, height: f32, picture: impl IntoElement) -> Div {
    div().flex_none().w_full().max_w(px(width)).child(
        div()
            .relative()
            .w_full()
            .aspect_ratio(width / height)
            .child(picture),
    )
}

/// A titled group.
pub fn section(title: impl Into<SharedString>, cx: &App) -> Div {
    v_flex().w_full().min_w_0().gap_2().child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(title.into()),
    )
}

/// A name and its value on one line; a long value wraps.
pub fn fact(name: impl Into<SharedString>, value: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .w_full()
        .gap_3()
        .items_baseline()
        .text_sm()
        .child(
            div()
                // Wide enough for the longest Japanese label.
                .w(rems(9.))
                .flex_none()
                .text_color(cx.theme().muted_foreground)
                .child(name.into()),
        )
        .child(div().flex_1().min_w_0().child(value.into()))
}

/// Quiet small text under or beside something.
pub fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// A count in a coloured pill.
pub fn badge(count: u64, colour: u32) -> Div {
    let text = if count > 99 {
        SharedString::from("99+")
    } else {
        count.to_string().into()
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(18.))
        .min_w(px(18.))
        .px(px(5.))
        .rounded_full()
        .bg(rgb(colour))
        .text_color(white())
        .text_size(px(11.))
        .line_height(relative(1.))
        .font_weight(FontWeight::BOLD)
        .child(text)
}

/// What went wrong, next to where it did.
pub fn problem(text: impl Into<SharedString>, cx: &App) -> Div {
    muted(text, cx).text_color(cx.theme().danger)
}

/// Centred quiet text for a list that is loading, empty or failed.
pub fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .w_full()
        .p_4()
        .text_sm()
        .text_center()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}
