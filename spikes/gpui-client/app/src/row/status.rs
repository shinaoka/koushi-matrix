//! What hangs under a message: the thread summary, reactions and read
//! receipts, sized as `.thread-summary-chip`, `.reaction-pill` and
//! `.message-receipts` are in the shipped stylesheet.

use std::{sync::Arc, time::Duration};

use gpui_kit::{
    component::{ActiveTheme as _, h_flex, hover_card::HoverCard, tooltip::Tooltip, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::protocol::{ReactionGroup, TimelineItem, TimelineItemId};

use super::{
    Env, RowEvent, actions,
    readers::{Person, open_reactors, open_readers},
};
use crate::{
    avatar,
    i18n::{t, tf},
};

/// A reaction's tooltip: who reacted, as far as Core lists them.
fn reaction_tip(group: &ReactionGroup) -> String {
    let names: Vec<String> = group
        .sender_preview
        .iter()
        .map(|s| s.display_label.clone().unwrap_or_else(|| s.user_id.clone()))
        .collect();
    let more = (group.count as usize).saturating_sub(names.len());
    let mut tip = names.join(", ");
    if more > 0 {
        let more = tf(
            "timeline.reactionSenderOverflow",
            &[("count", &more.to_string())],
        );
        if tip.is_empty() {
            tip = more.to_string();
        } else {
            tip = format!("{tip}, {more}");
        }
    }
    tip
}

/// A reaction key as text: a custom emoji has no glyph to name.
fn display_key(key: &str) -> String {
    if key.starts_with("mxc://") {
        String::from("emoji")
    } else {
        key.to_owned()
    }
}

/// The dialog of everyone who reacted with `group`'s emoji.
fn reactors(env: &Env, group: &ReactionGroup, window: &mut Window, cx: &mut App) {
    let me = super::actions::own_user_id(env.store.read(cx).state()).map(str::to_owned);
    let people = group
        .sender_preview
        .iter()
        .map(|s| Person {
            user_id: s.user_id.clone(),
            name: s.display_label.clone().unwrap_or_else(|| s.user_id.clone()),
            meta: (Some(&s.user_id) == me.as_ref()).then(|| t("people.you").to_string()),
        })
        .collect();
    open_reactors(
        env.store.clone(),
        env.room_id(),
        &display_key(&group.key),
        people,
        u64::from(group.count),
        window,
        cx,
    );
}

fn reaction_pill(
    group: &ReactionGroup,
    item: &TimelineItem,
    id: &str,
    env: &Env,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let tokens = crate::theme::tokens(cx);
    let tip = reaction_tip(group);
    let tip = (!tip.is_empty()).then(|| {
        SharedString::from(format!(
            "{}\n{tip}",
            tf(
                "timeline.reactionSenders",
                &[("key", &display_key(&group.key))]
            )
        ))
    });
    let (env, item, emoji) = (env.clone(), item.clone(), group.key.clone());
    // A custom emoji reacts with its content URI.
    let glyph = if group.key.starts_with("mxc://") {
        match avatar::emoji_image(&env.store, &group.key, cx) {
            Some(picture) => img(ImageSource::Render(picture))
                .size(px(16.))
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => div()
                .size(px(16.))
                .rounded_sm()
                .bg(theme.muted)
                .into_any_element(),
        }
    } else {
        div().child(group.key.clone()).into_any_element()
    };
    let own = group.reacted_by_me;
    h_flex()
        .id(SharedString::from(format!("{id}:chip:{}", group.key)))
        .debug_selector({
            let name = format!(
                "reaction-{}-{}",
                if own { "own" } else { "other" },
                group.key
            );
            move || name.clone()
        })
        .test_support()
        .role(Role::Button)
        .aria_label(SharedString::from(format!("{} {}", group.key, group.count)))
        .h(px(STRIP))
        .px(px(8.))
        .gap(px(5.))
        .items_center()
        .rounded_full()
        .border_1()
        .text_size(px(12.))
        .line_height(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .border_color(if own {
            theme.primary.opacity(0.42)
        } else {
            theme.border
        })
        .bg(if own {
            gpui_kit::rgb(tokens.pill).into()
        } else {
            theme.background
        })
        .text_color(if own {
            gpui_kit::rgb(tokens.pill_text).into()
        } else {
            theme.muted_foreground
        })
        .hover(|s| {
            let s = s.bg(theme.muted);
            if own {
                s
            } else {
                s.text_color(theme.foreground)
            }
        })
        .child(glyph)
        .child(group.count.to_string())
        .when_some(tip, |this, tip| {
            this.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        })
        .on_click({
            let (env, item, emoji) = (env.clone(), item.clone(), emoji.clone());
            move |_, _, cx| env.toggle_reaction(&item, &emoji, cx)
        })
        // The list of who reacted; a click has its own meaning here.
        .on_mouse_down(MouseButton::Right, {
            let (env, group) = (env.clone(), group.clone());
            move |_, window, cx| reactors(&env, &group, window, cx)
        })
        .into_any_element()
}

fn reactions(item: &TimelineItem, id: &str, env: &Env, cx: &mut App) -> Option<AnyElement> {
    if item.reactions.is_empty() || item.is_redacted {
        return None;
    }
    let chips: Vec<AnyElement> = item
        .reactions
        .iter()
        .map(|group| reaction_pill(group, item, id, env, cx))
        .collect();
    Some(
        h_flex()
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .gap(px(6.))
            .children(chips)
            .into_any_element(),
    )
}

/// Who has read up to this message, as Core's live signals list them: the
/// readers Core names, then how many more there are.
fn receipts(item: &TimelineItem, id: &str, env: &Env, cx: &mut App) -> Option<AnyElement> {
    use koushi_gpui_bridge::protocol::TimelineKind;
    let TimelineItemId::Event { event_id } = &item.id else {
        return None;
    };
    let state = Arc::clone(env.store.read(cx).state());
    let signals = state.live_signals.rooms.get(env.key.room_id())?;
    let summary = match &env.key.kind {
        TimelineKind::Room { .. } => signals.receipts_by_event.get(event_id),
        TimelineKind::Thread { root_event_id, .. } => signals
            .thread_receipts_by_event
            .get(root_event_id)?
            .get(event_id),
        TimelineKind::Focused {
            event_id: target, ..
        } => signals.focused_receipts_by_event.get(target)?.get(event_id),
    }?;
    if summary.readers.is_empty() && summary.overflow_count == 0 {
        return None;
    }
    let theme = cx.theme().clone();
    let mut lines = vec![
        tf(
            "timeline.readBy",
            &[("count", &summary.total_count.to_string())],
        )
        .to_string(),
    ];
    lines.extend(summary.readers.iter().map(|r| {
        let name = r.display_name.clone().unwrap_or_else(|| r.user_id.clone());
        match r.timestamp_ms {
            Some(ms) => format!("{name} {}", crate::format::moment(ms)),
            None => name,
        }
    }));
    if summary.overflow_count > 0 {
        lines.push(
            tf(
                "timeline.readReceiptOverflow",
                &[("count", &summary.overflow_count.to_string())],
            )
            .to_string(),
        );
    }
    let tip = SharedString::from(lines.join("\n"));
    let faces: Vec<AnyElement> = summary
        .readers
        .iter()
        .enumerate()
        .map(|(ix, reader)| {
            let name = reader
                .display_name
                .clone()
                .unwrap_or_else(|| reader.user_id.clone());
            div()
                .flex_none()
                .when(ix > 0, |this| this.ml(px(-5.)))
                .rounded_full()
                .border_2()
                .border_color(theme.background)
                .child(avatar::avatar(
                    &env.store,
                    reader.avatar.as_ref(),
                    &name,
                    &reader.user_id,
                    14.,
                    cx,
                ))
                .into_any_element()
        })
        .collect();
    let stack = h_flex()
        .id(SharedString::from(format!("{id}:receipts")))
        .test_support()
        .role(Role::Button)
        .aria_label(tip)
        .flex_none()
        .h(px(22.))
        .items_center()
        .cursor_pointer()
        .on_click({
            let (env, event_id) = (env.clone(), event_id.clone());
            let shown: Vec<Person> = summary
                .readers
                .iter()
                .map(|r| Person {
                    user_id: r.user_id.clone(),
                    name: r.display_name.clone().unwrap_or_else(|| r.user_id.clone()),
                    meta: r.timestamp_ms.map(crate::format::moment),
                })
                .collect();
            let total = summary.total_count;
            move |_, window, cx| {
                // Read now, not while the row is drawn: the list is being updated then.
                let source = env.view.read(cx).receipt_source(&event_id);
                open_readers(
                    env.store.clone(),
                    env.room_id(),
                    source,
                    shown.clone(),
                    total,
                    window,
                    cx,
                );
            }
        })
        .children(faces)
        .when(summary.overflow_count > 0, |this| {
            this.child(
                div()
                    .flex_none()
                    .ml(px(-5.))
                    .h(px(18.))
                    .min_w(px(22.))
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_2()
                    .border_color(theme.background)
                    .bg(theme.muted)
                    .text_color(theme.foreground)
                    .text_size(px(9.))
                    .font_weight(FontWeight::BOLD)
                    .child(format!("+{}", summary.overflow_count)),
            )
        });
    // The shipped popover: who read it, each with when, then how many more.
    let readers = summary.readers.clone();
    let (overflow, total, store) = (
        summary.overflow_count,
        summary.total_count,
        env.store.clone(),
    );
    Some(
        div()
            .flex_none()
            .ml_auto()
            .child(
                HoverCard::new(SharedString::from(format!("{id}:readers")))
                    .anchor(Anchor::BottomRight)
                    .open_delay(Duration::from_millis(150))
                    .close_delay(Duration::from_millis(100))
                    .trigger(stack)
                    .content(move |_, _, cx| {
                        let muted = cx.theme().muted_foreground;
                        v_flex()
                            .id("readers")
                            .w(px(260.))
                            .max_h(px(280.))
                            .overflow_y_scroll()
                            .p_2()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(muted)
                                    .child(tf("timeline.readBy", &[("count", &total.to_string())])),
                            )
                            .children(readers.iter().map(|reader| {
                                let name = reader
                                    .display_name
                                    .clone()
                                    .unwrap_or_else(|| reader.user_id.clone());
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(avatar::avatar(
                                        &store,
                                        reader.avatar.as_ref(),
                                        &name,
                                        &reader.user_id,
                                        20.,
                                        cx,
                                    ))
                                    .child(
                                        div().flex_1().min_w_0().truncate().text_sm().child(name),
                                    )
                                    .children(reader.timestamp_ms.map(|ms| {
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(crate::format::moment(ms))
                                    }))
                            }))
                            .when(overflow > 0, |this| {
                                this.child(div().text_xs().text_color(muted).child(tf(
                                    "timeline.readReceiptOverflow",
                                    &[("count", &overflow.to_string())],
                                )))
                            })
                    }),
            )
            .into_any_element(),
    )
}

fn pinned(item: &TimelineItem, env: &Env, cx: &App) -> bool {
    let TimelineItemId::Event { event_id } = &item.id else {
        return false;
    };
    env.store
        .read(cx)
        .state()
        .room_interactions
        .get(env.key.room_id())
        .is_some_and(|r| r.pinned_events.iter().any(|p| p.event_id == *event_id))
}

/// Height of the strip under the text, which holds one line of what it shows.
const STRIP: f32 = 22.;

/// The strip under the text: pin badge, reactions, then the readers at the
/// end. With `reserve` it is there when empty too.
pub(crate) fn row(
    item: &TimelineItem,
    id: &str,
    reserve: bool,
    env: &Env,
    cx: &mut App,
) -> Option<AnyElement> {
    let pin = pinned(item, env, cx).then(|| {
        h_flex()
            .flex_none()
            .gap(px(4.))
            .items_center()
            .text_size(px(12.))
            .font_weight(FontWeight::BOLD)
            .text_color(cx.theme().muted_foreground)
            .child(actions::icon("pin").size(px(12.)))
            .child(t("timeline.pinnedMessage"))
    });
    let reactions = reactions(item, id, env, cx);
    let receipts = receipts(item, id, env, cx);
    if !reserve && pin.is_none() && reactions.is_none() && receipts.is_none() {
        return None;
    }
    Some(
        h_flex()
            .debug_selector(|| "row-strip".to_owned())
            .mt(px(if reserve { 2. } else { 6. }))
            .min_h(px(STRIP))
            .gap(px(10.))
            .items_center()
            .children(pin)
            .children(reactions)
            .children(receipts)
            .into_any_element(),
    )
}

fn capped(count: u32) -> String {
    if count > 99 {
        String::from("99+")
    } else {
        count.to_string()
    }
}

/// "N replies · Name: excerpt" as the shipped chip words it.
fn summary_text(summary: &koushi_gpui_bridge::protocol::ThreadSummaryDto) -> String {
    let count = match summary.reply_count {
        // An anchored timeline knows the thread but not its size.
        0 => t("threads.open").to_string(),
        1 => t("timeline.threadReplyCountOne").to_string(),
        n => tf(
            "timeline.threadReplyCountMany",
            &[("count", &n.to_string())],
        )
        .to_string(),
    };
    let sender = summary.latest_sender.as_ref().map(|id| {
        summary
            .latest_sender_label
            .clone()
            .unwrap_or_else(|| id.clone())
    });
    let (template, values): (&str, Vec<(&str, String)>) =
        match (sender, summary.latest_body_preview.clone()) {
            (Some(sender), Some(preview)) => (
                "timeline.threadSummaryWithPreview",
                vec![("count", count), ("sender", sender), ("preview", preview)],
            ),
            (None, Some(preview)) => (
                "timeline.threadSummaryWithBody",
                vec![("count", count), ("preview", preview)],
            ),
            (Some(sender), None) => (
                "timeline.threadSummaryWithSender",
                vec![("count", count), ("sender", sender)],
            ),
            (None, None) => return count,
        };
    let values: Vec<(&str, &str)> = values.iter().map(|(k, v)| (*k, v.as_str())).collect();
    tf(template, &values).to_string()
}

/// The thread pill under a thread's root, with when the latest reply came.
pub(crate) fn thread_summary(
    item: &TimelineItem,
    id: &str,
    env: &Env,
    cx: &App,
) -> Option<AnyElement> {
    let summary = item.thread_summary.as_ref()?;
    let TimelineItemId::Event { event_id } = &item.id else {
        return None;
    };
    let theme = cx.theme();
    let text = summary_text(summary);
    // The latest reply stands somewhere in the translated line.
    let formulas = summary
        .latest_body_preview
        .as_deref()
        .and_then(|latest| text.rfind(latest))
        .map(|at| crate::preview::shifted(&summary.latest_preview_formulas, at))
        .unwrap_or_default();
    let (view, root) = (env.view.clone(), event_id.clone());
    let unread = summary.unread_count;
    let chip = h_flex()
        .id(SharedString::from(format!("{id}:thread")))
        .debug_selector(|| "thread-summary".to_owned())
        .test_support()
        .role(Role::Button)
        .aria_label(tf("timeline.openThreadSummary", &[("summary", &text)]))
        .relative()
        .mt(px(8.))
        .h(px(28.))
        .max_w(px(448.))
        .when(unread > 0, |this| this.mr(px(10.)))
        .px(px(10.))
        .gap(px(6.))
        .items_center()
        .rounded_full()
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.muted_foreground)
        .cursor_pointer()
        .hover(|s| {
            s.bg(theme.muted)
                .text_color(theme.foreground)
                .border_color(theme.primary.opacity(0.38))
        })
        .child(actions::icon("message-circle").size(px(13.)).flex_none())
        .child(
            crate::preview::line(&text, &formulas, 12., theme.muted_foreground)
                .flex_1()
                .min_w_0(),
        )
        .when(unread > 0, |this| {
            this.child(
                div()
                    .absolute()
                    .top(px(-7.))
                    .right(px(-9.))
                    .h(px(18.))
                    .min_w(px(18.))
                    .px(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .rounded_bl(px(3.))
                    .border_2()
                    .border_color(theme.background)
                    .bg(theme.danger)
                    .text_color(theme.danger_foreground)
                    .text_size(px(11.))
                    .font_weight(FontWeight::BOLD)
                    .child(capped(unread)),
            )
        })
        .on_click(move |_, _, cx| {
            let root_event_id = root.clone();
            view.update(cx, |_, cx| cx.emit(RowEvent::OpenThread { root_event_id }));
        });
    let latest = summary.latest_timestamp_ms.map(|ms| {
        h_flex()
            .mt(px(4.))
            .gap(px(8.))
            .flex_wrap()
            .text_size(px(12.))
            .text_color(theme.muted_foreground)
            .child(t("timeline.latestReplyAt"))
            .child(crate::format::message_time(ms, true))
    });
    Some(
        v_flex()
            .items_start()
            .child(chip)
            .children(latest)
            .into_any_element(),
    )
}
