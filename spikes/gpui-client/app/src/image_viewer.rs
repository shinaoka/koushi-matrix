//! A full-size picture in a dialog; Escape or a click outside closes it.

use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _, WindowExt as _, button::Button, h_flex, spinner::Spinner,
        v_flex,
    },
    *,
};

use crate::i18n::t;
use crate::media::{ImageStore, MediaCache, MediaState, Variant};

struct Viewer {
    media: Entity<MediaCache>,
    room_id: String,
    event_id: String,
    name: String,
    dimensions: Option<(u64, u64)>,
    /// Holds only this picture, so closing the viewer frees it.
    images: Entity<ImageStore>,
    _subscription: Subscription,
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let (max_w, max_h) = (
            (viewport.width.as_f32() * 0.8).min(1400.),
            (viewport.height.as_f32() * 0.7).min(1000.),
        );
        let (room_id, event_id) = (self.room_id.clone(), self.event_id.clone());
        let state = self.media.update(cx, |cache, cx| {
            cache.get(&room_id, &event_id, Variant::Original, cx)
        });
        let (w, h) = self
            .dimensions
            .map_or((max_w, max_h), |(w, h)| (w as f32, h as f32));
        let scale = (max_w / w).min(max_h / h).min(1.);
        let (w, h) = (w * scale, h * scale);
        let muted = cx.theme().muted_foreground;
        let stage = div()
            .w(px(w))
            .h(px(h))
            .flex()
            .items_center()
            .justify_center();
        let stage = match state {
            MediaState::Loading => stage.child(Spinner::new()),
            MediaState::Failed => {
                let (media, id) = (self.media.clone(), self.event_id.clone());
                stage
                    .flex_col()
                    .gap_2()
                    .text_color(muted)
                    .child(t("timeline.mediaDownloadFailed"))
                    .child(
                        Button::new("viewer-retry")
                            .outline()
                            .small()
                            .label(t("timeline.mediaDownloadRetry"))
                            .on_click(move |_, _, cx| media.update(cx, |m, cx| m.retry(&id, cx))),
                    )
            }
            MediaState::Ready(path) => stage.child(
                img(path)
                    .image_cache(&self.images)
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            ),
        };
        let (media, room_id, event_id, name) = (
            self.media.clone(),
            self.room_id.clone(),
            self.event_id.clone(),
            self.name.clone(),
        );
        let save = self.media.read(cx).save_state(&self.event_id);
        v_flex().gap_3().items_center().child(stage).child(
            h_flex()
                .gap_3()
                .items_center()
                .child(div().text_sm().text_color(muted).child(self.name.clone()))
                .child(
                    Button::new("viewer-save")
                        .small()
                        .outline()
                        .label(match save {
                            Some(crate::media::SaveState::Saving) => {
                                t("timeline.mediaDownloadPending")
                            }
                            Some(crate::media::SaveState::Saved) => t("settings.propertySaved"),
                            _ => t("settings.propertySave"),
                        })
                        .on_click(move |_, _, cx| {
                            media.update(cx, |m, cx| m.save(&room_id, &event_id, &name, cx))
                        }),
                ),
        )
    }
}

pub fn open(
    media: Entity<MediaCache>,
    room_id: String,
    event_id: String,
    name: String,
    dimensions: Option<(u64, u64)>,
    window: &mut Window,
    cx: &mut App,
) {
    let viewer = cx.new(|cx| Viewer {
        images: ImageStore::new(1, cx),
        _subscription: cx.observe(&media, |_, _, cx| cx.notify()),
        media,
        room_id,
        event_id,
        name,
        dimensions,
    });
    let width = (window.viewport_size().width.as_f32() * 0.85).min(1480.);
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .w(px(width))
            .centered()
            .overlay_closable(true)
            .keyboard(true)
            .child(viewer.clone())
    });
}
