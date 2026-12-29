//! Files and media shared in a room: kind filters, filename search, sorting,
//! thumbnails for the rows on screen, save, and a jump to the message.

use std::time::Duration;

use gpui_kit::base::TestTextExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, Size,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        spinner::Spinner,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand},
    state::{
        AttachmentFilter, AttachmentKind, AttachmentResult, AttachmentScope, AttachmentSort,
        EventNavigationSource, FilesViewScope, FilesViewState,
    },
};

use super::ui::jump;
use crate::ui::{list_row, note, problem};
use crate::{
    i18n::t,
    image_viewer,
    media::{MediaCache, MediaState, SaveState, Variant},
    pdf, pdf_viewer,
    row::file_text::is_pdf,
    sidebar::dispatch,
    store::Store,
};

/// Rows shown at first, and added by each "Load more".
const PAGE: usize = 40;
const ROW_HEIGHT: f32 = 4.;
const DEBOUNCE: Duration = Duration::from_millis(300);

const KINDS: [(AttachmentKind, &str); 5] = [
    (AttachmentKind::Image, "files.kind.image"),
    (AttachmentKind::Video, "files.kind.video"),
    (AttachmentKind::Audio, "files.kind.audio"),
    (AttachmentKind::File, "files.kind.file"),
    (AttachmentKind::Sticker, "files.kind.sticker"),
];

const SORTS: [(AttachmentSort, &str); 4] = [
    (AttachmentSort::NewestFirst, "files.sort.newestFirst"),
    (AttachmentSort::OldestFirst, "files.sort.oldestFirst"),
    (AttachmentSort::Sender, "files.sort.sender"),
    (AttachmentSort::Filename, "files.sort.filename"),
];

/// `kinds` with `kind` switched on or off, in the order of `KINDS`.
pub fn toggled(kinds: &[AttachmentKind], kind: AttachmentKind) -> Vec<AttachmentKind> {
    KINDS
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| (*k == kind) != kinds.contains(k))
        .collect()
}

pub struct FilesPanel {
    store: Entity<Store>,
    /// A room, or a space whose rooms' files are listed together.
    room_id: String,
    is_space: bool,
    media: Entity<MediaCache>,
    query: Entity<InputState>,
    kinds: Vec<AttachmentKind>,
    sort: AttachmentSort,
    shown: usize,
    scroll: UniformListScrollHandle,
    debounce: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl FilesPanel {
    pub fn new(
        store: Entity<Store>,
        room_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Its own cache: pictures live only while this panel does.
        let is_space = super::space_info::space_of(store.read(cx).state(), &room_id).is_some();
        let media = cx.new(|_| MediaCache::new(store.clone()));
        let query = crate::ui::text_input("files.filterPlaceholder", window, cx);
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let observe_media = cx.observe(&media, |_, _, cx| cx.notify());
        let typing = cx.subscribe(&query, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.debounce = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(DEBOUNCE).await;
                    let _ = this.update(cx, |this, cx| this.reopen(cx));
                }));
            }
        });
        let release = cx.on_release(|this, cx| {
            dispatch(&this.store, cx, "close the files", |request_id| {
                CoreCommand::App(AppCommand::CloseFilesView { request_id })
            });
        });
        let this = Self {
            store,
            room_id,
            is_space,
            media,
            query,
            kinds: Vec::new(),
            sort: AttachmentSort::NewestFirst,
            shown: PAGE,
            scroll: UniformListScrollHandle::new(),
            debounce: None,
            _subscriptions: vec![observe, observe_media, typing, release],
        };
        this.reopen(cx);
        this
    }

    fn reopen(&self, cx: &mut Context<Self>) {
        let text = self.query.read(cx).value().trim().to_owned();
        let filter = AttachmentFilter {
            kinds: self.kinds.clone(),
            filename_query: Some(text).filter(|text| !text.is_empty()),
        };
        let scope = if self.is_space {
            FilesViewScope::Space {
                space_id: self.room_id.clone(),
            }
        } else {
            FilesViewScope::Room {
                room_id: self.room_id.clone(),
            }
        };
        let sort = self.sort;
        dispatch(&self.store, cx, "load the files", |request_id| {
            CoreCommand::App(AppCommand::OpenFilesView {
                request_id,
                scope,
                filter,
                sort,
            })
        });
    }

    fn row(&self, item: &AttachmentResult, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        // A missing thumbnail falls back to the original in the cache.
        let has_picture = match item.kind {
            AttachmentKind::Image | AttachmentKind::Sticker => true,
            AttachmentKind::Video => item.thumbnail_mxc.is_some(),
            _ => false,
        };
        let picture = if has_picture {
            match self.media.update(cx, |media, cx| {
                media.get(&item.room_id, &item.event_id, Variant::Thumbnail, cx)
            }) {
                MediaState::Ready(path) => {
                    let images = self.media.update(cx, |media, cx| media.images(cx));
                    img(path)
                        .image_cache(&images)
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .with_fallback(|| div().size_full().into_any_element())
                        .into_any_element()
                }
                MediaState::Loading => Spinner::new().with_size(Size::Small).into_any_element(),
                MediaState::TooLarge | MediaState::Failed => Icon::empty()
                    .path("icons/image-off.svg")
                    .text_color(muted)
                    .into_any_element(),
            }
        } else {
            Icon::empty()
                .path("icons/file-text.svg")
                .text_color(muted)
                .into_any_element()
        };
        let meta = [
            item.sender_label
                .clone()
                .unwrap_or_else(|| item.sender.clone()),
            item.size.map(crate::format::size).unwrap_or_default(),
            crate::format::moment(item.timestamp_ms).to_string(),
            if item.encrypted {
                t("mediaGallery.encrypted").to_string()
            } else {
                String::new()
            },
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
        let save = self.media.read(cx).save_state(&item.event_id);
        let media_for_open = self.media.clone();
        let (store, room, event) = (
            self.store.clone(),
            item.room_id.clone(),
            item.event_id.clone(),
        );
        let pdf = (item.kind == AttachmentKind::File
            && is_pdf(&item.filename, item.mimetype.as_deref())
            && item.size.is_none_or(|size| size <= pdf::MAX_BYTES))
        .then(|| (self.media.clone(), item.filename.clone()));
        let viewed =
            matches!(item.kind, AttachmentKind::Image | AttachmentKind::Sticker).then(|| {
                image_viewer::Picture {
                    event_id: item.event_id.clone(),
                    filename: item.filename.clone(),
                    size: item.size,
                    dimensions: item
                        .width
                        .zip(item.height)
                        .map(|(w, h)| (w.into(), h.into())),
                    encrypted: item.encrypted,
                }
            });
        let (media, save_room, save_event, name, save_is_image, save_timestamp_ms) = (
            self.media.clone(),
            item.room_id.clone(),
            item.event_id.clone(),
            item.filename.clone(),
            matches!(item.kind, AttachmentKind::Image | AttachmentKind::Sticker),
            Some(item.timestamp_ms),
        );
        list_row(
            SharedString::from(format!("file-{}", item.event_id)),
            false,
            cx,
        )
        // The shipped row: 10px 16px, a hairline under it, no rounding.
        .h(rems(ROW_HEIGHT))
        .px_4()
        .py(px(10.))
        .gap(px(10.))
        .rounded_none()
        .border_b_1()
        .border_color(theme.border)
        .on_click(move |_, window, cx| {
            // As in the shipped panel, a file the client can show opens.
            if let Some((media, name)) = &pdf {
                pdf_viewer::open(
                    media.clone(),
                    room.clone(),
                    event.clone(),
                    name.clone(),
                    window,
                    cx,
                );
                return;
            }
            if let Some(viewed) = &viewed {
                image_viewer::open(
                    store.clone(),
                    media_for_open.clone(),
                    room.clone(),
                    viewed.clone(),
                    window,
                    cx,
                );
                return;
            }
            jump(
                &store,
                room.clone(),
                event.clone(),
                EventNavigationSource::Search,
                window,
                cx,
            )
        })
        .child(
            div()
                .size(rems(3.))
                .flex_none()
                .rounded_md()
                .overflow_hidden()
                .bg(theme.muted)
                .flex()
                .items_center()
                .justify_center()
                .child(picture),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .truncate()
                        .child(item.filename.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .truncate()
                        .child(meta.clone())
                        .test_text(meta),
                ),
        )
        .child(
            Button::new(SharedString::from(format!("file-save-{}", item.event_id)))
                .small()
                .ghost()
                .icon(Icon::empty().path("icons/download.svg"))
                .tooltip(match save {
                    Some(SaveState::Saving) => t("action.sending"),
                    Some(SaveState::Saved) => t("settings.propertySaved"),
                    Some(SaveState::TooLarge) => t("timeline.mediaDownloadTooLarge"),
                    _ => t("settings.propertySave"),
                })
                .disabled(matches!(
                    save,
                    Some(SaveState::Saving | SaveState::TooLarge)
                ))
                .selected(save == Some(SaveState::Saved))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    media.update(cx, |media, cx| {
                        media.save_with_meta(
                            &save_room,
                            &save_event,
                            &name,
                            save_is_image,
                            save_timestamp_ms,
                            cx,
                        )
                    })
                }),
        )
        .into_any_element()
    }
}

impl Render for FilesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let mine = |scope: &AttachmentScope| match scope {
            AttachmentScope::Room { room_id } => !self.is_space && *room_id == self.room_id,
            AttachmentScope::Space { space_id, .. } => self.is_space && *space_id == self.room_id,
            _ => false,
        };
        let total = match &state.files_view {
            FilesViewState::Open { scope, items, .. } if mine(scope) => Some(items.len()),
            _ => None,
        };
        let failed =
            matches!(&state.files_view, FilesViewState::Failed { scope, .. } if mine(scope));
        let shown = self.shown.min(total.unwrap_or(0));
        let more = total.unwrap_or(0) > shown;

        let controls = v_flex()
            .p_3()
            .gap_2()
            .child(Input::new(&self.query))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .children(KINDS.iter().map(|(kind, id)| {
                        let kind = *kind;
                        Button::new(SharedString::from(*id))
                            .small()
                            .label(t(id))
                            .selected(self.kinds.contains(&kind))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.kinds = toggled(&this.kinds, kind);
                                this.shown = PAGE;
                                this.reopen(cx);
                            }))
                    })),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .children(SORTS.iter().map(|(sort, id)| {
                        let sort = *sort;
                        Button::new(SharedString::from(*id))
                            .small()
                            .ghost()
                            .label(t(id))
                            .selected(self.sort == sort)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.sort = sort;
                                this.shown = PAGE;
                                this.reopen(cx);
                            }))
                    })),
            );

        v_flex()
            .size_full()
            .min_w_0()
            .child(controls)
            .child(if failed {
                problem(t("files.error"), cx).p_3().into_any_element()
            } else if total.is_none() {
                note(t("files.loading"), cx).into_any_element()
            } else if total == Some(0) {
                note(t("files.empty"), cx).into_any_element()
            } else {
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(
                                uniform_list(
                                    "files-list",
                                    shown,
                                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                        let state = this.store.read(cx).state().clone();
                                        let FilesViewState::Open { items, .. } = &state.files_view
                                        else {
                                            return Vec::new();
                                        };
                                        range
                                            .filter_map(|ix| items.get(ix))
                                            .map(|item| this.row(item, cx))
                                            .collect::<Vec<_>>()
                                    }),
                                )
                                .track_scroll(&self.scroll)
                                .size_full(),
                            )
                            .vertical_scrollbar(&self.scroll),
                    )
                    .when(more, |this| {
                        this.child(
                            div().p_2().child(
                                Button::new("files-more")
                                    .label(t("composer.gifLoadMore"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.shown += PAGE;
                                        cx.notify();
                                    })),
                            ),
                        )
                    })
                    .into_any_element()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn toggling_a_kind_keeps_the_table_order() {
        let on = toggled(&[], AttachmentKind::Audio);
        assert_eq!(on, vec![AttachmentKind::Audio]);
        let two = toggled(&on, AttachmentKind::Image);
        assert_eq!(two, vec![AttachmentKind::Image, AttachmentKind::Audio]);
        assert_eq!(
            toggled(&two, AttachmentKind::Image),
            vec![AttachmentKind::Audio]
        );
    }
}
