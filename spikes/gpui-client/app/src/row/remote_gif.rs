//! Remote GIFs under a message. Core finds them (only with the GIF picker on,
//! and only on the provider's media hosts), fetches the picture when this client
//! asks, and keeps it in its bounded cache. A card asks while its row is in the
//! viewport, draws what is ready, and gives the decoded picture back when the
//! row leaves it. Nothing here contacts the provider.

use std::collections::BTreeMap;

use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand, TimelineItem},
    state::GifRemoteMediaState,
};

use super::{Env, actions::icon, body};
use crate::{
    gif_media::{self, GifPicture},
    i18n::t,
};

const DEFAULT_SIZE: (f32, f32) = (280., 200.);
const MAX_SIZE: (f32, f32) = (360., 300.);
const MIN_SIZE: (f32, f32) = (96., 72.);

/// The size a GIF of `size` is drawn in, in points: fitted into the card's
/// limits, never enlarged, never tiny.
pub fn frame_size(size: Option<(u32, u32)>) -> (f32, f32) {
    match size {
        Some((w, h)) if w > 0 && h > 0 => {
            let (w, h) = (w as f32, h as f32);
            let scale = (MAX_SIZE.0 / w).min(MAX_SIZE.1 / h).min(1.);
            (
                (w * scale).round().max(MIN_SIZE.0),
                (h * scale).round().max(MIN_SIZE.1),
            )
        }
        _ => DEFAULT_SIZE,
    }
}

/// Whether the message is only a GIF's link whose picture is shown, so that its
/// text is left out.
pub fn replaces_body(
    item: &TimelineItem,
    on_screen: bool,
    cache: &BTreeMap<String, GifRemoteMediaState>,
) -> bool {
    on_screen
        && !item.is_redacted
        && item.remote_gifs.len() == 1
        && item.remote_gifs[0].standalone
        && matches!(
            cache.get(&item.remote_gifs[0].url),
            Some(GifRemoteMediaState::Ready { .. })
        )
}

pub fn replaces(item: &TimelineItem, on_screen: bool, env: &Env, cx: &App) -> bool {
    !item.remote_gifs.is_empty()
        && replaces_body(
            item,
            on_screen,
            &env.store.read(cx).state().gif_picker.media_cache,
        )
}

fn open(url: String) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |_, _, cx| {
        if body::is_openable(&url) {
            cx.open_url(&url);
        }
    }
}

/// The cards of a message, one for each GIF link Core named.
pub fn cards(
    item: &TimelineItem,
    id: &str,
    on_screen: bool,
    env: &Env,
    cx: &mut App,
) -> Option<AnyElement> {
    if item.is_redacted || item.remote_gifs.is_empty() {
        return None;
    }
    let images = env.media.update(cx, |cache, cx| cache.gif_images(cx));
    let cards = item.remote_gifs.iter().enumerate().map(|(ix, gif)| {
        card(
            &gif.url,
            format!("{id}:gif:{ix}"),
            on_screen,
            env,
            &images,
            cx,
        )
    });
    Some(
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .mt_1()
            .children(cards)
            .into_any_element(),
    )
}

fn card(
    url: &str,
    id: String,
    on_screen: bool,
    env: &Env,
    images: &Entity<gif_media::GifImages>,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let state = env
        .store
        .read(cx)
        .state()
        .gif_picker
        .media_cache
        .get(url)
        .cloned();
    let ready = match &state {
        Some(GifRemoteMediaState::Ready {
            source_ref,
            width,
            height,
            ..
        }) => Some((
            source_ref.clone(),
            width.zip(*height),
            gif_media::is_oversize(*width, *height),
        )),
        _ => None,
    };
    // Out of the viewport: no source, no picture; the frame keeps its place.
    if !on_screen {
        if let Some((source_ref, _, _)) = &ready {
            images.update(cx, |images, cx| images.forget(source_ref, cx));
        }
        return frame(id, frame_size(ready.and_then(|(_, size, _)| size)), &theme)
            .into_any_element();
    }
    let (picture, missing) = match &ready {
        Some((source_ref, _, false)) => {
            match images.update(cx, |images, cx| images.get(source_ref, cx)) {
                GifPicture::Ready(image) => (Some(image), false),
                GifPicture::Missing => (None, true),
                GifPicture::Decoding | GifPicture::Failed => (None, false),
            }
        }
        _ => (None, false),
    };
    if state.is_none() || missing {
        ask(url, env, images, cx);
    } else {
        images.update(cx, |images, _| images.answered(url));
    }
    let failed = matches!(state, Some(GifRemoteMediaState::Failed { .. }));
    let size = ready.as_ref().and_then(|(_, size, _)| *size);
    let unplayable = failed
        || matches!(ready, Some((_, _, true)))
        || ready
            .as_ref()
            .is_some_and(|(source_ref, ..)| images.read(cx).failed(source_ref));
    let link = url.to_owned();
    if unplayable {
        return div()
            .id(SharedString::from(id.clone()))
            .child(
                Button::new(SharedString::from(format!("{id}:link")))
                    .small()
                    .outline()
                    .icon(icon("external-link"))
                    .label(t("timeline.gifRemoteOpenLink"))
                    .on_click(open(link)),
            )
            .into_any_element();
    }
    let frame = frame(id.clone(), frame_size(size), &theme);
    match picture {
        Some(image) => frame
            .child(
                img(ImageSource::Render(image))
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            )
            .child(
                div()
                    .absolute()
                    .top_1()
                    .left_1()
                    .px(px(5.))
                    .py(px(2.))
                    .rounded(px(4.))
                    .bg(theme.background.opacity(0.7))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("timeline.gifPausedBadge")),
            )
            .child(
                div().absolute().top_1().right_1().child(
                    Button::new(SharedString::from(format!("{id}:link")))
                        .xsmall()
                        .ghost()
                        .icon(icon("external-link"))
                        .tooltip(t("timeline.gifRemoteOpenLink"))
                        .on_click(open(link)),
                ),
            )
            .into_any_element(),
        None => frame
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(t("timeline.gifRemoteLoading"))
            .into_any_element(),
    }
}

fn frame(id: String, (w, h): (f32, f32), theme: &gpui_kit::component::Theme) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .relative()
        .w(px(w))
        .max_w_full()
        .h(px(h))
        .rounded_md()
        .overflow_hidden()
        .bg(theme.muted)
}

/// Asks Core for the GIF, once until it answers.
fn ask(url: &str, env: &Env, images: &Entity<gif_media::GifImages>, cx: &mut App) {
    if !images.update(cx, |images, _| images.ask_once(url)) {
        return;
    }
    let url = url.to_owned();
    env.store.update(cx, |store, _| {
        store.bridge().send(|request_id| {
            CoreCommand::App(AppCommand::FetchRemoteGifMedia { request_id, url })
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use koushi_gpui_bridge::protocol::TimelineItemId;

    fn item(standalone: bool, count: usize) -> TimelineItem {
        let gifs: Vec<_> = (0..count)
            .map(|i| {
                serde_json::json!({
                    "url": format!("https://media.example.invalid/{i}.gif"),
                    "provider": "giphy",
                    "standalone": standalone,
                })
            })
            .collect();
        serde_json::from_value(serde_json::json!({
            "id": TimelineItemId::Event { event_id: "$a".into() },
            "sender": null, "body": "x", "timestamp_ms": null, "in_reply_to_event_id": null,
            "remote_gifs": gifs,
        }))
        .unwrap()
    }

    fn cache(ready: bool) -> BTreeMap<String, GifRemoteMediaState> {
        let state = if ready {
            GifRemoteMediaState::Ready {
                source_ref: "gif-remote/0123456789abcdef".into(),
                width: Some(10),
                height: Some(10),
                byte_count: 10,
            }
        } else {
            GifRemoteMediaState::Pending
        };
        [("https://media.example.invalid/0.gif".to_owned(), state)].into()
    }

    #[core::prelude::v1::test]
    fn frames_fit_the_limits_and_are_never_enlarged() {
        assert_eq!(frame_size(None), DEFAULT_SIZE);
        assert_eq!(frame_size(Some((0, 10))), DEFAULT_SIZE);
        assert_eq!(frame_size(Some((200, 150))), (200., 150.));
        assert_eq!(frame_size(Some((720, 300))), (360., 150.));
        assert_eq!(frame_size(Some((400, 600))), (200., 300.));
        // Tiny pictures get a usable box.
        assert_eq!(frame_size(Some((10, 10))), MIN_SIZE);
    }

    #[core::prelude::v1::test]
    fn only_a_shown_picture_replaces_a_message_that_is_just_its_link() {
        let alone = item(true, 1);
        assert!(replaces_body(&alone, true, &cache(true)));
        assert!(!replaces_body(&alone, true, &cache(false)));
        assert!(!replaces_body(&alone, false, &cache(true)));
        assert!(!replaces_body(&alone, true, &BTreeMap::new()));
        assert!(!replaces_body(&item(false, 1), true, &cache(true)));
        assert!(!replaces_body(&item(true, 2), true, &cache(true)));
    }
}
