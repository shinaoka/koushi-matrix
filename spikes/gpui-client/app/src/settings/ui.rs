//! Small pieces the settings pages share.

use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        switch::Switch,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::protocol::{CoreCommand, RequestId};

use crate::store::Store;

/// Submits a command and reports its failure as "Could not {action}".
pub fn send(
    store: &Entity<Store>,
    cx: &mut App,
    action: impl Into<SharedString>,
    build: impl FnOnce(RequestId) -> CoreCommand,
) -> RequestId {
    store.update(cx, |store, _| {
        let request = store.bridge().send(build);
        store.watch(request, action);
        request
    })
}

/// A labelled switch with an optional explanation under it.
pub fn switch_row(
    id: &'static str,
    label: impl Into<SharedString>,
    description: Option<SharedString>,
    checked: bool,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    switch_row_when(id, label, description, checked, false, on_change, cx)
}

/// [`switch_row`] that can be switched off while Core is busy or cannot do it.
pub fn switch_row_when(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    description: Option<SharedString>,
    checked: bool,
    disabled: bool,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    switch_card(
        id,
        None,
        label,
        description,
        checked,
        disabled,
        on_change,
        cx,
    )
}

/// A setting that is on or off: a framed card, tinted while it is on, with an
/// optional icon (a path such as `icons/eye-off.svg`) before its name.
#[allow(clippy::too_many_arguments)]
pub fn switch_card(
    id: impl Into<ElementId>,
    icon: Option<&'static str>,
    label: impl Into<SharedString>,
    description: Option<SharedString>,
    checked: bool,
    disabled: bool,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let label = label.into();
    let tokens = crate::theme::tokens(cx);
    let theme = cx.theme();
    h_flex()
        .w_full()
        .min_h(px(48.))
        .gap_3()
        .items_center()
        .px(px(10.))
        .py(px(8.))
        .rounded(px(8.))
        .border_1()
        .border_color(if checked { theme.primary } else { theme.border })
        .when(checked, |this| this.bg(rgb(tokens.brand_weak)))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .when_some(icon, |this, path| {
                            this.child(
                                Icon::empty()
                                    .path(path)
                                    .size_4()
                                    .flex_none()
                                    .text_color(theme.muted_foreground),
                            )
                        })
                        .child(div().flex_1().min_w_0().child(label.clone())),
                )
                .when_some(description, |this, text| {
                    use gpui_kit::base::TestTextExt as _;
                    this.child(crate::ui::muted(text.clone(), cx).test_text(text))
                }),
        )
        .child(
            Switch::new(id)
                .checked(checked)
                .disabled(disabled)
                .accessibility_label(label)
                .on_click(move |checked, window, cx| on_change(*checked, window, cx)),
        )
}

/// A section of a page: an upper-case heading with its content under it.
pub fn section(title: impl Into<SharedString>, cx: &App) -> Div {
    crate::ui::section(title.into().to_uppercase(), cx)
        .gap_2()
        .pt(px(8.))
}

/// The name of one control inside a section.
pub fn field_name(name: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::BOLD)
        .text_color(cx.theme().muted_foreground)
        .child(name.into())
}

/// One of a few choices, side by side in a frame. Long labels wrap to further
/// lines instead of being cut.
pub fn segmented(
    id: &'static str,
    labels: impl IntoIterator<Item = SharedString>,
    selected: Option<usize>,
    on_change: impl Fn(usize, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let on_change = std::rc::Rc::new(on_change);
    h_flex()
        .w_full()
        .flex_wrap()
        .gap(px(3.))
        .p(px(3.))
        .rounded(px(8.))
        .border_1()
        .border_color(cx.theme().border)
        .children(labels.into_iter().enumerate().map(|(index, label)| {
            let on_change = on_change.clone();
            let chosen = selected == Some(index);
            div().flex_1().min_w(rems(6.)).child(
                // The label is a child, not `.label`, so a long one wraps and
                // the button grows with it.
                Button::new(SharedString::from(format!("{id}-{index}")))
                    .small()
                    .w_full()
                    .h_auto()
                    .min_h(rems(1.75))
                    .py_1()
                    .map(|this| if chosen { this.primary() } else { this.ghost() })
                    .selected(chosen)
                    .aria_selected(chosen)
                    .accessibility_label(label.clone())
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_center()
                            .child(label),
                    )
                    .on_click(move |_, window, cx| on_change(index, window, cx)),
            )
        }))
}

/// Names over their values, one framed row each.
pub fn details(rows: impl IntoIterator<Item = (SharedString, SharedString)>, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .w_full()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border)
        .children(rows.into_iter().enumerate().map(|(index, (name, value))| {
            v_flex()
                .w_full()
                .min_w_0()
                .gap_0p5()
                .px(px(10.))
                .py(px(8.))
                .when(index > 0, |this| {
                    this.border_t_1().border_color(theme.border)
                })
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .child(name.clone())
                        .test_text(name),
                )
                .child(crate::ui::muted(value.clone(), cx).test_text(value))
        }))
}

/// The red frame around what cannot be undone.
pub fn danger_zone(title: impl Into<SharedString>, cx: &App) -> Div {
    let danger = cx.theme().danger;
    v_flex()
        .w_full()
        .items_start()
        .gap_2()
        .p_3()
        .rounded(px(8.))
        .border_1()
        .border_color(danger.opacity(0.42))
        .child(
            div()
                .font_weight(FontWeight::BOLD)
                .text_color(danger)
                .child(title.into()),
        )
}

pub fn labelled(label: impl Into<SharedString>, input: &Entity<InputState>, disabled: bool) -> Div {
    v_flex()
        .gap_1()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(label.into()),
        )
        .child(Input::new(input).disabled(disabled))
}

/// A label over a several-line input.
pub fn labelled_area(label: impl Into<SharedString>, input: &Entity<TextareaState>) -> Div {
    v_flex()
        .gap_1()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(label.into()),
        )
        .child(Textarea::new(input))
}

/// A password-style input: masked, and Enter that confirms an IME candidate
/// never counts as a submit. `id` is the catalogue id of its placeholder
/// (empty for none).
pub fn secret_input<V: 'static>(
    id: &'static str,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Entity<InputState> {
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder_text(id))
            .masked(true)
    });
    crate::ui::follow_language(&input, id, cx);
    input
}

pub fn text_input<V: 'static>(
    id: &'static str,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Entity<InputState> {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder_text(id)));
    crate::ui::follow_language(&input, id, cx);
    input
}

fn placeholder_text(id: &'static str) -> SharedString {
    if id.is_empty() {
        SharedString::default()
    } else {
        crate::i18n::t(id)
    }
}

/// Runs `on_enter` when Enter is pressed in `input` and no IME candidate is
/// being confirmed; any edit calls `on_change`.
pub fn watch_input<V: 'static>(
    input: &Entity<InputState>,
    window: &mut Window,
    cx: &mut Context<V>,
    on_change: impl Fn(&mut V, &mut Context<V>) + 'static,
    on_enter: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Subscription {
    cx.subscribe_in(input, window, move |this, input, event, window, cx| {
        match event {
            InputEvent::Change => on_change(this, cx),
            InputEvent::PressEnter { .. } if !input.update(cx, |input, _| input.is_composing()) => {
                on_enter(this, window, cx)
            }
            _ => {}
        }
        cx.notify();
    })
}

/// Reads an input and empties it, so a secret does not stay in the field.
pub fn take(input: &Entity<InputState>, window: &mut Window, cx: &mut App) -> String {
    let value = input.read(cx).value().to_string();
    input.update(cx, |input, cx| input.set_value("", window, cx));
    value
}

/// Saves a settings patch through Core.
pub fn update_settings(
    store: &Entity<Store>,
    cx: &mut App,
    patch: koushi_gpui_bridge::state::SettingsPatch,
) {
    use koushi_gpui_bridge::protocol::AppCommand;
    send(
        store,
        cx,
        crate::i18n::t("settings.profileSavingDisplayName"),
        |request_id| CoreCommand::App(AppCommand::UpdateSettings { request_id, patch }),
    );
}

/// Asks for a yes before something that cannot be undone.
pub fn confirm(
    window: &mut Window,
    cx: &mut App,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    ok_text: impl Into<SharedString>,
    on_ok: impl Fn(&mut Window, &mut App) + 'static,
) {
    use gpui_kit::component::{WindowExt as _, button::ButtonVariant};
    let (title, body, ok_text) = (title.into(), body.into(), ok_text.into());
    let on_ok = std::rc::Rc::new(on_ok);
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let on_ok = on_ok.clone();
        dialog
            .title(title.clone())
            .description(body.clone())
            .ok_text(ok_text.clone())
            .ok_variant(ButtonVariant::Danger)
            .show_cancel(true)
            .cancel_text(crate::i18n::t("action.cancel"))
            .on_ok(move |_, window, cx| {
                on_ok(window, cx);
                true
            })
    });
}
