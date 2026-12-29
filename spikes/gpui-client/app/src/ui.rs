//! The pieces every view builds its layout from.
//!
//! Rows were laid out by hand in each view, and each forgot something else:
//! a row that does not ask for the full width is only as wide as its text, so
//! its background stops short, trailing buttons float in the middle and a long
//! name is cut instead of shortened. Use these instead of a bare `h_flex`.

use gpui_kit::{
    base::TestTextExt as _,
    component::{ActiveTheme as _, WindowExt as _, h_flex, input::InputState, v_flex},
    prelude::FluentBuilder,
    *,
};

/// Closes the dialog on top, but not the question of an assistant: that may have
/// come over the one that is done, and is asked again.
pub fn close_dialog(window: &mut Window, cx: &mut App) {
    crate::assistants::step_aside(window, cx);
    window.close_dialog(cx);
}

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
    let title = title.into();
    v_flex().w_full().min_w_0().gap_2().child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(title.clone())
            .test_text(title),
    )
}

/// A name and its value on one line; a long value wraps.
pub fn fact(name: impl Into<SharedString>, value: impl Into<SharedString>, cx: &App) -> Div {
    let (name, value) = (name.into(), value.into());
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
                .child(name.clone())
                .test_text(name),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(value.clone())
                .test_text(value),
        )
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

/// The element whose context menu was opened last.
#[derive(Default)]
struct MenuOn(Option<SharedString>);

impl Global for MenuOn {}

/// A tooltip for an element that also has a context menu. GPUI keeps a tooltip
/// up while the pointer rests on its element, also over the menu that opened
/// there, so it goes away on the right press and may come back once the
/// pointer moves on the element again, which an open menu prevents.
pub fn tooltip_beside_menu<E, V: Into<AnyView>>(
    element: E,
    id: SharedString,
    tooltip: impl Fn(&mut Window, &mut App) -> V + 'static,
    cx: &App,
) -> E
where
    E: StatefulInteractiveElement + FluentBuilder,
{
    let on = |cx: &App, id: &SharedString| {
        cx.try_global::<MenuOn>()
            .is_some_and(|menu| menu.0.as_ref() == Some(id))
    };
    let (pressed, moved) = (id.clone(), id.clone());
    element
        .when(!on(cx, &id), |this| {
            this.tooltip(move |window, cx| tooltip(window, cx).into())
        })
        .capture_any_mouse_down(move |event, _, cx| {
            if event.button == MouseButton::Right {
                cx.set_global(MenuOn(Some(pressed.clone())));
                cx.refresh_windows();
            }
        })
        .on_mouse_move(move |_, _, cx| {
            if on(cx, &moved) {
                cx.set_global(MenuOn(None));
                cx.refresh_windows();
            }
        })
}

/// Every input made with a catalogue placeholder, so the placeholder can follow
/// a live change of language.
#[derive(Default)]
struct Placeholders {
    language: &'static str,
    inputs: Vec<(WeakEntity<InputState>, &'static str)>,
}

impl Global for Placeholders {}

/// Keeps the placeholder of `input` in the language of the interface. `id` is
/// its catalogue id; an empty one is for an input without a placeholder.
pub fn follow_language(input: &Entity<InputState>, id: &'static str, cx: &mut App) {
    if id.is_empty() {
        return;
    }
    if !cx.has_global::<Placeholders>() {
        cx.set_global(Placeholders {
            language: crate::i18n::language_tag(),
            inputs: Vec::new(),
        });
    }
    let inputs = &mut cx.global_mut::<Placeholders>().inputs;
    inputs.retain(|(input, _)| input.upgrade().is_some());
    inputs.push((input.downgrade(), id));
}

/// Writes the placeholders again once the language is not the one they were
/// written in. Cheap when nothing changed.
pub(crate) fn refresh_placeholders(window: &mut Window, cx: &mut App) {
    let now = crate::i18n::language_tag();
    let Some(registry) = cx.try_global::<Placeholders>() else {
        return;
    };
    if registry.language == now {
        return;
    }
    let inputs = registry.inputs.clone();
    let live: Vec<_> = inputs
        .into_iter()
        .filter_map(|(weak, id)| weak.upgrade().map(|input| (input, id)))
        .collect();
    for (input, id) in &live {
        input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::t(id), window, cx)
        });
    }
    let registry = cx.global_mut::<Placeholders>();
    registry.language = now;
    registry.inputs = live.iter().map(|(i, id)| (i.downgrade(), *id)).collect();
}

/// A one-line input whose placeholder is the catalogue text `id`.
pub fn text_input(id: &'static str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::t(id)));
    follow_language(&input, id, cx);
    input
}
