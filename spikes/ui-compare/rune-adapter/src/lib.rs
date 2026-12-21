//! Rune adapter: renders the shared [`compare_core::Engine`] and forwards
//! input as typed commands. No product logic lives here.

use compare_core::composer::Input;
use compare_core::dataset::{Body, Message};
use compare_core::engine::{Command, Engine};
use rune::tok::{self, type_};
use rune::{Cx, El, GrowthSpec, ScrollSpec, TextEdit, Tx, col, el, row, text, text_input};
use std::borrow::Cow;

pub struct State {
    pub engine: Engine,
    /// Rune's editable buffer for the current room; the draft of record is
    /// `engine.composer`, this is the widget-side mirror.
    pub edit: TextEdit,
    pub pdf_open: bool,
}

impl State {
    pub fn new(w: f32, h: f32) -> Self {
        Self { engine: Engine::new(w, h), edit: TextEdit::new(""), pdf_open: false }
    }
}

pub const TIMELINE: &str = "timeline";

fn key(s: &State, i: usize) -> Cow<'_, str> {
    Cow::Owned(format!("m{}", s.engine.timeline.items[i].id))
}

fn message_row(m: &Message, t: &tok::Theme) -> El {
    let head = text(m.sender.clone()).font(type_::LABEL).color(t.text_secondary);
    let body = match &m.body {
        Body::Text(s) => text(s.clone()).font(type_::BODY).color(t.text).w_full(),
        Body::Code { source, .. } => {
            text(source.clone()).font(type_::BODY).color(t.text).w_full().padding(6.0).fill(t.control_track)
        }
        Body::Image { size } => {
            // Fixed-size surface standing in for a decoded image.
            let h = m.height(900.0) - 28.0;
            let _ = size;
            el().w_full().h(h).fill(t.control_track).child(text("image").font(type_::LABEL).color(t.text_secondary))
        }
        Body::Attachment { name, .. } => text(format!("📎 {name}")).font(type_::BODY).color(t.text),
        Body::Encrypted => text("🔒 Unable to decrypt").font(type_::BODY).color(t.text_secondary),
    };
    let r = col().w_full().px(12.0).py(4.0).child(head).child(body);
    if matches!(&m.body, Body::Attachment { pdf_pages: Some(_), .. }) {
        r.key(format!("m{}", m.id)).role("button").on_press(|s: &mut State| s.pdf_open = true)
    } else {
        r.key(format!("m{}", m.id))
    }
}

fn enter(s: &mut State, _tx: &mut Tx) {
    // Rune reports Enter only after the IME has declined it; a confirming
    // Return during composition is consumed by TextEdit and never reaches here.
    let room = s.engine.composer.current;
    s.engine.dispatch(Command::Input { room, input: Input::Insert(String::new()) });
    sync_draft_from_edit(s);
    s.engine.dispatch(Command::Input { room, input: Input::Enter { shift: false } });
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
            row().key(format!("room{r}")).w_full().h(32.0).px(10.0).center_y().radius(6.0)
                .fill(if sel { t.control_track } else { t.bg })
                .child(text(format!("Room {r}")).font(type_::BODY).color(t.text))
                .on_press(move |s: &mut State| switch_room(s, r)),
        )
    });
    let timeline = col().key("rows").w_full().growth(GrowthSpec::default()).virtual_rows(
        s.engine.timeline.items.len(),
        s.engine.timeline.items.first().map_or(48.0, |m| m.height(s.engine.timeline.width)),
        |s: &State, i| key(s, i),
        |s: &State, i| message_row(&s.engine.timeline.items[i], &tok::theme(true)),
    );
    let feed = col().key(TIMELINE).w_full().grow(1.0).shrink().scroll(ScrollSpec { stick_bottom: true }).scroll_anchor().child(timeline);
    let composer = text_input(&s.edit, type_::BODY).key("composer").label("Message")
        .placeholder("Message", t.text_secondary).color(t.text).grow(1.0).min_h(48.0).padding(12.0).radius(12.0).fill(t.card)
        .on_edit(|s: &mut State| &mut s.edit).on_submit(enter);
    let thread = col().key("thread").w(260.0).h_full().padding(8.0).child(text("Thread").font(type_::TITLE).color(t.text));
    let mut main = row().w_full().h_full().fill(t.bg)
        .child(col().w(180.0).h_full().padding(8.0).scroll(ScrollSpec::default()).child(rooms))
        .child(col().grow(1.0).h_full().child(feed).child(composer))
        .child(thread);
    if s.pdf_open {
        main = main.child(col().key("pdf").w(420.0).h_full().padding(8.0).child(text("PDF review").font(type_::TITLE).color(t.text)));
    }
    main
}

pub fn switch_room(s: &mut State, r: u32) {
    sync_draft_from_edit(s);
    s.engine.dispatch(Command::SwitchRoom(r));
    s.edit = TextEdit::new(s.engine.composer.current_draft().text);
}
