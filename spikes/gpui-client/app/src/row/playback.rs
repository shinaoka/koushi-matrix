//! Playing audio and video from a row, where this system can (`player`): a
//! play button on the card, the player under an audio card while it is the one
//! playing, and a video opening in the viewer, which plays it there. Nothing is
//! fetched before the reader presses play.

use std::{any::Any, sync::Arc};

use gpui_kit::{
    component::{ActiveTheme as _, Icon, Sizable as _, button::Button, h_flex, spinner::Spinner},
    *,
};
use koushi_gpui_bridge::protocol::{
    TimelineItem, TimelineItemId, TimelineMedia, TimelineMediaKind,
};

use super::Env;
use crate::{
    i18n::{t, tf},
    image_viewer,
    media::{MediaState, Variant},
    player::{self, Kind, Player, PlayerEvent, RowState},
};

fn kind(media: &TimelineMedia) -> Option<Kind> {
    if !player::supported() {
        return None;
    }
    match media.kind {
        TimelineMediaKind::Audio => Some(Kind::Audio),
        TimelineMediaKind::Video => Some(Kind::Video),
        _ => None,
    }
}

fn event_id(item: &TimelineItem) -> Option<&String> {
    match &item.id {
        TimelineItemId::Event { event_id } => Some(event_id),
        _ => None,
    }
}

/// What opens a video in the viewer, playing it; `None` for anything that is
/// not a video this system plays here, or is too large to.
pub(super) fn video_opener(
    item: &TimelineItem,
    media: &TimelineMedia,
    env: &Env,
) -> Option<impl Fn(&mut Window, &mut App) + 'static> {
    if kind(media) != Some(Kind::Video) || !player::fits(media.size) {
        return None;
    }
    let event_id = event_id(item)?.clone();
    let (store, cache, room_id, timeline) = (
        env.store.clone(),
        env.media.clone(),
        env.room_id(),
        env.view.clone(),
    );
    let opened = image_viewer::Picture {
        event_id,
        filename: media.filename.clone(),
        size: media.size,
        dimensions: media.width.zip(media.height),
        encrypted: media.source.encrypted,
    };
    Some(move |window: &mut Window, cx: &mut App| {
        image_viewer::open_video_in_timeline(
            store.clone(),
            cache.clone(),
            room_id.clone(),
            opened.clone(),
            timeline.clone(),
            window,
            cx,
        );
    })
}

/// The play button of a card.
pub(super) fn play_button(
    item: &TimelineItem,
    media: &TimelineMedia,
    id: &str,
    env: &Env,
    cx: &App,
) -> Option<AnyElement> {
    let kind = kind(media)?;
    let event_id = event_id(item)?.clone();
    if !player::fits(media.size) {
        return None;
    }
    let owner = env.view.entity_id();
    if kind == Kind::Audio
        && !matches!(
            env.media.read(cx).players.state(owner, &event_id),
            RowState::Idle
        )
    {
        return None;
    }
    let label = match kind {
        Kind::Audio => tf(
            "timeline.mediaAudioPlayer",
            &[("filename", &media.filename)],
        ),
        Kind::Video => tf(
            "timeline.mediaVideoPlayer",
            &[("filename", &media.filename)],
        ),
    };
    let button = Button::new(SharedString::from(format!("{id}:play")))
        .small()
        .outline()
        .icon(Icon::empty().path("icons/play.svg"))
        .accessibility_label(label.clone())
        .tooltip(label);
    let (cache, room_id) = (env.media.clone(), env.room_id());
    Some(match kind {
        Kind::Audio => div()
            .debug_selector(|| "audio-play".to_owned())
            .child(button.on_click(move |_, _, cx| {
                cache.update(cx, |cache, cx| {
                    cache.players.want(owner, &event_id);
                    // The file is fetched now, because the reader asked.
                    cache.get(&room_id, &event_id, Variant::Original, cx);
                    cx.notify();
                })
            }))
            .into_any_element(),
        Kind::Video => {
            let open = video_opener(item, media, env)?;
            button
                .on_click(move |_, window, cx| open(window, cx))
                .into_any_element()
        }
    })
}

/// Under an audio card: the player while it is the one in this row, a spinner
/// while its file arrives, or the reason it cannot play.
pub(super) fn audio_under(
    item: &TimelineItem,
    media: &TimelineMedia,
    id: &str,
    env: &Env,
    cx: &mut App,
) -> Option<AnyElement> {
    if kind(media) != Some(Kind::Audio) {
        return None;
    }
    let event_id = event_id(item)?.clone();
    let theme = cx.theme().clone();
    if !player::fits(media.size) {
        return Some(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(t("timeline.mediaPlayerTooLarge"))
                .into_any_element(),
        );
    }
    let owner = env.view.entity_id();
    let state = env.media.read(cx).players.state(owner, &event_id);
    let player = match state {
        RowState::Idle => return None,
        RowState::Playing(player) => player,
        RowState::Wanted => {
            let room_id = env.room_id();
            match env.media.update(cx, |cache, cx| {
                cache.get(&room_id, &event_id, Variant::Original, cx)
            }) {
                MediaState::Loading => {
                    return Some(
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(Spinner::new().small())
                            .child(t("timeline.mediaDownloadPending"))
                            .into_any_element(),
                    );
                }
                MediaState::TooLarge => {
                    return Some(
                        h_flex()
                            .debug_selector(|| "audio-too-large".to_owned())
                            .gap_2()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t("timeline.mediaDownloadTooLarge"))
                            .into_any_element(),
                    );
                }
                MediaState::Failed => {
                    let (cache, failed) = (env.media.clone(), event_id.clone());
                    return Some(
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t("timeline.mediaDownloadFailed"))
                            .child(
                                div().debug_selector(|| "audio-retry".to_owned()).child(
                                    Button::new(SharedString::from(format!("{id}:retry-play")))
                                        .xsmall()
                                        .outline()
                                        .label(t("timeline.mediaDownloadRetry"))
                                        .on_click(move |_, _, cx| {
                                            cache.update(cx, |cache, cx| cache.retry(&failed, cx))
                                        }),
                                ),
                            )
                            .into_any_element(),
                    );
                }
                MediaState::Ready(path) => {
                    let label = tf(
                        "timeline.mediaAudioPlayer",
                        &[("filename", &media.filename)],
                    );
                    let made = env.media.update(cx, |cache, cx| {
                        let hold = cache
                            .hold(&event_id, Variant::Original)
                            .map(|hold| hold as Arc<dyn Any>);
                        let player = Player::create(&path, Kind::Audio, label, hold, cx)?;
                        let dismissed = event_id.clone();
                        // Escape on the player puts it away.
                        let subscription = cx.subscribe(&player, move |cache, _, event, cx| {
                            let PlayerEvent::Dismiss = event;
                            cache.players.release(owner, &dismissed);
                            cx.notify();
                        });
                        cache
                            .players
                            .start(owner, &event_id, player.clone(), subscription);
                        cx.notify();
                        Some(player)
                    });
                    let Some(player) = made else {
                        env.media
                            .update(cx, |cache, _| cache.players.release(owner, &event_id));
                        return None;
                    };
                    // The reader pressed play: it starts when it is ready.
                    player.update(cx, |player, cx| player.play(cx));
                    player
                }
            }
        }
    };
    Some(
        div()
            .w_full()
            .h(px(40.))
            .debug_selector(|| "audio-player".to_owned())
            .child(player)
            .into_any_element(),
    )
}
