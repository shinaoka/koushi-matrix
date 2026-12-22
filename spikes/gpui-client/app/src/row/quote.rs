//! The message a reply answers, as `.reply-quote` draws it in the shipped
//! timeline: a tinted box with a brand bar, the sender, then what they wrote.

use gpui_kit::{
    component::{ActiveTheme as _, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::protocol::TimelineItem;

use super::{Env, RowEvent};
use crate::i18n::t;

pub(crate) fn view(item: &TimelineItem, id: &str, env: &Env, cx: &App) -> Option<AnyElement> {
    let theme = cx.theme();
    let (name, preview, target) = match (&item.reply_quote, &item.in_reply_to_event_id) {
        (Some(quote), _) => (
            quote
                .sender_label
                .clone()
                .or_else(|| quote.sender.clone())
                .unwrap_or_default(),
            quote
                .body_preview
                .clone()
                .unwrap_or_else(|| t("timeline.replyQuoteUnavailable").to_string()),
            quote.can_open.then(|| quote.event_id.clone()),
        ),
        (None, Some(event_id)) => (
            String::new(),
            t("timeline.replyQuoteLoading").to_string(),
            Some(event_id.clone()),
        ),
        _ => return None,
    };
    let view = env.view.clone();
    Some(
        div()
            .id(SharedString::from(format!("{id}:quote")))
            .debug_selector(|| "reply-quote".to_owned())
            .test_support()
            .role(Role::Button)
            .aria_label(t("timeline.openOriginalMessage"))
            .mt(px(6.))
            .max_w(px(560.))
            .w_full()
            .py(px(7.))
            .px(px(10.))
            .border_l(px(3.))
            .border_color(theme.primary)
            .rounded(px(6.))
            .bg(theme.muted)
            .when_some(target.clone(), |this, _| {
                this.cursor_pointer()
                    .hover(|s| s.bg(theme.primary.opacity(0.06)))
            })
            .child(
                v_flex()
                    .gap(px(2.))
                    .min_w_0()
                    .when(!name.is_empty(), |this| {
                        this.child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.muted_foreground)
                                .child(name),
                        )
                    })
                    .child(
                        div()
                            .max_h(px(240.))
                            .overflow_hidden()
                            .text_size(px(13.))
                            .line_height(px(17.5))
                            .child(preview),
                    ),
            )
            .when_some(target, |this, event_id| {
                this.on_click(move |_, _, cx| {
                    let event_id = event_id.clone();
                    view.update(cx, |_, cx| cx.emit(RowEvent::Reveal { event_id }));
                })
            })
            .into_any_element(),
    )
}
