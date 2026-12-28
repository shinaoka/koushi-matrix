//! Link preview cards under a message. Core decides whether previews exist at
//! all (its policy) and fetches them for the rows this client says are on
//! screen; the card only draws what is ready.

use std::collections::HashSet;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    *,
};
use koushi_gpui_bridge::protocol::{
    LinkPreview, LinkPreviewState, TimelineCommand, TimelineItem, TimelineItemId,
};

use super::{Env, actions::icon, body};
use crate::{avatar, i18n::t};

fn event_id(item: &TimelineItem) -> Option<&str> {
    match &item.id {
        TimelineItemId::Event { event_id } => Some(event_id),
        _ => None,
    }
}

fn has_pending(item: &TimelineItem) -> bool {
    !item.is_redacted
        && item
            .link_previews
            .as_ref()
            .is_some_and(|p| p.iter().any(|p| p.state == LinkPreviewState::Pending))
}

/// What to tell Core after the visible rows changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PreviewPlan {
    /// A request is running for a row that left the screen: cancel them all
    /// (Core cancels per timeline) and ask again for the visible ones.
    pub cancel: bool,
    pub load: Vec<String>,
}

#[cfg(test)]
thread_local! {
    static MODEL_VISITS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn take_model_visits() -> u64 {
    MODEL_VISITS.with(|value| value.replace(0))
}

/// `visible` are the rows on screen, `all` the whole window, `requested` the
/// events asked for and still pending. With no outstanding requests (or all of
/// them still visible) the whole window is not scanned.
pub fn plan(
    visible: &[&TimelineItem],
    all: &[TimelineItem],
    requested: &HashSet<String>,
) -> PreviewPlan {
    let visible_ids: HashSet<&str> = visible.iter().filter_map(|i| event_id(i)).collect();
    let has_offscreen_request = requested
        .iter()
        .any(|id| !visible_ids.contains(id.as_str()));
    let stale = has_offscreen_request
        && all.iter().any(|item| {
            #[cfg(test)]
            MODEL_VISITS.with(|value| value.set(value.get() + 1));
            event_id(item).is_some_and(|id| {
                requested.contains(id) && !visible_ids.contains(id) && has_pending(item)
            })
        });
    let load = visible
        .iter()
        .filter(|item| has_pending(item))
        .filter_map(|item| event_id(item))
        .filter(|id| stale || !requested.contains(*id))
        .map(str::to_owned)
        .collect();
    PreviewPlan {
        cancel: stale,
        load,
    }
}

/// Events whose request is over (their previews are no longer pending).
pub fn settled(all: &[TimelineItem], requested: &mut HashSet<String>) {
    if requested.is_empty() {
        return;
    }
    let mut pending = HashSet::new();
    for item in all {
        #[cfg(test)]
        MODEL_VISITS.with(|value| value.set(value.get() + 1));
        if let Some(id) = event_id(item)
            && requested.contains(id)
            && has_pending(item)
        {
            pending.insert(id.to_owned());
        }
    }
    requested.retain(|id| pending.contains(id));
}

fn shown(preview: &LinkPreview) -> bool {
    preview.state == LinkPreviewState::Ready
        && (preview
            .title
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty())
            || preview
                .description
                .as_deref()
                .is_some_and(|t| !t.trim().is_empty()))
}

pub fn render(item: &TimelineItem, id: &str, env: &Env, cx: &mut App) -> Option<AnyElement> {
    if item.is_redacted {
        return None;
    }
    let event = event_id(item)?.to_owned();
    let cards: Vec<_> = item
        .link_previews
        .as_ref()?
        .iter()
        .enumerate()
        .filter(|(_, p)| shown(p))
        .collect();
    if cards.is_empty() {
        return None;
    }
    let theme = cx.theme().clone();
    let cards = cards.into_iter().map(|(ix, preview)| {
        let picture = preview
            .image
            .as_ref()
            .and_then(|image| avatar::thumbnail_image(&env.store, &image.thumbnail, cx));
        let url = preview.url.clone();
        let (env, event) = (env.clone(), event.clone());
        h_flex()
            .id(SharedString::from(format!("{id}:preview:{ix}")))
            .relative()
            .max_w(px(480.))
            .gap_3()
            .p_2()
            .items_start()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted.opacity(0.25))
            .when_some(picture, |this, picture| {
                this.child(
                    img(ImageSource::Render(picture))
                        .size(px(64.))
                        .flex_none()
                        .rounded_md()
                        .object_fit(ObjectFit::Cover),
                )
            })
            .child(
                v_flex()
                    .id(SharedString::from(format!("{id}:preview:{ix}:open")))
                    .flex_1()
                    .min_w_0()
                    .pr_6()
                    .cursor_pointer()
                    .when_some(preview.title.clone(), |this, title| {
                        this.child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .line_clamp(2)
                                .child(title),
                        )
                    })
                    .when_some(preview.description.clone(), |this, text| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .line_clamp(3)
                                .child(text),
                        )
                    })
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(theme.primary)
                            .child(preview.url.clone()),
                    )
                    .on_click(move |_, _, cx| {
                        if body::is_openable(&url) {
                            cx.open_url(&url);
                        }
                    }),
            )
            .child(
                div().absolute().top_1().right_1().child(
                    Button::new(SharedString::from(format!("{id}:preview:{ix}:hide")))
                        .xsmall()
                        .ghost()
                        .icon(icon("x"))
                        .tooltip(t("timeline.linkPreviewHide"))
                        .on_click(move |_, _, cx| {
                            let (key, event_id) = (env.key.clone(), event.clone());
                            env.command("hide the preview", cx, move |request_id| {
                                TimelineCommand::HideLinkPreview {
                                    request_id,
                                    key,
                                    event_id,
                                }
                            });
                        }),
                ),
            )
    });
    Some(v_flex().gap_1().mt_1().children(cards).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, state: &str) -> TimelineItem {
        serde_json::from_value(serde_json::json!({
            "id": TimelineItemId::Event { event_id: id.into() },
            "sender": null, "body": "x", "timestamp_ms": null, "in_reply_to_event_id": null,
            "link_previews": [{ "url": "https://example.invalid/", "state": state }],
        }))
        .unwrap()
    }

    #[core::prelude::v1::test]
    fn loads_visible_pending_rows_once() {
        let all = vec![
            item("$a", "pending"),
            item("$b", "ready"),
            item("$c", "pending"),
        ];
        let mut requested = HashSet::new();
        let first = plan(&[&all[0], &all[1]], &all, &requested);
        assert_eq!(first.load, ["$a"]);
        assert!(!first.cancel);
        requested.extend(first.load);
        assert_eq!(
            plan(&[&all[0], &all[1]], &all, &requested),
            PreviewPlan::default()
        );
    }

    #[core::prelude::v1::test]
    fn leaving_the_screen_cancels_and_asks_again_for_the_visible() {
        let all = vec![item("$a", "pending"), item("$c", "pending")];
        let requested: HashSet<String> = ["$a".to_owned()].into();
        let next = plan(&[&all[1]], &all, &requested);
        assert!(next.cancel);
        assert_eq!(next.load, ["$c"]);
    }

    #[core::prelude::v1::test]
    fn a_settled_request_is_forgotten() {
        let all = vec![item("$a", "ready"), item("$b", "tooLarge")];
        let mut requested: HashSet<String> = ["$a".to_owned(), "$b".to_owned()].into();
        settled(&all, &mut requested);
        assert!(requested.is_empty());
        assert!(!shown(&all[1].link_previews.as_ref().expect("previews")[0]));
    }

    #[core::prelude::v1::test]
    fn repeated_reports_with_no_pending_requests_do_not_scan_the_window() {
        let all = vec![
            item("$a", "ready"),
            item("$b", "pending"),
            item("$c", "ready"),
        ];
        let mut requested = HashSet::new();
        let _ = take_model_visits();
        settled(&all, &mut requested);
        let plan = plan(&[&all[0]], &all, &requested);
        assert_eq!(plan, PreviewPlan::default());
        assert_eq!(
            take_model_visits(),
            0,
            "empty requests must not scan all rows"
        );

        // A requested row that is still visible also needs no full-window scan.
        requested.insert("$b".to_owned());
        let _ = take_model_visits();
        let plan = plan(&[&all[1]], &all, &requested);
        assert_eq!(plan, PreviewPlan::default());
        assert_eq!(take_model_visits(), 0);

        // Once it leaves the screen, one bounded pass detects the stale request.
        let _ = take_model_visits();
        let plan = plan(&[&all[0]], &all, &requested);
        assert!(plan.cancel);
        assert!(plan.load.is_empty());
        assert!(take_model_visits() > 0);
    }
}
