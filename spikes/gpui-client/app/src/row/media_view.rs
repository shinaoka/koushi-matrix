//! Pictures and attachment cards inside a row.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, button::Button, h_flex,
        spinner::Spinner, v_flex,
    },
    *,
};
use koushi_gpui_bridge::protocol::{
    TimelineItem, TimelineItemId, TimelineMedia, TimelineMediaKind,
};

use super::Env;
use crate::{
    i18n::t,
    image_viewer,
    media::{MediaState, SaveState, Variant},
};

const MAX_W: f32 = 420.;
const MAX_H: f32 = 320.;
const STICKER_MAX: f32 = 180.;
const UNKNOWN: (f32, f32) = (320., 240.);

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024. && unit < UNITS.len() - 1 {
        size /= 1024.;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{size:.1} {}", UNITS[unit])
    }
}

pub fn render(
    item: &TimelineItem,
    media: &TimelineMedia,
    id: &str,
    env: &Env,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    match media.kind {
        TimelineMediaKind::Image | TimelineMediaKind::Sticker => picture(item, media, id, env, cx),
        _ => card(item, media, id, env, cx),
    }
}

fn picture(
    item: &TimelineItem,
    media: &TimelineMedia,
    id: &str,
    env: &Env,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let sticker = media.kind == TimelineMediaKind::Sticker;
    let known = media
        .width
        .zip(media.height)
        .filter(|(w, h)| *w > 0 && *h > 0);
    let (w, h) = known.map_or(UNKNOWN, |(w, h)| (w as f32, h as f32));
    let (max_w, max_h) = if sticker {
        (STICKER_MAX, STICKER_MAX)
    } else {
        (MAX_W, MAX_H)
    };
    // Tiny pictures are not upscaled.
    let scale = (max_w / w).min(max_h / h).min(1.);
    let (frame_w, frame_h) = (w * scale, h * scale);

    let mut frame = div()
        .id(SharedString::from(format!("{id}:picture")))
        .relative()
        .flex_none()
        .w(px(frame_w))
        .max_w_full()
        .aspect_ratio(frame_w / frame_h)
        .rounded_md()
        .overflow_hidden()
        .when(!sticker, |this| this.bg(theme.muted));

    let TimelineItemId::Event { event_id } = &item.id else {
        // A local echo is not downloadable yet.
        return frame
            .flex()
            .items_center()
            .justify_center()
            .child(Spinner::new().small())
            .into_any_element();
    };
    let animated = media.mimetype.as_deref() == Some("image/gif");
    let variant = if media.thumbnail.is_some() && !animated && !sticker {
        Variant::Thumbnail
    } else {
        Variant::Original
    };
    let room_id = env.room_id();
    let state = env
        .media
        .update(cx, |cache, cx| cache.get(&room_id, event_id, variant, cx));
    let centered = || {
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
    };
    match state {
        MediaState::Loading => {
            frame = frame.child(centered().child(Spinner::new().small()));
        }
        MediaState::Failed => {
            let (cache, event_id) = (env.media.clone(), event_id.clone());
            frame = frame.child(
                centered()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(t("timeline.mediaDownloadFailed"))
                    .child(
                        Button::new(SharedString::from(format!("{id}:retry-image")))
                            .xsmall()
                            .outline()
                            .label(t("timeline.mediaDownloadRetry"))
                            .on_click(move |_, _, cx| {
                                cache.update(cx, |cache, cx| cache.retry(&event_id, cx))
                            }),
                    ),
            );
        }
        MediaState::Ready(path) => {
            let images = env.media.update(cx, |cache, cx| cache.images(cx));
            let fit = if known.is_some() {
                ObjectFit::Cover
            } else {
                ObjectFit::Contain
            };
            let muted = theme.muted_foreground;
            frame = frame.child(
                img(path)
                    .image_cache(&images)
                    .size_full()
                    .object_fit(fit)
                    .with_fallback(move || {
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(muted)
                            .child("Cannot display this image")
                            .into_any_element()
                    }),
            );
            let (cache, room_id, event_id, name) = (
                env.media.clone(),
                room_id,
                event_id.clone(),
                media.filename.clone(),
            );
            frame = frame.cursor_pointer().on_click(move |_, window, cx| {
                image_viewer::open(
                    cache.clone(),
                    room_id.clone(),
                    event_id.clone(),
                    name.clone(),
                    known,
                    window,
                    cx,
                );
            });
        }
    }
    frame.into_any_element()
}

/// The small preview of a video, when Core has one.
fn poster(
    item: &TimelineItem,
    media: &TimelineMedia,
    id: &str,
    env: &Env,
    cx: &mut App,
) -> Option<AnyElement> {
    let TimelineItemId::Event { event_id } = &item.id else {
        return None;
    };
    if media.kind != TimelineMediaKind::Video || media.thumbnail.is_none() {
        return None;
    }
    let room_id = env.room_id();
    let state = env
        .media
        .update(cx, |cache, cx| cache.get(&room_id, event_id, Variant::Thumbnail, cx));
    let MediaState::Ready(path) = state else {
        return None;
    };
    let images = env.media.update(cx, |cache, cx| cache.images(cx));
    Some(
        div()
            .id(SharedString::from(format!("{id}:poster")))
            .relative()
            .w(px(96.))
            .h(px(60.))
            .flex_none()
            .rounded_md()
            .overflow_hidden()
            .child(
                img(path)
                    .image_cache(&images)
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::empty()
                            .path("icons/play.svg")
                            .text_color(gpui_kit::white()),
                    ),
            )
            .into_any_element(),
    )
}

fn card(
    item: &TimelineItem,
    media: &TimelineMedia,
    id: &str,
    env: &Env,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let kind = match media.kind {
        TimelineMediaKind::Audio => t("timeline.replyQuoteKindAudio"),
        TimelineMediaKind::Video => t("timeline.replyQuoteKindVideo"),
        _ => t("timeline.replyQuoteKindFile"),
    };
    let detail = [
        Some(kind.to_string()),
        media.size.map(human_size),
        media.mimetype.clone(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let poster = poster(item, media, id, env, cx);
    let glyph = match media.kind {
        TimelineMediaKind::Audio => "music",
        TimelineMediaKind::Video => "video",
        _ => "file",
    };
    let actions = match &item.id {
        TimelineItemId::Event { event_id } => {
            let (state, opening, open_failed) = {
                let cache = env.media.read(cx);
                (
                    cache.save_state(event_id),
                    cache.is_opening(event_id),
                    cache.open_failed(event_id),
                )
            };
            let label = match state {
                Some(SaveState::Saving) => t("timeline.mediaDownloadPending"),
                Some(SaveState::Saved) => t("settings.propertySaved"),
                Some(SaveState::Failed) => t("timeline.mediaDownloadRetry"),
                None => t("settings.propertySave"),
            };
            let (cache, room_id, event_id, name) = (
                env.media.clone(),
                env.room_id(),
                event_id.clone(),
                media.filename.clone(),
            );
            let (open_cache, open_room, open_event) =
                (cache.clone(), room_id.clone(), event_id.clone());
            let open_label = if opening {
                t("timeline.mediaDownloadPending")
            } else if open_failed {
                t("timeline.mediaDownloadRetry")
            } else {
                t("timeline.mediaOpenFile")
            };
            Some(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .child(
                        Button::new(SharedString::from(format!("{id}:open")))
                            .small()
                            .outline()
                            .label(open_label)
                            .disabled(opening)
                            .on_click(move |_, _, cx| {
                                open_cache.update(cx, |cache, cx| {
                                    cache.open_external(&open_room, &open_event, cx)
                                })
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("{id}:save")))
                            .small()
                            .outline()
                            .label(label)
                            .disabled(state == Some(SaveState::Saving))
                            .on_click(move |_, _, cx| {
                                cache.update(cx, |cache, cx| {
                                    cache.save(&room_id, &event_id, &name, cx)
                                })
                            }),
                    ),
            )
        }
        _ => None,
    };
    h_flex()
        .w_full()
        .max_w(px(460.))
        .p_2()
        .gap_3()
        .items_center()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted.opacity(0.3))
        .child(match poster {
            Some(poster) => poster,
            None => div()
                .size_9()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .bg(theme.muted)
                .child(
                    Icon::empty()
                        .path(format!("icons/{glyph}.svg"))
                        .text_color(theme.muted_foreground),
                )
                .into_any_element(),
        })
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(media.filename.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(detail),
                ),
        )
        .children(actions)
        .into_any_element()
}
