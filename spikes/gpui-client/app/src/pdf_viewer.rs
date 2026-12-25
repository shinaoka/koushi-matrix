//! A whole PDF in a dialog: one page at a time, with page and zoom controls,
//! as in the shipped client (`MediaPdfViewerDialog.tsx`).

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        scroll::ScrollableElement as _,
        spinner::Spinner,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::{
    i18n::{t, tf},
    media::{MediaCache, MediaFailure, MediaState, Variant},
    pdf::{Document, Page, PdfFailure},
};

const STEPS: [f32; 7] = [0.5, 0.75, 1., 1.25, 1.5, 2., 3.];
/// A step this close to the current scale is the same zoom, not the next one.
const SAME: f32 = 0.01;
const WIDTH: f32 = 900.;
/// The dialog's own padding, and the space around a page.
const PADDING: f32 = 16.;

#[derive(Clone, Copy, PartialEq)]
enum Zoom {
    Fit,
    Step(f32),
}

enum Load {
    Loading,
    Ready(Document),
    Failed(PdfFailure),
}

/// The page and the width in pixels a picture is drawn for.
type Wanted = (usize, u32);

pub struct PdfViewer {
    media: Entity<MediaCache>,
    room_id: String,
    event_id: String,
    load: Load,
    opening: bool,
    page: usize,
    zoom: Zoom,
    drawn: Option<(Wanted, Result<Page, PdfFailure>)>,
    drawing: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _subscription: Subscription,
}

fn dialog_width(window: &Window) -> f32 {
    (window.viewport_size().width.as_f32() - 32.).min(WIDTH)
}

impl PdfViewer {
    pub fn new(
        media: Entity<MediaCache>,
        room_id: String,
        event_id: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::unread(media, room_id, event_id, cx);
        this.open(cx);
        this
    }

    fn unread(
        media: Entity<MediaCache>,
        room_id: String,
        event_id: String,
        cx: &mut Context<Self>,
    ) -> Self {
        // Not kept with the viewer: a page's picture goes with it.
        cx.on_release(|this, cx| {
            if let Some((_, Ok(page))) = this.drawn.take() {
                cx.drop_image(page.image, None);
            }
        })
        .detach();
        Self {
            _subscription: cx.observe(&media, |this, _, cx| this.open(cx)),
            media,
            room_id,
            event_id,
            load: Load::Loading,
            opening: false,
            page: 0,
            zoom: Zoom::Fit,
            drawn: None,
            drawing: false,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
        }
    }

    /// A viewer for a file that is read already.
    pub fn showing(document: Document, media: Entity<MediaCache>, cx: &mut Context<Self>) -> Self {
        let mut this = Self::unread(media, String::new(), String::new(), cx);
        this.load = Load::Ready(document);
        this
    }

    /// Reads the file once it is fetched.
    fn open(&mut self, cx: &mut Context<Self>) {
        if self.opening || !matches!(self.load, Load::Loading) {
            return;
        }
        let (room_id, event_id) = (self.room_id.clone(), self.event_id.clone());
        let state = self.media.update(cx, |cache, cx| {
            cache.get(&room_id, &event_id, Variant::Original, cx)
        });
        match state {
            MediaState::Loading => {}
            MediaState::Failed(MediaFailure::TooLarge) => {
                self.load = Load::Failed(PdfFailure::TooLarge);
                cx.notify();
            }
            MediaState::Failed(MediaFailure::Other) => {
                self.load = Load::Failed(PdfFailure::Unreadable);
                cx.notify();
            }
            MediaState::Ready(path) => {
                self.opening = true;
                let document = cx.background_spawn(async move { Document::open(&path) });
                cx.spawn(async move |this, cx| {
                    let document = document.await;
                    let _ = this.update(cx, |this, cx| {
                        this.opening = false;
                        this.load = document.map_or_else(Load::Failed, Load::Ready);
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    /// Shows a page, counted from 0; one past either end stays at the end.
    pub fn show(&mut self, page: usize, cx: &mut Context<Self>) {
        let Load::Ready(document) = &self.load else {
            return;
        };
        let page = page.min(document.pages.len() - 1);
        if page != self.page {
            self.page = page;
            self.scroll.set_offset(Point::default());
            cx.notify();
        }
    }

    pub fn page(&self) -> usize {
        self.page
    }

    /// The page on screen, once it is drawn.
    pub fn shown(&self) -> Option<(usize, bool)> {
        self.drawn
            .as_ref()
            .map(|((page, _), result)| (*page, result.is_ok()))
    }

    /// Draws `wanted`, one at a time: a page passed over meanwhile is skipped.
    fn draw(&mut self, wanted: Wanted, cx: &mut Context<Self>) {
        let Load::Ready(document) = &self.load else {
            return;
        };
        if self.drawing || self.drawn.as_ref().is_some_and(|(have, _)| *have == wanted) {
            return;
        }
        self.drawing = true;
        let document = document.clone();
        let drawn = cx.background_spawn(async move { document.draw(wanted.0, wanted.1 as f32) });
        cx.spawn(async move |this, cx| {
            let drawn = drawn.await;
            let left = this.update(cx, |this, cx| {
                this.drawing = false;
                if let Some((_, Ok(old))) = this.drawn.replace((wanted, drawn.clone())) {
                    cx.drop_image(old.image, None);
                }
                cx.notify();
            });
            // The viewer closed: the picture was never on screen.
            drop(left);
        })
        .detach();
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        // An arrow pages unless it can still scroll the page that way.
        let (x, max) = (-self.scroll.offset().x, self.scroll.max_offset().x);
        match event.keystroke.key.as_str() {
            "left" if x <= px(1.) => self.show(self.page.saturating_sub(1), cx),
            "right" if x >= max - px(1.) => self.show(self.page + 1, cx),
            "left" => self.scroll_sideways(px(60.), cx),
            "right" => self.scroll_sideways(px(-60.), cx),
            "pageup" => self.show(self.page.saturating_sub(1), cx),
            "pagedown" => self.show(self.page + 1, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn zoom_to(&mut self, step: Option<f32>, cx: &mut Context<Self>) {
        if let Some(step) = step {
            self.zoom = Zoom::Step(step);
            cx.notify();
        }
    }

    fn scroll_sideways(&mut self, by: Pixels, cx: &mut Context<Self>) {
        let (offset, max) = (self.scroll.offset(), self.scroll.max_offset().x);
        let x = (offset.x + by).min(px(0.)).max(-max);
        self.scroll.set_offset(point(x, offset.y));
        cx.notify();
    }
}

impl Focusable for PdfViewer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PdfViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let area = dialog_width(window) - 2. * PADDING;
        let height = (window.viewport_size().height.as_f32() - 200.).max(160.);
        let fit = area - 2. * PADDING;
        let note = |text: SharedString| div().text_sm().text_color(muted).child(text);
        let size = match &self.load {
            Load::Ready(document) => document.pages.get(self.page).copied(),
            _ => None,
        };
        let count = match &self.load {
            Load::Ready(document) => document.pages.len(),
            _ => 0,
        };
        let scale = size.map(|(w, _)| match self.zoom {
            Zoom::Fit => fit / w,
            Zoom::Step(scale) => scale,
        });
        if let (Some((w, _)), Some(scale)) = (size, scale) {
            let pixels = (w * scale * window.scale_factor()).round().max(1.) as u32;
            self.draw((self.page, pixels), cx);
        }
        // Until the new size is drawn the old picture of the same page stands in.
        let picture = self
            .drawn
            .as_ref()
            .filter(|((page, _), _)| *page == self.page)
            .map(|(_, picture)| picture.clone());

        let button = |id: &'static str, icon: &'static str, label: &'static str| {
            Button::new(id)
                .ghost()
                .small()
                .icon(Icon::empty().path(icon))
                .tooltip(t(label))
        };
        let smaller = scale.and_then(|s| STEPS.into_iter().rev().find(|step| *step < s - SAME));
        let larger = scale.and_then(|s| STEPS.into_iter().find(|step| *step > s + SAME));
        let toolbar = h_flex()
            .gap_1()
            .items_center()
            .text_sm()
            .child(
                button(
                    "pdf-previous",
                    "icons/chevron-left.svg",
                    "timeline.pdfViewerPrevious",
                )
                .disabled(self.page == 0)
                .on_click(cx.listener(|this, _, _, cx| this.show(this.page.saturating_sub(1), cx))),
            )
            .when(count > 0, |this| {
                this.child(tf(
                    "timeline.pdfViewerPage",
                    &[
                        ("page", &(self.page + 1).to_string()),
                        ("count", &count.to_string()),
                    ],
                ))
            })
            .child(
                button(
                    "pdf-next",
                    "icons/chevron-right.svg",
                    "timeline.pdfViewerNext",
                )
                .disabled(self.page + 1 >= count)
                .on_click(cx.listener(|this, _, _, cx| this.show(this.page + 1, cx))),
            )
            .child(div().flex_1())
            .child(
                button(
                    "pdf-zoom-out",
                    "icons/zoom-out.svg",
                    "timeline.pdfViewerZoomOut",
                )
                .disabled(smaller.is_none())
                .on_click(cx.listener(move |this, _, _, cx| this.zoom_to(smaller, cx))),
            )
            .child(
                div()
                    .min_w(px(44.))
                    .text_center()
                    .children(scale.map(|s| format!("{}%", (s * 100.).round()))),
            )
            .child(
                button(
                    "pdf-zoom-in",
                    "icons/zoom-in.svg",
                    "timeline.pdfViewerZoomIn",
                )
                .disabled(larger.is_none())
                .on_click(cx.listener(move |this, _, _, cx| this.zoom_to(larger, cx))),
            )
            .child(
                button(
                    "pdf-fit",
                    "icons/move-horizontal.svg",
                    "timeline.pdfViewerFitWidth",
                )
                .disabled(size.is_none())
                .selected(self.zoom == Zoom::Fit)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.zoom = Zoom::Fit;
                    cx.notify();
                })),
            );

        let content = match (&self.load, size.zip(scale)) {
            (Load::Failed(PdfFailure::TooLarge), _) => note(t("timeline.mediaPdfTooLarge")),
            (Load::Failed(PdfFailure::Unreadable), _) => {
                let (media, id) = (self.media.clone(), self.event_id.clone());
                v_flex()
                    .gap_2()
                    .items_start()
                    .child(note(t("timeline.mediaPdfPreviewFailed")))
                    .child(
                        Button::new("pdf-retry")
                            .outline()
                            .small()
                            .label(t("timeline.mediaDownloadRetry"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.load = Load::Loading;
                                media.update(cx, |media, cx| media.retry(&id, cx));
                                this.open(cx);
                                cx.notify();
                            })),
                    )
            }
            (Load::Ready(_), Some(((w, h), scale))) => {
                let sheet = div().w(px(w * scale)).h(px(h * scale)).flex_none();
                match picture {
                    Some(Ok(page)) => v_flex()
                        .gap_2()
                        .when(page.partial, |this| {
                            this.child(note(t("timeline.pdfContentPartial")))
                        })
                        .child(
                            sheet
                                .debug_selector(|| "pdf-page".to_owned())
                                .child(img(page.image).size_full()),
                        ),
                    Some(Err(_)) => note(t("timeline.mediaPdfPreviewFailed")),
                    None => sheet
                        .bg(white())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Spinner::new()),
                }
            }
            _ => h_flex()
                .gap_2()
                .child(Spinner::new().small())
                .child(note(t("timeline.pdfViewerLoading"))),
        };
        v_flex()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .gap_2()
            .child(toolbar)
            .child(
                div()
                    .relative()
                    .w(px(area))
                    .h(px(height))
                    .rounded_md()
                    .bg(cx.theme().muted)
                    .child(
                        div()
                            .id("pdf-body")
                            .size_full()
                            .overflow_scroll()
                            .track_scroll(&self.scroll)
                            .child(
                                // As wide as the page and its margins, so that
                                // both can be scrolled to.
                                div()
                                    .flex()
                                    .flex_none()
                                    .min_w_full()
                                    .w(px(scale.zip(size).map_or(0., |(s, (w, _))| s * w)
                                        + 2. * PADDING))
                                    .p(px(PADDING))
                                    .justify_center()
                                    .child(content),
                            ),
                    )
                    .vertical_scrollbar(&self.scroll)
                    .horizontal_scrollbar(&self.scroll),
            )
    }
}

pub fn open(
    media: Entity<MediaCache>,
    room_id: String,
    event_id: String,
    filename: String,
    window: &mut Window,
    cx: &mut App,
) {
    let viewer = cx.new(|cx| PdfViewer::new(media, room_id, event_id, cx));
    let focus = viewer.focus_handle(cx);
    window.open_dialog(cx, move |dialog, window, _| {
        dialog
            .w(px(dialog_width(window)))
            .title(div().pr_6().truncate().child(filename.clone()))
            .overlay_closable(true)
            .keyboard(true)
            .child(viewer.clone())
    });
    window.focus(&focus, cx);
}
