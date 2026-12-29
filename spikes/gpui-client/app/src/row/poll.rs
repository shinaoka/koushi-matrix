//! A poll inside a row. Core owns the tally, the voter's selection, who may
//! vote and who may end it; this draws them and reports the clicked option.

use std::sync::{Arc, Mutex};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant},
        h_flex, v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{TimelineCommand, TimelineItem, TimelineItemId},
    state::{PollKind, TimelinePoll},
};

use super::{Env, actions::icon};
use crate::i18n::{t, tf};

/// Share of the votes an option holds, 0..=100.
pub fn percent(votes: u64, total: u64) -> u32 {
    (votes.saturating_mul(100) + total / 2)
        .checked_div(total)
        .map_or(0, |share| share.min(100) as u32)
}

fn count_text(id_one: &str, id_many: &str, count: u64) -> SharedString {
    tf(
        if count == 1 { id_one } else { id_many },
        &[("count", &count.to_string())],
    )
}

pub fn render(
    item: &TimelineItem,
    poll: &TimelinePoll,
    id: &str,
    avoid_actions: Option<Arc<Mutex<Vec<Bounds<Pixels>>>>>,
    env: &Env,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let event_id = match &item.id {
        TimelineItemId::Event { event_id } => Some(event_id.clone()),
        _ => None,
    };
    let can_write = env
        .store
        .read(cx)
        .state()
        .conversation_access()
        .send_admitted;
    let voting = can_write && poll.can_vote && event_id.is_some() && !poll.is_ended;
    let total = poll.total_votes.unwrap_or(0);

    let options = poll.options.iter().map(|option| {
        let votes = option.vote_count.filter(|_| poll.results_visible);
        let fill = votes.map_or(0, |v| percent(v, total));
        let (env, poll_event_id, option_id) = (env.clone(), event_id.clone(), option.id.clone());
        h_flex()
            .id(SharedString::from(format!("{id}:poll:{}", option.id)))
            .test_support()
            .role(Role::Button)
            .aria_label(SharedString::from(option.text.clone()))
            .relative()
            .w_full()
            .min_h(px(32.))
            .px_2()
            .py_1()
            .gap_2()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(if option.voted_by_me {
                theme.primary
            } else {
                theme.border
            })
            .overflow_hidden()
            .when(voting, |this| {
                this.cursor_pointer()
                    .hover(|s| s.bg(theme.muted.opacity(0.6)))
            })
            .when(!voting, |this| this.opacity(0.9))
            .when(votes.is_some(), |this| {
                this.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(relative(fill as f32 / 100.))
                        .bg(theme
                            .primary
                            .opacity(if option.is_winner { 0.28 } else { 0.14 })),
                )
            })
            .child(
                div()
                    .relative()
                    .size_4()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .when(option.voted_by_me, |this| {
                        this.bg(theme.primary)
                            .border_color(theme.primary)
                            .child(icon("check").size_3().text_color(theme.primary_foreground))
                    }),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .when(option.is_winner && poll.is_ended, |this| {
                        this.font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(option.text.clone()),
            )
            .when_some(votes, |this, votes| {
                this.child(
                    div()
                        .relative()
                        .flex_none()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(count_text("poll.voteCountOne", "poll.voteCountMany", votes)),
                )
            })
            .when(voting, |this| {
                this.on_click(move |_, _, cx| {
                    let (Some(poll_event_id), option_id) =
                        (poll_event_id.clone(), option_id.clone())
                    else {
                        return;
                    };
                    let key = env.key.clone();
                    env.command("vote", cx, move |request_id| {
                        TimelineCommand::TogglePollOption {
                            request_id,
                            key,
                            poll_event_id,
                            option_id,
                        }
                    });
                })
            })
    });

    let summary = if !poll.results_visible {
        t("poll.undisclosedNotice")
    } else if poll.is_ended {
        count_text(
            "poll.finalResultsWithVotesOne",
            "poll.finalResultsWithVotesMany",
            total,
        )
    } else {
        count_text("poll.totalVotesOne", "poll.totalVotesMany", total)
    };
    let end = (can_write && poll.can_end && !poll.is_ended)
        .then(|| event_id.clone())
        .flatten()
        .map(|poll_event_id| {
            let env = env.clone();
            let button = Button::new(SharedString::from(format!("{id}:poll-end")))
                .debug_selector(|| "poll-end".to_owned())
                .xsmall()
                .outline()
                .label(t("poll.endAction"))
                .on_click(move |_, window, cx| confirm_end(&env, &poll_event_id, window, cx));
            if let Some(record) = avoid_actions.clone() {
                div()
                    .relative()
                    .flex_none()
                    .child(button)
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                if let Ok(mut rects) = record.lock() {
                                    rects.push(bounds);
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .into_any_element()
            } else {
                button.into_any_element()
            }
        });

    v_flex()
        .w_full()
        .max_w(px(420.))
        .p_3()
        .gap_2()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted.opacity(0.25))
        .child(
            h_flex()
                .gap_2()
                .items_start()
                .child(
                    icon("chart-bar")
                        .size_4()
                        .flex_none()
                        .text_color(theme.muted_foreground),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(poll.question.clone()),
                )
                .when(poll.is_ended, |this| {
                    this.child(badge(t("poll.endedBadge"), &theme))
                })
                .when(
                    !poll.is_ended && poll.kind == PollKind::Undisclosed,
                    |this| this.child(badge(t("poll.undisclosedBadge"), &theme)),
                ),
        )
        .child(v_flex().gap_1().children(options))
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .min_w_0()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(summary),
                )
                .children(end),
        )
        .into_any_element()
}

fn badge(text: SharedString, theme: &gpui_kit::component::Theme) -> impl IntoElement {
    div()
        .flex_none()
        .px_1p5()
        .rounded_full()
        .bg(theme.muted)
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(text)
}

/// Ending is for everyone and cannot be undone.
fn confirm_end(env: &Env, poll_event_id: &str, window: &mut Window, cx: &mut App) {
    let (env, poll_event_id) = (env.clone(), poll_event_id.to_owned());
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (env, poll_event_id) = (env.clone(), poll_event_id.clone());
        alert
            .title(t("poll.endAction"))
            .confirm()
            .ok_text(t("poll.endAction"))
            .ok_variant(ButtonVariant::Danger)
            .on_ok(move |_, _, cx| {
                let (key, poll_event_id) = (env.key.clone(), poll_event_id.clone());
                env.command("end the poll", cx, move |request_id| {
                    TimelineCommand::EndPoll {
                        request_id,
                        key,
                        poll_event_id,
                    }
                });
                true
            })
    });
}

#[cfg(test)]
mod tests {
    use super::percent;

    #[core::prelude::v1::test]
    fn shares_round_and_stay_in_range() {
        assert_eq!(percent(0, 0), 0);
        assert_eq!(percent(1, 3), 33);
        assert_eq!(percent(2, 3), 67);
        assert_eq!(percent(5, 5), 100);
        assert_eq!(percent(9, 5), 100);
    }
}
