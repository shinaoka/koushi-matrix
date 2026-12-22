//! Small pieces the settings pages share.

use gpui_kit::{
    component::{
        ActiveTheme as _, h_flex,
        input::{Input, InputEvent, InputState},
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

pub fn section(title: impl Into<SharedString>, cx: &App) -> Div {
    v_flex().gap_2().child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(title.into()),
    )
}

pub fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

pub fn problem(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().danger)
        .child(text.into())
}

/// A name and its value on one line; the value truncates.
pub fn fact(name: impl Into<SharedString>, value: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .gap_3()
        .items_baseline()
        .text_sm()
        .child(
            div()
                .w(rems(6.5))
                .flex_none()
                .text_color(cx.theme().muted_foreground)
                .child(name.into()),
        )
        .child(
            div()
                .id("fact-value")
                .flex_1()
                .min_w_0()
                .truncate()
                .child(value.into()),
        )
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
    let label = label.into();
    h_flex()
        .gap_3()
        .items_start()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(div().text_sm().child(label.clone()))
                .when_some(description, |this, text| this.child(muted(text, cx))),
        )
        .child(
            Switch::new(id)
                .checked(checked)
                .accessibility_label(label)
                .on_click(move |checked, window, cx| on_change(*checked, window, cx)),
        )
}

pub fn labelled(label: impl Into<SharedString>, input: &Entity<InputState>, disabled: bool) -> Div {
    use gpui_kit::component::Disableable as _;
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

/// A password-style input: masked, and Enter that confirms an IME candidate
/// never counts as a submit.
pub fn secret_input<V: 'static>(
    placeholder: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Entity<InputState> {
    let placeholder = placeholder.into();
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .masked(true)
    })
}

pub fn text_input<V: 'static>(
    placeholder: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Entity<InputState> {
    let placeholder = placeholder.into();
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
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
    use gpui_kit::component::{
        WindowExt as _,
        button::ButtonVariant,
    };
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
