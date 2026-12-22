//! GPUI Kit adapter: renders the shared [`compare_core::Engine`] and forwards
//! input as typed commands. No product logic lives here.
extern crate gpui_kit as gpui;

use compare_core::bench::{self, Bench, Phase};
use compare_core::composer::Input as ComposeInput;
use compare_core::dataset::{Body, Message};
use compare_core::engine::{Command, Engine, ROOMS};
use compare_core::pdf::{PdfEngine, synthetic_pdf};
use compare_core::timeline::TimelineEvent;
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::*;
use gpui_kit::*;
use std::collections::HashMap;
use std::sync::Arc;

/// Inner size of the PDF panel viewport.
pub const PDF_VIEWPORT: (f32, f32) = (424.0, 706.0);

pub struct PdfUi {
    pub pdf: PdfEngine,
    pub cache: HashMap<(usize, u32), Arc<RenderImage>>,
    pub scroll: ScrollHandle,
    pub comment: Entity<InputState>,
    pub rasterised: u32,
    pub drag_start: Option<(f32, f32)>,
}

pub struct App {
    pub bench: Option<Bench>,
    pub engine: Engine,
    pub textarea: Entity<TextareaState>,
    /// GPUI's self-measuring list: rows report their own height, and the
    /// reading position is kept as (row, offset in row).
    pub list: ListState,
    pub pdf: Option<PdfUi>,
    images: std::cell::RefCell<HashMap<u64, Arc<RenderImage>>>,
    pub decodes: std::cell::Cell<u32>,
    _subs: Vec<Subscription>,
}

impl App {
    pub fn new(w: f32, h: f32, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let textarea = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 6)
                .submit_on_enter(true)
        });
        let subs = vec![cx.subscribe_in(
            &textarea,
            window,
            |this: &mut Self, ta, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { shift: false, .. } => this.press_enter(ta, window, cx),
                InputEvent::Change => this.mirror_draft(ta, cx),
                _ => {}
            },
        )];
        let engine = Engine::new(w, h);
        let list = ListState::new(
            engine.timeline.items.len(),
            ListAlignment::Bottom,
            px(200.0),
        );
        // Opt-in: measure every row up front (exact scrollbar, costlier).
        let list = if std::env::var_os("UI_COMPARE_MEASURE_ALL").is_some() {
            list.measure_all()
        } else {
            list
        };
        list.set_follow_mode(FollowMode::Tail);
        Self {
            bench: None,
            engine,
            textarea,
            list,
            pdf: None,
            images: Default::default(),
            decodes: Default::default(),
            _subs: subs,
        }
    }

    /// Forgets all measured rows (the whole item set was replaced).
    pub fn reset_list(&mut self) {
        self.list.reset(self.engine.timeline.items.len());
    }

    fn mirror_draft(&mut self, ta: &Entity<TextareaState>, cx: &mut Context<Self>) {
        let room = self.engine.composer.current;
        let text = ta.read(cx).value().to_string();
        self.engine.composer.set_text(room, &text);
    }

    fn press_enter(
        &mut self,
        ta: &Entity<TextareaState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mirror_draft(ta, cx);
        let room = self.engine.composer.current;
        let composing = ta.update(cx, |s, _| s.is_composing());
        if composing {
            // The IME owns this Enter: it confirms the conversion.
            return;
        }
        self.engine.dispatch(Command::Input {
            room,
            input: ComposeInput::Enter { shift: false },
        });
        let text = self.engine.composer.current_draft().text;
        ta.update(cx, |s, cx| s.set_value(text, window, cx));
        cx.notify();
    }

    pub fn mention(&mut self, user: &str, window: &mut Window, cx: &mut Context<Self>) {
        let ta = self.textarea.clone();
        self.mirror_draft(&ta, cx);
        let room = self.engine.composer.current;
        self.engine.dispatch(Command::Input {
            room,
            input: ComposeInput::InsertMention { user: user.into() },
        });
        let text = self.engine.composer.current_draft().text;
        self.textarea
            .update(cx, |s, cx| s.set_value(text, window, cx));
        cx.notify();
    }

    pub fn switch_room(&mut self, r: u32, window: &mut Window, cx: &mut Context<Self>) {
        let ta = self.textarea.clone();
        self.mirror_draft(&ta, cx);
        self.engine.dispatch(Command::SwitchRoom(r));
        let text = self.engine.composer.current_draft().text;
        self.textarea
            .update(cx, |s, cx| s.set_value(text, window, cx));
        cx.notify();
    }

    /// Puts row `ix` at the top of the viewport, `offset` px into it.
    pub fn jump_to(&mut self, ix: usize, offset: f32, cx: &mut Context<Self>) {
        self.list.scroll_to(ListOffset {
            item_ix: ix,
            offset_in_item: px(offset),
        });
        cx.notify();
    }

    /// Pixel scroll; negative moves towards older messages.
    pub fn scroll_by(&mut self, dy: f32, cx: &mut Context<Self>) {
        // At the tail the logical position is "past the last row"; step up by
        // one viewport first so the delta applies to what is on screen.
        if dy < 0.0 && self.list.logical_scroll_top().item_ix >= self.list.item_count() {
            self.list
                .scroll_by(-self.list.viewport_bounds().size.height);
        }
        self.list.scroll_by(px(dy));
        cx.notify();
    }

    pub fn dispatch(&mut self, c: Command, cx: &mut Context<Self>) {
        // Describe the change to the list before the engine consumes the event.
        let mut splice = None;
        let mut changed = None;
        if let Command::Timeline(ev) = &c {
            let items = &self.engine.timeline.items;
            match ev {
                TimelineEvent::Append(_) => splice = Some((items.len(), 1)),
                TimelineEvent::PrependHistory(older) => splice = Some((0, older.len())),
                TimelineEvent::ImageSized { id, .. }
                | TimelineEvent::ReplaceDecrypted { id, .. } => {
                    changed = items.iter().position(|m| m.id == *id)
                }
            }
        }
        let to_bottom = matches!(c, Command::ScrollToBottom);
        self.engine.dispatch(c);
        if let Some((at, n)) = splice {
            self.list.splice(at..at, n);
        }
        if let Some(i) = changed {
            self.list.remeasure_items(i..i + 1);
        }
        if to_bottom {
            self.list.scroll_to_end();
        }
        cx.notify();
    }
}

fn row(m: &Message, tag: &'static str, cx: &App, lcx: &mut Context<App>) -> AnyElement {
    let body: AnyElement = match &m.body {
        Body::Text(s) => div().child(s.clone()).into_any_element(),
        Body::Code { source, .. } => div()
            .font_family("Menlo")
            .child(source.clone())
            .into_any_element(),
        Body::Image { size } => {
            let d = div()
                .w_full()
                .h(px(m.height(cx.engine.timeline.width) - 28.0))
                .bg(rgb(0x334155));
            match size {
                Some((w, h)) => d
                    .child(
                        gpui_kit::img(cx.image(m.id, *w, *h))
                            .h_full()
                            .object_fit(ObjectFit::Contain),
                    )
                    .into_any_element(),
                None => d.child("loading").into_any_element(),
            }
        }
        Body::Attachment {
            name, pdf_pages, ..
        } => {
            let d = div().id(("att", m.id as usize)).child(format!("📎 {name}"));
            if pdf_pages.is_some() {
                d.on_click(cx_listener_open()).into_any_element()
            } else {
                d.into_any_element()
            }
        }
        Body::Encrypted => div().child("🔒 Unable to decrypt").into_any_element(),
    };
    let mut d = div().id((tag, m.id as usize));
    if let (Some(root), "m") = (m.thread_root, tag) {
        d = d.on_click(
            lcx.listener(move |this, _, _w, cx| this.dispatch(Command::OpenThread(root), cx)),
        );
    }
    d.test_support()
        .w_full()
        .px_3()
        .py_1()
        .child(div().text_xs().child(m.sender.clone()))
        .child(body)
        .into_any_element()
}

impl Render for App {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.bench.is_some() {
            self.bench_step(window, cx);
        }
        let rooms = v_flex()
            .w(px(180.0))
            .h_full()
            .p_2()
            .gap_0p5()
            .children((0..ROOMS).map(|r| {
                let sel = r == self.engine.composer.current;
                div()
                    .id(("room", r as usize))
                    .h(px(32.0))
                    .px_2()
                    .rounded_md()
                    .bg(rgb(if sel { 0x1e293b } else { 0x0f172a }))
                    .child(format!("Room {r}"))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.switch_room(r, window, cx)),
                    )
            }));
        let timeline = list(
            self.list.clone(),
            cx.processor(|app: &mut App, i: usize, _w, cx| {
                row(&app.engine.timeline.items[i], "m", app, cx)
            }),
        )
        .size_full();
        let thread_msgs: Vec<Message> =
            self.engine.thread_messages().into_iter().cloned().collect();
        let thread = v_flex()
            .id("thread")
            .w(px(260.0))
            .h_full()
            .p_2()
            .gap_1()
            .overflow_y_scroll()
            .child(if self.engine.thread_root.is_some() {
                "Thread"
            } else {
                "Thread (select a reply)"
            })
            .children(thread_msgs.iter().map(|m| row(m, "t", self, cx)));
        let mentions = h_flex().gap_1().children(
            ["alice", "bob", "山田", "carol"]
                .into_iter()
                .enumerate()
                .map(|(i, u)| {
                    Button::new(("mention", i)).label(format!("@{u}")).on_click(
                        cx.listener(move |this, _, window, cx| this.mention(u, window, cx)),
                    )
                }),
        );
        let mut root = h_flex()
            .size_full()
            .child(rooms)
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .child(
                        div()
                            .id("timeline")
                            .test_support()
                            .flex_1()
                            .min_h_0()
                            .child(timeline),
                    )
                    .child(mentions)
                    .child(Textarea::new(&self.textarea)),
            )
            .child(thread);
        if self.pdf.is_some() {
            root = root.child(self.render_pdf(cx));
        }
        root
    }
}

/// Click handler for PDF attachments; resolved through the list's entity so the
/// closure does not borrow the view.
fn cx_listener_open() -> impl Fn(&ClickEvent, &mut Window, &mut gpui_kit::App) + 'static {
    |_, window, cx| {
        if let Some(root) = window.root::<gpui_kit::component::Root>().flatten() {
            let view = root.read(cx).view().clone();
            if let Ok(app) = view.downcast::<App>() {
                app.update(cx, |a, cx| a.open_pdf(window, cx));
            }
        }
    }
}

impl App {
    /// Decodes (once) the synthetic PNG for a timeline image.
    pub fn image(&self, id: u64, w: u32, h: u32) -> Arc<RenderImage> {
        self.images
            .borrow_mut()
            .entry(id)
            .or_insert_with(|| {
                self.decodes.set(self.decodes.get() + 1);
                let r = compare_core::images::decode(&compare_core::images::synthetic_png(
                    id,
                    w.min(640),
                    h.min(480),
                ))
                .expect("decode");
                let mut data = r.data;
                for px in data.chunks_exact_mut(4) {
                    px.swap(0, 2);
                }
                let buf = image::RgbaImage::from_raw(r.w, r.h, data).expect("buffer");
                Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(
                    buf
                )]))
            })
            .clone()
    }

    pub fn open_pdf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pdf.is_none() {
            self.engine.dispatch(Command::PdfResize {
                w: PDF_VIEWPORT.0,
                h: PDF_VIEWPORT.1,
            });
            let comment = cx.new(|cx| InputState::new(window, cx).placeholder("Comment"));
            self.pdf = Some(PdfUi {
                pdf: PdfEngine::new(synthetic_pdf(12)).expect("synthetic pdf"),
                cache: HashMap::new(),
                scroll: ScrollHandle::new(),
                comment,
                rasterised: 0,
                drag_start: None,
            });
        }
        cx.notify();
    }

    fn page_image(&mut self, page: usize, width: f32) -> Arc<RenderImage> {
        let p = self.pdf.as_mut().unwrap();
        let w = (width * 2.0) as u32;
        if let Some(i) = p.cache.get(&(page, w)) {
            return i.clone();
        }
        p.rasterised += 1;
        let r = p.pdf.render(page, w as f32).expect("page");
        let mut data = r.data;
        for px in data.chunks_exact_mut(4) {
            px.swap(0, 2); // RGBA -> BGRA
        }
        let buf = image::RgbaImage::from_raw(r.w, r.h, data).expect("buffer");
        let img = Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(
            buf
        )]));
        p.cache.insert((page, w), img.clone());
        img
    }

    /// Pointer position (window space) to review content coordinates.
    fn to_content(&self, pos: Point<Pixels>) -> (f32, f32) {
        let p = self.pdf.as_ref().unwrap();
        let b = p.scroll.bounds();
        let o = p.scroll.offset();
        (
            f32::from(pos.x - b.origin.x - o.x),
            f32::from(pos.y - b.origin.y - o.y),
        )
    }

    pub fn pdf_sync_scroll_in(&mut self) {
        if let Some(p) = &self.pdf {
            self.engine.review.scroll_y = -f32::from(p.scroll.offset().y);
        }
    }

    pub fn pdf_sync_scroll_out(&mut self) {
        if let Some(p) = &self.pdf {
            p.scroll
                .set_offset(point(px(0.0), px(-self.engine.review.scroll_y)));
        }
    }

    pub fn pdf_cmd(&mut self, c: Command, cx: &mut Context<Self>) {
        self.pdf_sync_scroll_in();
        self.engine.dispatch(c);
        self.pdf_sync_scroll_out();
        cx.notify();
    }

    fn render_pdf(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let r = self.engine.review.clone();
        let (pw, ph) = (r.page_w(), r.page_h());
        let first = (r.scroll_y / (ph + 12.0)).floor().max(0.0) as usize;
        let last = (((r.scroll_y + r.viewport_h) / (ph + 12.0)).floor() as usize)
            .min(r.pages as usize - 1);
        let pending = self.engine.pending_selection;
        let mut pages = v_flex().w(px(pw)).gap(px(12.0));
        for page in 0..r.pages as usize {
            let mut pg = div()
                .id(("pg", page))
                .test_support()
                .relative()
                .w(px(pw))
                .h(px(ph))
                .bg(rgb(0xffffff));
            if (first..=last).contains(&page) {
                let img = self.page_image(page, pw);
                pg = pg.child(gpui_kit::img(img).w(px(pw)).h(px(ph)));
            }
            for c in r.comments.iter().filter(|c| c.page as usize == page) {
                let hl = r.highlighted == Some(c.id);
                pg = pg.child(
                    div()
                        .id(("c", c.id as usize))
                        .test_support()
                        .absolute()
                        .left(px(c.rect.x * pw))
                        .top(px(c.rect.y * ph))
                        .w(px(c.rect.w * pw))
                        .h(px(c.rect.h * ph))
                        .border(px(if hl { 3.0 } else { 1.5 }))
                        .border_color(rgb(if hl { 0x16a34a } else { 0x2563eb })),
                );
            }
            if let Some((_, sr)) = pending.filter(|(sp, _)| *sp as usize == page) {
                pg = pg.child(
                    div()
                        .absolute()
                        .left(px(sr.x * pw))
                        .top(px(sr.y * ph))
                        .w(px(sr.w * pw))
                        .h(px(sr.h * ph))
                        .border_1()
                        .border_color(rgb(0xf59e0b)),
                );
            }
            pages = pages.child(pg);
        }
        let comment = self.pdf.as_ref().unwrap().comment.clone();
        let scroll = self.pdf.as_ref().unwrap().scroll.clone();
        let viewport = div()
            .id("pdf-vp")
            .test_support()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _w, _cx| {
                    let c = this.to_content(e.position);
                    if let Some(p) = this.pdf.as_mut() {
                        p.drag_start = Some(c);
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, _w, cx| {
                    let end = this.to_content(e.position);
                    let start = this.pdf.as_mut().and_then(|p| p.drag_start.take());
                    if let Some(s) = start {
                        this.pdf_cmd(
                            Command::PdfSelect {
                                x0: s.0,
                                y0: s.1,
                                x1: end.0,
                                y1: end.1,
                            },
                            cx,
                        );
                    }
                }),
            )
            .child(pages);
        let list = v_flex().gap_0p5().children(r.comments.iter().map(|cm| {
            let id = cm.id;
            div()
                .id(("cm", id as usize))
                .test_support()
                .h(px(26.0))
                .px_2()
                .child(format!("p.{} {}", cm.page + 1, cm.text))
                .on_click(
                    cx.listener(move |this, _, _w, cx| this.pdf_cmd(Command::PdfGoto { id }, cx)),
                )
        }));
        v_flex()
            .id("pdf")
            .w(px(440.0))
            .h_full()
            .p_2()
            .gap_1()
            .child(
                h_flex()
                    .gap_1()
                    .child(Button::new("zoom-in").label("+").on_click(cx.listener(
                        |this, _, _w, cx| {
                            let z = this.engine.review.zoom * 1.25;
                            this.pdf_cmd(Command::PdfZoom(z), cx)
                        },
                    )))
                    .child(Button::new("zoom-out").label("−").on_click(cx.listener(
                        |this, _, _w, cx| {
                            let z = this.engine.review.zoom / 1.25;
                            this.pdf_cmd(Command::PdfZoom(z), cx)
                        },
                    )))
                    .child(Button::new("close").label("Close").on_click(cx.listener(
                        |this, _, _w, cx| {
                            this.pdf = None;
                            cx.notify();
                        },
                    ))),
            )
            .child(viewport)
            .child(
                h_flex().gap_1().child(Input::new(&comment).flex_1()).child(
                    Button::new("add-comment")
                        .label("Add")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let ci = this.pdf.as_ref().unwrap().comment.clone();
                            let text = ci.read(cx).value().to_string();
                            this.pdf_cmd(Command::PdfComment { text }, cx);
                            ci.update(cx, |s, cx| s.set_value("", window, cx));
                        })),
                ),
            )
            .child(list)
            .into_any_element()
    }
}

impl App {
    /// Frame-start driver for `--bench`: the same scripted trace as the Rune
    /// adapter (see `compare_core::bench`).
    fn bench_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut b) = self.bench.take() else {
            return;
        };
        let dt = b.tick_frame();
        match b.phase {
            Phase::Boot => {
                b.res.first_frame_ms = b.start.elapsed().as_secs_f64() * 1000.0;
                b.phase = Phase::Settle(0);
            }
            Phase::Settle(n) if n + 1 >= bench::SETTLE_FRAMES => {
                b.res.idle_rss_kb = bench::rss_kb();
                let floor = self.engine.timeline.items.len().saturating_sub(1500) as u64;
                for id in self
                    .engine
                    .timeline
                    .pending_images()
                    .into_iter()
                    .filter(|i| *i >= floor)
                {
                    let ev = compare_core::timeline::Timeline::image_event(
                        compare_core::engine::SEED,
                        id,
                    );
                    self.dispatch(Command::Timeline(ev), cx);
                }
                b.scroll_origin = self.engine.timeline.max_scroll();
                b.phase = Phase::Scroll(0);
            }
            Phase::Settle(n) => b.phase = Phase::Settle(n + 1),
            Phase::Scroll(i) => {
                if let Some(dt) = dt {
                    if i > 0 {
                        // Frame 0 absorbs the one-off bulk image sizing; excluded.
                        b.dts.push(dt.as_secs_f64() * 1000.0);
                    }
                }
                // The list scrolls relatively, so replay the trace as deltas.
                let prev = if i == 0 {
                    b.scroll_origin
                } else {
                    b.scroll_target(i - 1)
                };
                let dy = b.scroll_target(i) - prev;
                self.scroll_by(dy, cx);
                b.phase = if i + 1 >= bench::SCROLL_FRAMES {
                    Phase::PdfOpen
                } else {
                    Phase::Scroll(i + 1)
                };
            }
            Phase::PdfOpen => {
                if b.mark.is_none() {
                    b.finish_scroll();
                    b.mark = Some(std::time::Instant::now());
                    self.open_pdf(window, cx);
                } else {
                    b.res.pdf_first_page_ms = b.since_mark_ms();
                    b.mark = None;
                    b.phase = Phase::Zoom(0);
                }
            }
            Phase::Zoom(k) => {
                if b.mark.is_none() {
                    b.mark = Some(std::time::Instant::now());
                    let z = self.engine.review.zoom * 1.25;
                    self.pdf_cmd(Command::PdfZoom(z), cx);
                } else {
                    b.res.zoom_ms.push(b.since_mark_ms());
                    b.mark = None;
                    b.phase = if k + 1 >= bench::ZOOM_STEPS {
                        Phase::Done
                    } else {
                        Phase::Zoom(k + 1)
                    };
                }
            }
            Phase::Done => {
                bench::emit(&b.res);
                std::process::exit(0);
            }
        }
        self.bench = Some(b);
        window.request_animation_frame();
        cx.notify();
    }
}
