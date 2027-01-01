//! Pictures and attachment cards inside a row.

use gpui_kit::base::TestTextExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::ContextMenuExt as _,
        popover::{Popover, PopoverState},
        spinner::Spinner,
        tooltip::Tooltip,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::protocol::{
    TimelineItem, TimelineItemId, TimelineMedia, TimelineMediaKind,
};

use super::{Env, RowEvent, RowUi, actions, file_text, toolbar};
use crate::{
    i18n::{t, tf},
    image_viewer,
    media::{MediaState, OpenFailure, PdfState, SaveState, TextState, Variant, may_open},
    pdf::{self, PdfFailure},
    pdf_viewer,
};

const MAX_W: f32 = 420.;
const MAX_H: f32 = 320.;
const STICKER_MAX: f32 = 180.;
const UNKNOWN: (f32, f32) = (320., 240.);

pub fn render(
    item: &TimelineItem,
    media: &TimelineMedia,
    id: &str,
    ui: &Entity<RowUi>,
    env: &Env,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    match media.kind {
        TimelineMediaKind::Image | TimelineMediaKind::Sticker => {
            picture(item, media, id, ui, env, window, cx)
        }
        _ => card(item, media, id, env, cx),
    }
}

fn picture(
    item: &TimelineItem,
    media: &TimelineMedia,
    id: &str,
    ui: &Entity<RowUi>,
    env: &Env,
    window: &mut Window,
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
        .debug_selector(|| "picture-frame".to_owned())
        .rounded_md()
        .overflow_hidden()
        .when(!sticker, |this| this.bg(theme.muted));

    let TimelineItemId::Event { event_id } = &item.id else {
        // A local echo is not downloadable yet.
        let frame = frame
            .flex()
            .items_center()
            .justify_center()
            .child(Spinner::new().small())
            .size_full();
        return crate::ui::picture_frame(frame_w, frame_h, frame).into_any_element();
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
        MediaState::TooLarge => {
            frame = frame.child(
                centered()
                    .debug_selector(|| "picture-too-large".to_owned())
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(t("timeline.mediaDownloadTooLarge")),
            );
        }
        MediaState::Failed => {
            let (cache, event_id) = (env.media.clone(), event_id.clone());
            frame = frame.child(
                centered()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(t("timeline.mediaDownloadFailed"))
                    .child(
                        div().debug_selector(|| "picture-retry".to_owned()).child(
                            Button::new(SharedString::from(format!("{id}:retry-image")))
                                .xsmall()
                                .outline()
                                .label(t("timeline.mediaDownloadRetry"))
                                .on_click(move |_, _, cx| {
                                    cache.update(cx, |cache, cx| cache.retry(&event_id, cx))
                                }),
                        ),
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
            let (store, cache, room_id, timeline, opened) = (
                env.store.clone(),
                env.media.clone(),
                room_id,
                env.view.clone(),
                image_viewer::Picture {
                    event_id: event_id.clone(),
                    filename: media.filename.clone(),
                    size: media.size,
                    dimensions: known,
                    encrypted: media.source.encrypted,
                },
            );
            frame = frame.child(
                div()
                    .id(SharedString::from(format!("{id}:picture-open")))
                    .size_full()
                    .cursor_pointer()
                    .on_click(move |_, window, cx| {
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
                    .child(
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
                                    .child(crate::i18n::t("mediaGallery.noPreview"))
                                    .into_any_element()
                            }),
                    ),
            );
        }
    }
    if !sticker {
        let focus = ui.update(cx, |ui, cx| {
            ui.media_focus
                .get_or_insert_with(|| cx.focus_handle().tab_stop(true))
                .clone()
        });
        let focused = focus.contains_focused(window, cx);
        let ui_ref = ui.read(cx);
        let show_details = ui_ref.media_hovered
            || ui_ref.media_details_hovered
            || ui_ref.media_details_open
            || focused;
        let hover_ui = ui.clone();
        frame = frame
            .track_focus(&focus)
            .on_hover(move |hovered, _, cx| {
                hover_ui.update(cx, |ui, cx| {
                    if ui.media_hovered != *hovered {
                        ui.media_hovered = *hovered;
                        cx.notify();
                    }
                });
            })
            .when(show_details, |this| {
                this.child(media_details_overlay(media, id, ui, cx))
            });
    }
    let menu_item = item.clone();
    let menu_env = env.clone();
    let menu_event_id = event_id.clone();
    let frame = frame.context_menu(move |menu, window, cx| {
        let plan = actions::plan(
            &menu_item,
            &menu_env.room_id(),
            menu_env.store.read(cx).state(),
        );
        let selected = Some(gpui_kit::base::TextSelection::selected_text(window, cx))
            .filter(|text| !text.trim().is_empty());
        toolbar::build_menu(menu, plan, selected, &menu_env, &menu_item, &menu_event_id)
    });
    crate::ui::picture_frame(frame_w, frame_h, frame.size_full()).into_any_element()
}

/// Top-right details button and popover on timeline images, matching Tauri's
/// `TimelineMedia` info trigger and `MediaDetailsPopup` (shown on hover, focus,
/// or while the popover is open).
fn media_details_overlay(
    media: &TimelineMedia,
    id: &str,
    ui: &Entity<RowUi>,
    cx: &App,
) -> AnyElement {
    let details_label = tf("timeline.mediaDetails", &[("filename", &media.filename)]);
    let filename = media.filename.clone();
    let encrypted = media.source.encrypted;
    let metadata: Vec<String> = [
        media.mimetype.clone(),
        media.size.map(crate::format::size),
        media
            .width
            .zip(media.height)
            .filter(|(w, h)| *w > 0 && *h > 0)
            .map(|(w, h)| format!("{w}\u{d7}{h}")),
    ]
    .into_iter()
    .flatten()
    .collect();
    let id_owned = id.to_owned();
    let theme = cx.theme().clone();
    let open = ui.read(cx).media_details_open;
    let hover_ui = ui.clone();
    let change_ui = ui.clone();
    let close_ui = ui.clone();
    div()
        .id(SharedString::from(format!("{id}:media-details-overlay")))
        .absolute()
        .top(px(6.))
        .right(px(6.))
        .occlude()
        .on_hover(move |hovered, _, cx| {
            hover_ui.update(cx, |ui, cx| {
                if ui.media_details_hovered != *hovered {
                    ui.media_details_hovered = *hovered;
                    cx.notify();
                }
            });
        })
        .child(
            Popover::new(SharedString::from(format!("{id}:media-details")))
                .anchor(Anchor::TopRight)
                .open(open)
                .on_open_change(move |open, _, cx| {
                    let open = *open;
                    change_ui.update(cx, |ui, cx| {
                        let changed =
                            ui.media_details_open != open || (!open && ui.media_details_hovered);
                        ui.media_details_open = open;
                        if !open {
                            ui.media_details_hovered = false;
                        }
                        if changed {
                            cx.notify();
                        }
                    });
                })
                .trigger(
                    Button::new(SharedString::from(format!("{id}:media-details-trigger")))
                        .debug_selector(|| "media-details-trigger".to_owned())
                        .xsmall()
                        .outline()
                        .bg(theme.background.opacity(0.88))
                        .icon(Icon::empty().path("icons/info.svg"))
                        .accessibility_label(details_label.clone())
                        .tooltip(details_label),
                )
                .content(
                    move |_: &mut PopoverState, _: &mut Window, cx: &mut Context<PopoverState>| {
                        let popover = cx.entity();
                        let close_ui = close_ui.clone();
                        let theme = cx.theme().clone();
                        let title = t("timeline.mediaDetailsTitle");
                        let close_label = t("timeline.closeMediaDetails");
                        v_flex()
                            .id(SharedString::from(format!("{id_owned}:media-details-body")))
                            .debug_selector(|| "media-details-popover".to_owned())
                            .test_support()
                            .role(Role::Dialog)
                            .aria_label(title.clone())
                            .w(px(240.))
                            .gap_1p5()
                            .child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.muted_foreground)
                                            .child(title.clone())
                                            .test_text(title),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!(
                                            "{id_owned}:media-details-close"
                                        )))
                                        .debug_selector(|| "media-details-close".to_owned())
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Close)
                                        .accessibility_label(close_label.clone())
                                        .tooltip(close_label)
                                        .on_click(
                                            move |_, window, cx| {
                                                close_ui.update(cx, |ui, cx| {
                                                    ui.media_details_open = false;
                                                    ui.media_details_hovered = false;
                                                    cx.notify();
                                                });
                                                popover.update(cx, |state, cx| {
                                                    state.dismiss(window, cx);
                                                });
                                            },
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(filename.clone()),
                            )
                            .when(!metadata.is_empty() || encrypted, |this| {
                                this.child(
                                    v_flex()
                                        .gap_0p5()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .children(metadata.iter().cloned().map(|v| div().child(v)))
                                        .when(encrypted, |list| {
                                            list.child(div().child(t("timeline.encryptedMedia")))
                                        }),
                                )
                            })
                    },
                ),
        )
        .into_any_element()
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
    let state = env.media.update(cx, |cache, cx| {
        cache.get(&room_id, event_id, Variant::Thumbnail, cx)
    });
    let MediaState::Ready(path) = state else {
        return None;
    };
    let images = env.media.update(cx, |cache, cx| cache.images(cx));
    // Where this system plays it, the picture opens the video in the viewer.
    let open = super::playback::video_opener(item, media, env);
    Some(
        div()
            .id(SharedString::from(format!("{id}:poster")))
            .relative()
            .w(px(96.))
            .h(px(60.))
            .flex_none()
            .rounded_md()
            .overflow_hidden()
            .when_some(open, |this, open| {
                this.cursor_pointer()
                    .on_click(move |_, window, cx| open(window, cx))
            })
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

/// A Markdown attachment opens as a document, not in another application.
pub(crate) fn is_markdown(media: &TimelineMedia) -> bool {
    let mime = media.mimetype.as_deref().unwrap_or("").to_ascii_lowercase();
    if matches!(mime.as_str(), "text/markdown" | "text/x-markdown") {
        return true;
    }
    let non_text = ["image/", "audio/", "video/", "application/pdf"]
        .iter()
        .any(|p| mime.starts_with(p));
    let name = media.filename.to_ascii_lowercase();
    !non_text
        && [".md", ".markdown", ".mdown"]
            .iter()
            .any(|e| name.ends_with(e))
}

/// "Compare with vN" for a Markdown version that has a previous one.
fn diff_button(
    item: &TimelineItem,
    media: &TimelineMedia,
    id: &str,
    env: &Env,
) -> Option<AnyElement> {
    let version = media.document_version.as_ref()?;
    let previous = version.previous_event_id.clone()?;
    let TimelineItemId::Event { event_id } = &item.id else {
        return None;
    };
    let previous_version = version.version.checked_sub(1).filter(|v| *v > 0)?;
    let (view, room_id, filename, current) = (
        env.view.clone(),
        env.room_id(),
        media.filename.clone(),
        event_id.clone(),
    );
    let current_version = version.version;
    Some(
        div()
            .debug_selector(|| "file-diff".to_owned())
            .child(
                Button::new(SharedString::from(format!("{id}:diff")))
                    .xsmall()
                    .link()
                    .label(tf(
                        "timeline.mediaDocumentDiffWithPrevious",
                        &[("version", &previous_version.to_string())],
                    ))
                    .on_click(move |_, _, cx| {
                        let event = RowEvent::OpenDocumentDiff {
                            room_id: room_id.clone(),
                            filename: filename.clone(),
                            previous_event_id: previous.clone(),
                            previous_version,
                            current_event_id: current.clone(),
                            current_version,
                        };
                        view.update(cx, |_, cx| cx.emit(event));
                    }),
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
        media.document_version.as_ref().map(|v| {
            tf(
                "timeline.mediaDocumentVersion",
                &[("version", &v.version.to_string())],
            )
            .to_string()
        }),
        media.size.map(crate::format::size),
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
            let (state, opening, open_failure) = {
                let cache = env.media.read(cx);
                (
                    cache.save_state(event_id),
                    cache.is_opening(event_id),
                    cache.open_failure(event_id),
                )
            };
            let label = match state {
                Some(SaveState::Saving) => t("timeline.mediaDownloadPending"),
                Some(SaveState::Saved) => t("settings.propertySaved"),
                Some(SaveState::TooLarge) => t("timeline.mediaDownloadTooLarge"),
                Some(SaveState::Failed) => t("timeline.mediaDownloadRetry"),
                None => t("settings.propertySave"),
            };
            let (cache, room_id, event_id, name, save_is_image, save_timestamp_ms) = (
                env.media.clone(),
                env.room_id(),
                event_id.clone(),
                media.filename.clone(),
                matches!(
                    media.kind,
                    TimelineMediaKind::Image | TimelineMediaKind::Sticker
                ),
                item.timestamp_ms,
            );
            let (open_cache, open_room, open_event, open_name) = (
                cache.clone(),
                room_id.clone(),
                event_id.clone(),
                name.clone(),
            );
            let open_too_large = open_failure == Some(OpenFailure::TooLarge);
            let open_label = if opening {
                t("timeline.mediaDownloadPending")
            } else if open_too_large {
                t("timeline.mediaDownloadTooLarge")
            } else if open_failure.is_some() {
                t("timeline.mediaDownloadRetry")
            } else {
                t("timeline.mediaOpenFile")
            };
            let play = super::playback::play_button(item, media, id, env, cx);
            let markdown = is_markdown(media);
            let shows_pdf = opens_here(media);
            let opens = shows_pdf || markdown || may_open(&media.filename);
            let view = env.view.clone();
            let thread_root = item.thread_root.clone();
            Some(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .children(play)
                    .children(opens.then(|| {
                        div().debug_selector(|| "file-open".to_owned()).child(
                            Button::new(SharedString::from(format!("{id}:open")))
                                .small()
                                .outline()
                                .label(open_label)
                                .disabled(open_too_large || (opening && !markdown))
                                .on_click(move |_, window, cx| {
                                    if shows_pdf {
                                        pdf_viewer::open(
                                            open_cache.clone(),
                                            open_room.clone(),
                                            open_event.clone(),
                                            open_name.clone(),
                                            window,
                                            cx,
                                        );
                                    } else if markdown {
                                        let event = RowEvent::OpenDocument {
                                            room_id: open_room.clone(),
                                            event_id: open_event.clone(),
                                            filename: open_name.clone(),
                                            thread_root_event_id: thread_root.clone(),
                                        };
                                        view.update(cx, |_, cx| cx.emit(event));
                                    } else {
                                        open_cache.update(cx, |cache, cx| {
                                            cache.open_external(
                                                &open_room,
                                                &open_event,
                                                &open_name,
                                                cx,
                                            )
                                        })
                                    }
                                }),
                        )
                    }))
                    .child(
                        Button::new(SharedString::from(format!("{id}:save")))
                            .small()
                            .outline()
                            .label(label)
                            .disabled(matches!(
                                state,
                                Some(SaveState::Saving | SaveState::TooLarge)
                            ))
                            .on_click(move |_, _, cx| {
                                cache.update(cx, |cache, cx| {
                                    cache.save_with_meta(
                                        &room_id,
                                        &event_id,
                                        &name,
                                        save_is_image,
                                        save_timestamp_ms,
                                        cx,
                                    )
                                })
                            }),
                    ),
            )
        }
        _ => None,
    };
    let diff_button = diff_button(item, media, id, env);
    let preview = text_preview(item, media, id, env, cx)
        .or_else(|| pdf_preview(item, media, id, env, cx))
        .or_else(|| super::playback::audio_under(item, media, id, env, cx));
    let head = h_flex()
        .gap_3()
        .items_center()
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
                    crate::ui::label(media.filename.clone())
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM),
                )
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(detail),
                )
                .children(diff_button),
        )
        .children(actions);
    v_flex()
        .w(px(460.))
        .max_w_full()
        .p_2()
        .gap_1()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted.opacity(0.3))
        .child(head)
        .children(preview)
        .into_any_element()
}

fn is_pdf(media: &TimelineMedia) -> bool {
    media.kind == TimelineMediaKind::File
        && file_text::is_pdf(&media.filename, media.mimetype.as_deref())
}

/// A PDF small enough to be shown here; a larger one opens in another
/// application.
fn opens_here(media: &TimelineMedia) -> bool {
    is_pdf(media) && media.size.is_none_or(|size| size <= pdf::MAX_BYTES)
}

/// The first page of a PDF under its card, which opens the whole file.
fn pdf_preview(
    item: &TimelineItem,
    media: &TimelineMedia,
    id: &str,
    env: &Env,
    cx: &mut App,
) -> Option<AnyElement> {
    let TimelineItemId::Event { event_id } = &item.id else {
        return None;
    };
    if !is_pdf(media) {
        return None;
    }
    let theme = cx.theme().clone();
    let note = |text: &str| {
        div()
            .debug_selector(|| "file-pdf-note".to_owned())
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(t(text))
            .into_any_element()
    };
    if !opens_here(media) {
        return Some(note("timeline.mediaPdfTooLarge"));
    }
    // Neither fetched nor drawn unasked: the reader opens it.
    if media.size.is_none_or(|size| size > pdf::AUTO_MAX_BYTES) {
        return None;
    }
    let room_id = env.room_id();
    let state = env
        .media
        .update(cx, |cache, cx| cache.pdf_preview(&room_id, event_id, cx));
    let (page, (w, h)) = match state {
        PdfState::Loading => return None,
        PdfState::Failed(PdfFailure::TooLarge) => return Some(note("timeline.mediaPdfTooLarge")),
        PdfState::Failed(PdfFailure::Unreadable) => {
            return Some(note("timeline.mediaPdfPreviewFailed"));
        }
        PdfState::Ready { page, size } => (page, size),
    };
    let label = tf(
        "timeline.mediaPdfPreviewOpen",
        &[("filename", &media.filename)],
    );
    let (cache, event_id, filename) = (env.media.clone(), event_id.clone(), media.filename.clone());
    let thumbnail = div()
        .id(SharedString::from(format!("{id}:pdf-preview")))
        .debug_selector(|| "file-pdf".to_owned())
        .flex_none()
        .rounded(px(4.))
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
        .cursor_pointer()
        .child(img(page.image).w(px(w)).h(px(h)))
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        .on_click(move |_, window, cx| {
            pdf_viewer::open(
                cache.clone(),
                room_id.clone(),
                event_id.clone(),
                filename.clone(),
                window,
                cx,
            )
        });
    Some(
        v_flex()
            .pt_1()
            .gap_1()
            .items_start()
            .child(thumbnail)
            .when(page.partial, |this| {
                this.child(note("timeline.pdfContentPartial"))
            })
            .into_any_element(),
    )
}

/// The first lines of a text file under its card; the whole text opens in the
/// document pane. Fetched only while the card is drawn.
fn text_preview(
    item: &TimelineItem,
    media: &TimelineMedia,
    id: &str,
    env: &Env,
    cx: &mut App,
) -> Option<AnyElement> {
    let TimelineItemId::Event { event_id } = &item.id else {
        return None;
    };
    if !file_text::previews(media) {
        return None;
    }
    let theme = cx.theme().clone();
    let room_id = env.room_id();
    let state = env
        .media
        .update(cx, |cache, cx| cache.text_preview(&room_id, event_id, cx));
    let (view, event_id, filename, thread_root) = (
        env.view.clone(),
        event_id.clone(),
        media.filename.clone(),
        item.thread_root.clone(),
    );
    Some(match state {
        TextState::Loading => div().into_any_element(),
        TextState::TooLarge => div()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(t("timeline.mediaDownloadTooLarge"))
            .into_any_element(),
        TextState::Failed => div()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(t("timeline.mediaTextPreviewFailed"))
            .into_any_element(),
        TextState::Ready(lines) => {
            let label = tf(
                "timeline.mediaTextPreviewOpen",
                &[("filename", &media.filename)],
            );
            div()
                .id(SharedString::from(format!("{id}:text-preview")))
                .debug_selector(|| "file-text".to_owned())
                .w_full()
                .px_1()
                .rounded_sm()
                .cursor_pointer()
                .hover(|style| style.bg(theme.muted))
                .overflow_hidden()
                .font_family("Menlo")
                .text_xs()
                .line_height(relative(1.45))
                .text_color(theme.muted_foreground)
                .whitespace_nowrap()
                .child(lines.to_string())
                .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
                .on_click(move |_, _, cx| {
                    let event = RowEvent::OpenDocument {
                        room_id: room_id.clone(),
                        event_id: event_id.clone(),
                        filename: filename.clone(),
                        thread_root_event_id: thread_root.clone(),
                    };
                    view.update(cx, |_, cx| cx.emit(event));
                })
                .into_any_element()
        }
    })
}
