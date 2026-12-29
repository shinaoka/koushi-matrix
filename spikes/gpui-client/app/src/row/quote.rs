//! The message a reply answers, as `.reply-quote` draws it in the shipped
//! timeline: a tinted box with a brand bar, the sender, then what they wrote.

use gpui_kit::{
    component::{ActiveTheme as _, tooltip::Tooltip, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::TimelineItem,
    state::{AppState, ReplyQuote, ReplyQuoteMedia, ReplyQuoteMediaKind, ReplyQuoteState},
};

use super::{Env, QuotedFile, RowEvent, actions};
use crate::{
    i18n::{t, tf},
    image_viewer,
    media::{MediaState, Variant},
};

/// The box a timeline preview keeps the original's shape in, as in the shipped
/// client: at most 240 x 160, clamped to these ratios.
const PREVIEW_MAX_WIDTH: f32 = 240.;
const PREVIEW_MAX_HEIGHT: f32 = 160.;
const PREVIEW_MIN_RATIO: f32 = 0.5;
const PREVIEW_MAX_RATIO: f32 = 3.;
const PREVIEW_FALLBACK_RATIO: f32 = 4. / 3.;

/// A quote of an image, a sticker or a video draws a picture of the original.
fn has_thumbnail(quote: &ReplyQuote) -> bool {
    quote.state == ReplyQuoteState::Ready
        && quote.media.is_some_and(|media| {
            matches!(
                media.kind,
                ReplyQuoteMediaKind::Image
                    | ReplyQuoteMediaKind::Sticker
                    | ReplyQuoteMediaKind::Video
            )
        })
}

/// The size of the preview from the media hints, so the box has its final
/// shape before the picture arrives and the quote never changes height.
fn preview_size(media: &ReplyQuoteMedia) -> (f32, f32) {
    let hinted = match (media.width, media.height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some(w as f32 / h as f32),
        _ => None,
    };
    let ratio = hinted
        .unwrap_or(PREVIEW_FALLBACK_RATIO)
        .clamp(PREVIEW_MIN_RATIO, PREVIEW_MAX_RATIO);
    let width = PREVIEW_MAX_WIDTH.min(PREVIEW_MAX_HEIGHT * ratio).round();
    (width, width / ratio)
}

fn media_label_id(kind: ReplyQuoteMediaKind) -> &'static str {
    match kind {
        ReplyQuoteMediaKind::Image => "timeline.replyQuoteKindImage",
        ReplyQuoteMediaKind::Sticker => "timeline.replyQuoteKindSticker",
        ReplyQuoteMediaKind::Video => "timeline.replyQuoteKindVideo",
        ReplyQuoteMediaKind::File => "timeline.replyQuoteKindFile",
        ReplyQuoteMediaKind::Audio => "timeline.replyQuoteKindAudio",
    }
}

/// The quote's text line. A picture already shows what the original is, so a
/// captionless one has no line instead of a redundant kind label.
fn body_text(quote: &ReplyQuote) -> Option<String> {
    if let Some(preview) = &quote.body_preview {
        return Some(preview.clone());
    }
    if has_thumbnail(quote) {
        return None;
    }
    let id = match (quote.media, quote.state) {
        (Some(media), _) => media_label_id(media.kind),
        (None, ReplyQuoteState::Loading) => "timeline.replyQuoteLoading",
        (None, ReplyQuoteState::Failed) => "timeline.replyQuoteFailed",
        (None, ReplyQuoteState::Redacted) => "timeline.redactedMessage",
        (None, ReplyQuoteState::Missing) => "timeline.replyQuoteMissing",
        (None, ReplyQuoteState::Unsupported) => "timeline.replyQuoteUnsupported",
        (None, ReplyQuoteState::Ready) => "timeline.replyQuoteUnavailable",
    };
    Some(t(id).to_string())
}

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

/// The picture of a quoted image, sticker or video, drawn only while its row is
/// on screen: the placeholder keeps the size, so nothing moves when it fills.
fn thumbnail(
    quote: &ReplyQuote,
    media: ReplyQuoteMedia,
    id: &str,
    file: Option<&QuotedFile>,
    on_screen: bool,
    env: &Env,
    sender: &str,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let (width, height) = preview_size(&media);
    let video = media.kind == ReplyQuoteMediaKind::Video;
    // A video without a small preview would be fetched whole.
    let fetchable = on_screen && (!video || media.has_thumbnail_source);
    let room_id = env.room_id();
    let path = fetchable
        .then(|| {
            env.media.update(cx, |cache, cx| {
                cache.get(&room_id, &quote.event_id, Variant::Thumbnail, cx)
            })
        })
        .and_then(|state| match state {
            MediaState::Ready(path) => Some(path),
            _ => None,
        });
    let picture = match path {
        Some(path) => {
            let images = env.media.update(cx, |cache, cx| cache.images(cx));
            img(path)
                .image_cache(&images)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        }
        None => actions::icon("image")
            .size(px(28.))
            .text_color(theme.muted_foreground)
            .into_any_element(),
    };
    let label = tf("timeline.replyQuoteThumbnailOpen", &[("sender", sender)]);
    let frame = div()
        .id(SharedString::from(format!("{id}:quote-picture")))
        .debug_selector(|| "reply-quote-picture".to_owned())
        .relative()
        .flex_none()
        .mt(px(4.))
        .w(px(width))
        .max_w_full()
        .h(px(height))
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .when(media.kind != ReplyQuoteMediaKind::Sticker, |this| {
            this.bg(theme.muted_foreground.opacity(0.1))
        })
        .child(picture)
        .when(video, |this| {
            this.child(
                div()
                    .absolute()
                    .size(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(gpui_kit::black().opacity(0.55))
                    .child(
                        actions::icon("play")
                            .size(px(12.))
                            .text_color(gpui_kit::white()),
                    ),
            )
        });
    // A video opens with the original message it belongs to, which plays it.
    if video {
        return frame.into_any_element();
    }
    let (store, cache, timeline) = (env.store.clone(), env.media.clone(), env.view.clone());
    let opened = image_viewer::Picture {
        event_id: quote.event_id.clone(),
        filename: file.map_or_else(
            || t(media_label_id(media.kind)).to_string(),
            |file| file.filename.clone(),
        ),
        size: file.and_then(|file| file.size),
        dimensions: media.width.zip(media.height),
        encrypted: file.is_some_and(|file| file.encrypted),
    };
    let tooltip = label.clone();
    frame
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .hover(|s| s.border_color(theme.primary))
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .on_click(move |_, window, cx| {
            // Not the quote's own click, which would scroll to the original.
            cx.stop_propagation();
            image_viewer::open_in_timeline(
                store.clone(),
                cache.clone(),
                room_id.clone(),
                opened.clone(),
                timeline.clone(),
                window,
                cx,
            );
        })
        .into_any_element()
}

pub(crate) fn view(
    item: &TimelineItem,
    id: &str,
    quoted_file: Option<&QuotedFile>,
    on_screen: bool,
    env: &Env,
    cx: &mut App,
) -> Option<AnyElement> {
    let (name, preview, target) = match (&item.reply_quote, &item.in_reply_to_event_id) {
        (Some(quote), _) => (
            sender_name(quote, env.store.read(cx).state()),
            body_text(quote),
            quote.can_open.then(|| quote.event_id.clone()),
        ),
        (None, Some(event_id)) => (
            String::new(),
            Some(t("timeline.replyQuoteLoading").to_string()),
            Some(event_id.clone()),
        ),
        _ => return None,
    };
    let picture = item
        .reply_quote
        .as_ref()
        .filter(|quote| has_thumbnail(quote))
        .and_then(|quote| {
            quote
                .media
                .map(|media| thumbnail(quote, media, id, quoted_file, on_screen, env, &name, cx))
        });
    let formulas = preview.as_deref().map(|preview| {
        koushi_gpui_bridge::preview_formulas(
            preview,
            item.reply_quote
                .as_ref()
                .and_then(|quote| quote.formatted.as_ref())
                .map(|formatted| formatted.html.as_str()),
        )
    });
    let theme = cx.theme().clone();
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
                    .children(preview.zip(formulas).map(|(preview, formulas)| {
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
                            ))
                    }))
                    .children(picture),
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

    fn media(width: Option<u64>, height: Option<u64>) -> ReplyQuoteMedia {
        serde_json::from_value(serde_json::json!({
            "kind": "image", "width": width, "height": height,
        }))
        .unwrap()
    }

    #[core::prelude::v1::test]
    fn the_preview_box_keeps_the_shape_within_the_limits() {
        assert_eq!(preview_size(&media(Some(400), Some(200))), (240., 120.));
        // A strip is clamped to three times as wide as tall.
        let (w, h) = preview_size(&media(Some(4000), Some(100)));
        assert!(w <= 240. && (w / h - 3.).abs() < 0.05);
        // A tall one to half as wide as tall.
        let (w, h) = preview_size(&media(Some(100), Some(4000)));
        assert!((w / h - 0.5).abs() < 0.01 && h <= 160.);
        let (w, h) = preview_size(&media(None, None));
        assert!((w / h - 4. / 3.).abs() < 0.02);
    }
}
