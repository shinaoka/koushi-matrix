//! Small pieces the settings pages share.

use gpui_kit::{
    component::{
        Disableable as _, h_flex,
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
                .when_some(description, |this, text| {
                    this.child(crate::ui::muted(text, cx))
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
