//! The message a reply answers, as `.reply-quote` draws it in the shipped
//! timeline: a tinted box with a brand bar, the sender, then what they wrote.

use gpui_kit::{
    component::{ActiveTheme as _, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::TimelineItem,
    state::{AppState, ReplyQuote},
};

use super::{Env, RowEvent};
use crate::i18n::t;

/// Core labels a quote's sender only when the quoted event was already in the
/// timeline; a quote built from the reply's own details carries just the user
/// id. The profile cache has the name once it is known, as the header uses it.
pub(crate) fn sender_name(quote: &ReplyQuote, state: &AppState) -> String {
    if let Some(label) = quote
        .sender_label
        .as_deref()
        .filter(|l| !l.trim().is_empty())
    {
        return label.to_owned();
    }
    let Some(user_id) = quote.sender.as_deref() else {
        return String::new();
    };
    state
        .profile
        .users
        .get(user_id)
        .map(|p| {
            [p.display_label.as_str(), p.original_display_label.as_str()]
                .into_iter()
                .chain(p.display_name.as_deref())
                .find(|s| !s.trim().is_empty())
                .unwrap_or_default()
                .to_owned()
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| t("timeline.replyQuoteUnknownSender").to_string())
}

pub(crate) fn view(item: &TimelineItem, id: &str, env: &Env, cx: &App) -> Option<AnyElement> {
    let theme = cx.theme();
    let (name, preview, target) = match (&item.reply_quote, &item.in_reply_to_event_id) {
        (Some(quote), _) => (
            sender_name(quote, env.store.read(cx).state()),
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
    let formulas = koushi_gpui_bridge::preview_formulas(
        &preview,
        item.reply_quote
            .as_ref()
            .and_then(|quote| quote.formatted.as_ref())
            .map(|formatted| formatted.html.as_str()),
    );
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
                            .child(crate::preview::block(
                                &format!("{id}:quote"),
                                &preview,
                                &formulas,
                                13.,
                                &env.store,
                                cx,
                            )),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn quote(label: Option<&str>) -> ReplyQuote {
        serde_json::from_value(serde_json::json!({
            "event_id": "$e", "sender": "@member1:example.invalid",
            "sender_label": label, "body_preview": "hi", "state": "ready",
            "can_open": true,
        }))
        .unwrap()
    }

    #[core::prelude::v1::test]
    fn a_quote_without_a_label_uses_the_profile_name_never_the_user_id() {
        let mut state = AppState::default();
        let unknown = sender_name(&quote(None), &state);
        assert!(!unknown.contains("member1"), "{unknown}");
        state.profile.users.insert(
            "@member1:example.invalid".into(),
            serde_json::from_value(serde_json::json!({
                "user_id": "@member1:example.invalid", "display_name": "Member 1",
                "display_label": "Member 1", "avatar": null,
            }))
            .unwrap(),
        );
        assert_eq!(sender_name(&quote(None), &state), "Member 1");
        assert_eq!(sender_name(&quote(Some("Core Name")), &state), "Core Name");
    }
}
