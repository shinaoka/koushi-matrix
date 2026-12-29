//! The line above a message: sender, time and the marks the shipped
//! `MessageMeta` puts beside them.

use gpui_kit::{
    base::TestTextExt as _,
    component::{ActiveTheme as _, h_flex, tooltip::Tooltip},
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::{TimelineItem, TimelineItemId, TimelineSendState},
    state::PresenceKind,
};

use super::{Env, actions, sender_name};
use crate::i18n::{t, tf};

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Quiet,
    Danger,
}

/// `.message-edited` and `.message-send-state`: a small outlined pill.
fn pill(label: SharedString, tone: Tone, cx: &App) -> impl IntoElement {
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
        // Never what makes the line higher: a pill comes and goes.
        .my(px(-4.))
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
        .child(label.clone())
        .test_text(label)
}

/// Catalogue label for a sender's presence state.
pub(crate) fn presence_label(kind: PresenceKind) -> SharedString {
    t(match kind {
        PresenceKind::Online => "timeline.presenceOnline",
        PresenceKind::Away => "timeline.presenceAway",
        PresenceKind::Offline => "timeline.presenceOffline",
    })
}

/// Small status dot before the sender's name when live presence is known.
fn presence_dot(item: &TimelineItem, id: &str, env: &Env, cx: &App) -> Option<AnyElement> {
    let sender = item.sender.as_deref()?;
    let kind = *env
        .store
        .read(cx)
        .state()
        .live_signals
        .presence
        .get(sender)?;
    let theme = cx.theme();
    let color = match kind {
        PresenceKind::Online => theme.success,
        PresenceKind::Away => theme.warning,
        PresenceKind::Offline => theme.muted_foreground.opacity(0.45),
    };
    let label = presence_label(kind);
    let tip = label.clone();
    let selector = match kind {
        PresenceKind::Online => "row-presence-online",
        PresenceKind::Away => "row-presence-away",
        PresenceKind::Offline => "row-presence-offline",
    };
    Some(
        div()
            .id(SharedString::from(format!("{id}:presence")))
            .debug_selector(move || selector.to_owned())
            .test_support()
            .aria_label(label)
            .flex_none()
            .self_center()
            .size(px(8.))
            .rounded_full()
            .bg(color)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .into_any_element(),
    )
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
    let (store, room_id, user_id, name) = (
        env.store.clone(),
        env.room_id(),
        sender.to_owned(),
        sender_name(item),
    );
    Some(
        div()
            .id(SharedString::from(format!("{id}:advisory")))
            .test_support()
            .role(Role::Button)
            .aria_label(tf(
                "people.unverifiedDevices.badgeLabel",
                &[("name", &sender_name(item))],
            ))
            .flex_none()
            .self_start()
            .ml(px(-2.))
            .text_color(cx.theme().muted_foreground.opacity(0.75))
            .child(actions::icon("info").size(px(11.)))
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
            .on_click(move |_, window, cx| {
                super::advisory::open(
                    store.clone(),
                    room_id.clone(),
                    user_id.clone(),
                    name.clone(),
                    window,
                    cx,
                )
            })
            .into_any_element(),
    )
}

/// A click on the sender's name or picture opens their profile.
pub(crate) fn profile_button(
    item: &TimelineItem,
    id: &str,
    content: impl IntoElement,
    env: &Env,
) -> AnyElement {
    let Some(user_id) = item.sender.clone() else {
        return content.into_any_element();
    };
    let room_id = env.room_id();
    div()
        .id(SharedString::from(id.to_owned()))
        .test_support()
        .role(Role::Button)
        .aria_label(tf("people.openProfile", &[("name", &sender_name(item))]))
        .min_w_0()
        .cursor_pointer()
        .hover(|s| s.underline())
        .on_click(move |_, _, cx| super::links::open_profile(&room_id, &user_id, cx))
        .child(content)
        .into_any_element()
}

/// Takes back a message still going out, as high as the pill beside it.
fn cancel(item: &TimelineItem, id: &str, env: &Env, cx: &App) -> Option<AnyElement> {
    let (TimelineItemId::Transaction { transaction_id }, Some(TimelineSendState::Sending)) =
        (&item.id, &item.send_state)
    else {
        return None;
    };
    let (env, transaction_id) = (env.clone(), transaction_id.clone());
    let label = t("timeline.cancelSend");
    Some(
        div()
            .id(SharedString::from(format!("{id}:cancel")))
            .test_support()
            .role(Role::Button)
            .aria_label(label.clone())
            .cursor_pointer()
            .hover(|s| s.underline())
            .on_click(move |_, _, cx| super::cancel_send(&env, &transaction_id, cx))
            .child(pill(label, Tone::Quiet, cx))
            .into_any_element(),
    )
}

pub(crate) fn render(
    item: &TimelineItem,
    id: &str,
    show_name: bool,
    compact: bool,
    inline_status: Option<AnyElement>,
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
            .child(if compact {
                crate::format::clock(ms)
            } else {
                crate::format::message_time(ms, false)
            })
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
    });
    let can_write = env
        .store
        .read(cx)
        .state()
        .conversation_access()
        .send_admitted;
    let state = match &item.send_state {
        Some(TimelineSendState::Sending) if !can_write => {
            Some(("timeline.sendWaiting", Tone::Quiet))
        }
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
        // Keep a single-line floor in compact density even for a grouped row
        // without a timestamp, so inline reactions or readers never grow it.
        .when(compact, |this| this.min_h(px(16.)))
        .when(show_name, |this| {
            this.children(presence_dot(item, id, env, cx))
                .child(profile_button(
                    item,
                    &format!("{id}:name"),
                    div()
                        .debug_selector(|| "row-sender".to_owned())
                        .min_w_0()
                        .truncate()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(sender_name(item)),
                    env,
                ))
                .children(advisory(item, id, env, cx))
        })
        .children(time)
        .when(item.is_edited && !item.is_redacted, |this| {
            this.child(pill(t("timeline.editedMessage"), Tone::Quiet, cx))
        })
        .children(state.map(|(label, tone)| pill(t(label), tone, cx)))
        .children(cancel(item, id, env, cx))
        .when(sent, |this| {
            this.child(
                div()
                    .flex_none()
                    .text_color(theme.success)
                    .child(actions::icon("check").size(px(12.))),
            )
        })
        .children(inline_status)
        .into_any_element()
}
