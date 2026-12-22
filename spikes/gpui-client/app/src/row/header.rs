//! The line above a message: sender, time and the marks the shipped
//! `MessageMeta` puts beside them.

use gpui_kit::{
    component::{ActiveTheme as _, h_flex, tooltip::Tooltip},
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::protocol::{TimelineItem, TimelineSendState};

use super::{Env, actions, sender_name};
use crate::i18n::{t, tf};

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Quiet,
    Danger,
}

/// `.message-edited` and `.message-send-state`: a small outlined pill.
fn pill(label: SharedString, tone: Tone, cx: &App) -> Div {
    let theme = cx.theme();
    let (border, text, back) = match tone {
        Tone::Quiet => (theme.border, theme.muted_foreground, theme.background),
        Tone::Danger => (
            theme.danger.opacity(0.35),
            theme.danger,
            theme.danger.opacity(0.1),
        ),
    };
    div()
        .flex_none()
        .h(px(18.))
        .px(px(7.))
        .flex()
        .items_center()
        .rounded_full()
        .border_1()
        .border_color(border)
        .bg(back)
        .text_color(text)
        .text_size(px(11.))
        .line_height(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

/// The mark beside a sender who has devices they never confirmed: muted, at
/// the name's top right.
fn advisory(item: &TimelineItem, id: &str, env: &Env, cx: &App) -> Option<AnyElement> {
    let sender = item.sender.as_deref()?;
    let state = env.store.read(cx).state();
    state
        .sender_device_advisories
        .rooms
        .get(env.key.room_id())
        .filter(|senders| senders.contains(sender))?;
    let text = tf(
        "people.unverifiedDevices.tooltipBody",
        &[("name", &sender_name(item))],
    );
    Some(
        div()
            .id(SharedString::from(format!("{id}:advisory")))
            .test_support()
            .role(Role::Image)
            .aria_label(tf(
                "people.unverifiedDevices.badgeLabel",
                &[("name", &sender_name(item))],
            ))
            .flex_none()
            .self_start()
            .ml(px(-2.))
            .text_color(cx.theme().muted_foreground.opacity(0.75))
            .child(actions::icon("info").size(px(11.)))
            .tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
            .into_any_element(),
    )
}

pub(crate) fn render(
    item: &TimelineItem,
    id: &str,
    size: f32,
    show_name: bool,
    env: &Env,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let time = item.timestamp_ms.map(|ms| {
        let tip = SharedString::from(crate::format::full_time(ms));
        div()
            .id(SharedString::from(format!("{id}:time")))
            .flex_none()
            .text_size(px(12.))
            .text_color(theme.muted_foreground)
            .child(crate::format::message_time(ms, false))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
    });
    let state = match &item.send_state {
        Some(TimelineSendState::Sending) => Some(("timeline.sending", Tone::Quiet)),
        Some(TimelineSendState::NotSent { .. }) => Some(("timeline.notSent", Tone::Danger)),
        Some(TimelineSendState::Cancelled) => Some(("timeline.cancelledSend", Tone::Quiet)),
        _ => None,
    };
    let sent = matches!(item.send_state, Some(TimelineSendState::Sent));
    h_flex()
        .gap(px(8.))
        .items_baseline()
        .min_w_0()
        .when(show_name, |this| {
            this.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(size))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(sender_name(item)),
            )
            .children(advisory(item, id, env, cx))
        })
        .children(time)
        .when(item.is_edited && !item.is_redacted, |this| {
            this.child(pill(t("timeline.editedMessage"), Tone::Quiet, cx))
        })
        .children(state.map(|(label, tone)| pill(t(label), tone, cx)))
        .when(sent, |this| {
            this.child(
                div()
                    .flex_none()
                    .text_color(theme.success)
                    .child(actions::icon("check").size(px(12.))),
            )
        })
        .into_any_element()
}
