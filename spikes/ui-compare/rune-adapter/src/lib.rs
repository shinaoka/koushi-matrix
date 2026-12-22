//! Rune adapter: renders the shared [`compare_core::Engine`] and forwards
//! input as typed commands. No product logic lives here.

use compare_core::bench::{self, Bench, Phase};
use compare_core::composer::Input;
use compare_core::dataset::{Body, Message};
use compare_core::engine::{Command, Engine};
use compare_core::pdf::{PdfEngine, synthetic_pdf};
use rune::Pixels;
use rune::tok::{self, type_};
use rune::{Cx, El, GrowthSpec, ScrollSpec, TextEdit, Tx, col, el, row, text, text_input};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;

pub struct PdfUi {
    pub pdf: PdfEngine,
    pub cache: RefCell<HashMap<(usize, u32), Pixels>>,
    pub comment: TextEdit,
    pub rasterised: std::cell::Cell<u32>,
}

pub struct State {
    /// Row keys, rebuilt only when the timeline changes: Rune calls `key` for
    /// every row on each commit, so allocating per call is O(n) per frame.
    pub keys: Vec<String>,
    /// Bumped by the bench driver so every poll produces a visible change and
    /// therefore a drawn frame (the GPUI adapter calls `notify()` per frame).
    pub tick: u64,
    pub bench: Option<Bench>,
    pub pdf: Option<PdfUi>,
    pub engine: Engine,
    /// Rune's editable buffer for the current room; the draft of record is
    /// `engine.composer`, this is the widget-side mirror.
    pub edit: TextEdit,
    pub pdf_open: bool,
}

impl State {
    pub fn new(w: f32, h: f32) -> Self {
        let engine = Engine::new(w, h);
        let keys = engine
            .timeline
            .items
            .iter()
            .map(|m| format!("m{}", m.id))
            .collect();
        Self {
            keys,
            tick: 0,
            bench: None,
            pdf: None,
            engine,
            edit: TextEdit::new(""),
            pdf_open: false,
        }
    }
}

impl State {
    /// All product mutations go through here so the key cache stays in step.
    pub fn dispatch(&mut self, c: Command) {
        let relayout = matches!(c, Command::Timeline(_));
        self.engine.dispatch(c);
        if relayout {
            self.keys = self
                .engine
                .timeline
                .items
                .iter()
                .map(|m| format!("m{}", m.id))
                .collect();
        }
    }
}

thread_local! {
    static IMAGES: RefCell<HashMap<u64, Pixels>> = RefCell::new(HashMap::new());
}
/// Number of PNG decodes performed (a row is decoded once, when first mounted
/// after its size event).
pub static DECODES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn image_pixels(id: u64, w: u32, h: u32) -> Pixels {
    IMAGES.with(|c| {
        c.borrow_mut()
            .entry(id)
            .or_insert_with(|| {
                DECODES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let r = compare_core::images::decode(&compare_core::images::synthetic_png(
                    id,
                    w.min(640),
                    h.min(480),
                ))
                .expect("decode");
                Pixels::from_rgba(r.w, r.h, r.data)
            })
            .clone()
    })
}

pub const TIMELINE: &str = "timeline";

fn key(s: &State, i: usize) -> Cow<'_, str> {
    Cow::Borrowed(s.keys[i].as_str())
}

fn message_row(m: &Message, t: &tok::Theme, prefix: &str) -> El {
    let head = text(m.sender.clone())
        .font(type_::LABEL)
        .color(t.text_secondary);
    let body = match &m.body {
        Body::Text(s) => text(s.clone())
            .font(type_::BODY)
            .color(t.text)
            .w_full()
            .wrap(),
        Body::Code { source, .. } => text(source.clone())
            .font(type_::BODY)
            .color(t.text)
            .w_full()
            .padding(6.0)
            .fill(t.control_track),
        Body::Image { size } => {
            let h = m.height(900.0) - 28.0;
            let base = el().w_full().h(h).fill(t.control_track);
            match size {
                Some((w, ih)) => {
                    base.pixels_fit(&image_pixels(m.id, *w, *ih), rune::SurfaceFit::Fit)
                }
                None => base.child(text("loading").font(type_::LABEL).color(t.text_secondary)),
            }
        }
        Body::Attachment { name, .. } => text(format!("📎 {name}")).font(type_::BODY).color(t.text),
        Body::Encrypted => text("🔒 Unable to decrypt")
            .font(type_::BODY)
            .color(t.text_secondary),
    };
    let r = col().w_full().px(12.0).py(4.0).child(head).child(body);
    let r = r.key(format!("{prefix}{}", m.id));
    if matches!(
        &m.body,
        Body::Attachment {
            pdf_pages: Some(_),
            ..
        }
    ) {
        r.role("button").on_press(|s: &mut State| open_pdf(s))
    } else if let (Some(root), "m") = (m.thread_root, prefix) {
        r.role("button")
            .on_press(move |s: &mut State| s.dispatch(Command::OpenThread(root)))
    } else {
        r
    }
}

fn enter(s: &mut State, _tx: &mut Tx) {
    // Rune reports Enter only after the IME has declined it; a confirming
    // Return during composition is consumed by TextEdit and never reaches here.
    let room = s.engine.composer.current;
    s.engine.dispatch(Command::Input {
        room,
        input: Input::Insert(String::new()),
    });
    sync_draft_from_edit(s);
    s.engine.dispatch(Command::Input {
        room,
        input: Input::Enter { shift: false },
    });
    s.edit = TextEdit::new(s.engine.composer.current_draft().text);
}

pub fn sync_draft_from_edit(s: &mut State) {
    let room = s.engine.composer.current;
    let want = s.edit.text.clone();
    let have = s.engine.composer.current_draft().text;
    if want != have {
        s.engine.composer.set_text(room, &want);
    }
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = tok::theme(cx.system_dark());
    let rooms = (0..compare_core::engine::ROOMS).fold(col().w_full().gap(2.0), |c, r| {
        let sel = r == s.engine.composer.current;
        c.child(
            row()
                .key(format!("room{r}"))
                .w_full()
                .h(32.0)
                .px(10.0)
                .center_y()
                .radius(6.0)
                .fill(if sel { t.control_track } else { t.bg })
                .child(text(format!("Room {r}")).font(type_::BODY).color(t.text))
                .on_press(move |s: &mut State| switch_room(s, r)),
        )
    });
    let timeline = col()
        .key("rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            s.engine.timeline.items.len(),
            s.engine
                .timeline
                .items
                .first()
                .map_or(48.0, |m| m.height(s.engine.timeline.width)),
            |s: &State, i| key(s, i),
            |s: &State, i| message_row(&s.engine.timeline.items[i], &tok::theme(true), "m"),
        );
    let feed = col()
        .key(TIMELINE)
        .w_full()
        .grow(1.0)
        .shrink()
        .scroll(ScrollSpec { stick_bottom: true })
        .scroll_anchor()
        .child(timeline);
    let composer = text_input(&s.edit, type_::BODY)
        .key("composer")
        .label("Message")
        .placeholder("Message", t.text_secondary)
        .color(t.text)
        .grow(1.0)
        .h(56.0)
        .padding(12.0)
        .radius(12.0)
        .fill(t.card)
        .on_edit(|s: &mut State| &mut s.edit)
        .on_submit(enter);
    let mut thread = col()
        .key("thread")
        .w(260.0)
        .h_full()
        .padding(8.0)
        .gap(4.0)
        .scroll(ScrollSpec::default())
        .child(
            text(if s.engine.thread_root.is_some() {
                "Thread"
            } else {
                "Thread (select a reply)"
            })
            .font(type_::TITLE)
            .color(t.text),
        )
        .child(
            text(if s.bench.is_some() {
                format!("bench {}", s.tick)
            } else {
                String::new()
            })
            .font(type_::LABEL)
            .color(t.text_secondary),
        );
    for m in s.engine.thread_messages() {
        thread = thread.child(message_row(m, &t, "t"));
    }
    let mentions =
        ["alice", "bob", "山田", "carol"]
            .into_iter()
            .fold(row().w_full().gap(4.0), |r, u| {
                r.child(
                    row()
                        .key(format!("mention-{u}"))
                        .h(24.0)
                        .px(8.0)
                        .center()
                        .radius(6.0)
                        .fill(t.control_track)
                        .child(text(format!("@{u}")).font(type_::LABEL).color(t.text))
                        .on_press(move |s: &mut State| mention(s, u)),
                )
            });
    let mut main = row()
        .w_full()
        .h_full()
        .fill(t.bg)
        .child(
            col()
                .w(180.0)
                .h_full()
                .padding(8.0)
                .scroll(ScrollSpec::default())
                .child(rooms),
        )
        .child(
            col()
                .grow(1.0)
                .shrink()
                .h_full()
                .child(feed)
                .child(mentions)
                .child(row().w_full().h(56.0).child(composer)),
        )
        .child(thread);
    if let Some(p) = &s.pdf {
        main = main.child(pdf_panel(s, p, &t));
    }
    main
}

pub fn mention(s: &mut State, user: &str) {
    sync_draft_from_edit(s);
    let room = s.engine.composer.current;
    s.engine.dispatch(Command::Input {
        room,
        input: Input::InsertMention { user: user.into() },
    });
    s.edit = TextEdit::new(s.engine.composer.current_draft().text);
}

pub fn switch_room(s: &mut State, r: u32) {
    sync_draft_from_edit(s);
    s.engine.dispatch(Command::SwitchRoom(r));
    s.edit = TextEdit::new(s.engine.composer.current_draft().text);
}

/// Inner size of the PDF panel's viewport (440 wide minus padding).
pub const PDF_VIEWPORT: (f32, f32) = (424.0, 706.0);

pub fn open_pdf(s: &mut State) {
    s.pdf_open = true;
    if s.pdf.is_none() {
        s.engine.dispatch(Command::PdfResize {
            w: PDF_VIEWPORT.0,
            h: PDF_VIEWPORT.1,
        });
        s.pdf = Some(PdfUi {
            pdf: PdfEngine::new(synthetic_pdf(12)).expect("synthetic pdf"),
            cache: RefCell::new(HashMap::new()),
            comment: TextEdit::new(""),
            rasterised: std::cell::Cell::new(0),
        });
    }
}

fn page_pixels(p: &PdfUi, page: usize, width: f32) -> Pixels {
    let w = (width * 2.0) as u32; // 2x backing store
    let mut c = p.cache.borrow_mut();
    c.entry((page, w))
        .or_insert_with(|| {
            p.rasterised.set(p.rasterised.get() + 1);
            let r = p.pdf.render(page, w as f32).expect("page");
            Pixels::from_rgba(r.w, r.h, r.data)
        })
        .clone()
}

fn pdf_panel(s: &State, p: &PdfUi, t: &tok::Theme) -> El {
    let r = &s.engine.review;
    let (pw, ph) = (r.page_w(), r.page_h());
    let first = (r.scroll_y / (ph + 12.0)).floor().max(0.0) as usize;
    let last =
        (((r.scroll_y + r.viewport_h) / (ph + 12.0)).floor() as usize).min(r.pages as usize - 1);
    let mut pages = col().w(pw).gap(12.0).py(0.0);
    for page in 0..r.pages as usize {
        let mut pg = el().key(format!("pg{page}")).w(pw).h(ph).fill(t.card);
        if (first..=last).contains(&page) {
            pg = pg.pixels_fit(&page_pixels(p, page, pw), rune::SurfaceFit::Fill);
        }
        for c in r.comments.iter().filter(|c| c.page as usize == page) {
            let hl = r.highlighted == Some(c.id);
            pg = pg.child(
                el().key(format!("c{}", c.id))
                    .absolute(c.rect.x * pw, c.rect.y * ph)
                    .size(c.rect.w * pw, c.rect.h * ph)
                    .outline(
                        if hl { 3.0 } else { 1.5 },
                        0.0,
                        if hl {
                            tok::accent(4, true)
                        } else {
                            tok::accent(0, true)
                        },
                    ),
            );
        }
        if let Some((sp, sr)) = s
            .engine
            .pending_selection
            .filter(|(sp, _)| *sp as usize == page)
        {
            let _ = sp;
            pg = pg.child(
                el().key("sel")
                    .absolute(sr.x * pw, sr.y * ph)
                    .size(sr.w * pw, sr.h * ph)
                    .outline(1.5, 0.0, tok::accent(2, true)),
            );
        }
        let top = page as f32 * (ph + 12.0);
        pg = pg.on_drag(move |s: &mut State, d: &mut rune::Drag, _tx: &mut Tx| {
            if d.phase == rune::Phase::Up {
                s.engine.dispatch(Command::PdfSelect {
                    x0: d.start_x,
                    y0: top + d.start_y,
                    x1: d.x,
                    y1: top + d.y,
                });
            }
        });
        pages = pages.child(pg);
    }
    let viewport = col()
        .key("pdf-vp")
        .w_full()
        .grow(1.0)
        .shrink()
        .scroll(ScrollSpec::default())
        .on_scroll_offset_state(|s: &mut State, pos: rune::ScrollPos, tx: &mut Tx| {
            tx.live_only();
            s.engine.review.scroll_y = pos.offset[1];
            s.engine.review.viewport_w = pos.viewport[0];
            s.engine.review.viewport_h = pos.viewport[1];
        })
        .child(pages);
    let btn = |key: &'static str, label: &'static str, f: fn(&mut State, &mut Tx)| {
        row()
            .key(key)
            .h(28.0)
            .px(10.0)
            .center()
            .radius(6.0)
            .fill(t.control_track)
            .child(text(label).font(type_::LABEL).color(t.text))
            .role("button")
            .label(label)
            .focusable(true)
            .on_press(move |s: &mut State, tx: &mut Tx| f(s, tx))
    };
    let list = r.comments.iter().fold(col().w_full().gap(2.0), |c, cm| {
        let id = cm.id;
        c.child(
            row()
                .key(format!("cm{id}"))
                .w_full()
                .h(26.0)
                .px(6.0)
                .center_y()
                .child(
                    text(format!("p.{} {}", cm.page + 1, cm.text))
                        .font(type_::LABEL)
                        .color(t.text),
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.engine.dispatch(Command::PdfGoto { id });
                    tx.scroll_to("pdf-vp", 0.0, s.engine.review.scroll_y);
                }),
        )
    });
    col()
        .key("pdf")
        .w(440.0)
        .h_full()
        .padding(8.0)
        .gap(6.0)
        .child(
            row()
                .gap(6.0)
                .child(btn("zoom-in", "+", |s, tx| {
                    let z = s.engine.review.zoom * 1.25;
                    s.engine.dispatch(Command::PdfZoom(z));
                    tx.scroll_to("pdf-vp", 0.0, s.engine.review.scroll_y)
                }))
                .child(btn("zoom-out", "−", |s, tx| {
                    let z = s.engine.review.zoom / 1.25;
                    s.engine.dispatch(Command::PdfZoom(z));
                    tx.scroll_to("pdf-vp", 0.0, s.engine.review.scroll_y)
                }))
                .child(btn("close", "Close", |s, _| s.pdf_open = false)),
        )
        .child(viewport)
        .child(
            row()
                .gap(6.0)
                .child(
                    text_input(&p.comment, type_::BODY)
                        .key("comment")
                        .label("Comment")
                        .grow(1.0)
                        .h(32.0)
                        .padding(6.0)
                        .radius(6.0)
                        .fill(t.card)
                        .on_edit(|s: &mut State| &mut s.pdf.as_mut().unwrap().comment),
                )
                .child(btn("add-comment", "Add", |s, _| {
                    let txt = s
                        .pdf
                        .as_ref()
                        .map(|p| p.comment.text.clone())
                        .unwrap_or_default();
                    s.engine.dispatch(Command::PdfComment { text: txt });
                    if let Some(p) = s.pdf.as_mut() {
                        p.comment = TextEdit::new("");
                    }
                })),
        )
        .child(list)
}

/// Wall-clock time of the most recent drawn frame and a running count, written
/// by `on_frame_drawn` so frame intervals are measured between *drawn* frames,
/// not between `poll` rounds (which can run several times per frame).
pub static DRAWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static LAST_DRAW: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

pub fn on_frame_drawn(_rt: &rune::Runtime<State>) {
    *LAST_DRAW.lock().unwrap() = Some(std::time::Instant::now());
    DRAWN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// Frame-start driver for `--bench`: a fixed scripted trace, identical to the
/// GPUI adapter's (see `compare_core::bench`).
pub fn poll(s: &mut State, _now: f64, tx: &mut Tx) -> bool {
    let Some(mut b) = s.bench.take() else {
        return false;
    };
    let drawn = DRAWN.load(std::sync::atomic::Ordering::SeqCst);
    if drawn == b.last_seen {
        // No new frame since the last step: wait for the next one.
        s.tick += 1;
        s.bench = Some(b);
        tx.request_poll();
        return true;
    }
    b.last_seen = drawn;
    let dt = LAST_DRAW
        .lock()
        .unwrap()
        .map(|now| {
            let d = b.last_frame.map(|l| now - l);
            b.last_frame = Some(now);
            d
        })
        .flatten();
    let mut changed = false;
    match b.phase {
        Phase::Boot => {
            b.res.first_frame_ms = b.start.elapsed().as_secs_f64() * 1000.0;
            b.phase = Phase::Settle(0);
        }
        Phase::Settle(n) if n + 1 >= bench::SETTLE_FRAMES => {
            b.res.idle_rss_kb = bench::rss_kb();
            // Delayed image sizing for every image, so the scroll trace decodes
            // and uploads real pixels as rows mount.
            let floor = s.engine.timeline.items.len().saturating_sub(1500) as u64;
            for id in s
                .engine
                .timeline
                .pending_images()
                .into_iter()
                .filter(|i| *i >= floor)
            {
                let ev =
                    compare_core::timeline::Timeline::image_event(compare_core::engine::SEED, id);
                s.engine.dispatch(Command::Timeline(ev));
            }
            b.scroll_origin = s.engine.timeline.max_scroll();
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
            tx.scroll_to(TIMELINE, 0.0, b.scroll_target(i));
            b.phase = if i + 1 >= bench::SCROLL_FRAMES {
                Phase::PdfOpen
            } else {
                Phase::Scroll(i + 1)
            };
            changed = true;
        }
        Phase::PdfOpen => {
            if b.mark.is_none() {
                b.finish_scroll();
                b.mark = Some(std::time::Instant::now());
                open_pdf(s);
                changed = true;
            } else {
                b.res.pdf_first_page_ms = b.since_mark_ms();
                b.mark = None;
                b.phase = Phase::Zoom(0);
            }
        }
        Phase::Zoom(k) => {
            if b.mark.is_none() {
                b.mark = Some(std::time::Instant::now());
                let z = s.engine.review.zoom * 1.25;
                s.engine.dispatch(Command::PdfZoom(z));
                changed = true;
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
    s.tick += 1;
    s.bench = Some(b);
    tx.request_poll();
    let _ = changed;
    true
}
