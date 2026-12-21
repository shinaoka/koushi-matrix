//! GPUI Kit adapter: renders the shared [`compare_core::Engine`] and forwards
//! input as typed commands. No product logic lives here.
extern crate gpui_kit as gpui;

use compare_core::composer::Input;
use compare_core::dataset::{Body, Message};
use compare_core::engine::{Command, Engine, ROOMS};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::*;
use gpui_kit::*;
use gpui_kit::TestSupportExt as _;
use std::rc::Rc;

pub struct App {
    pub engine: Engine,
    pub textarea: Entity<TextareaState>,
    pub scroll: VirtualListScrollHandle,
    pub sizes: Rc<Vec<gpui_kit::Size<Pixels>>>,
    pub pdf_open: bool,
    _subs: Vec<Subscription>,
}

impl App {
    pub fn new(w: f32, h: f32, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let textarea = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 6).submit_on_enter(true));
        let subs = vec![cx.subscribe_in(&textarea, window, |this: &mut Self, ta, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { shift: false, .. } => this.press_enter(ta, window, cx),
            InputEvent::Change => this.mirror_draft(ta, cx),
            _ => {}
        })];
        let engine = Engine::new(w, h);
        let mut me = Self { engine, textarea, scroll: VirtualListScrollHandle::new(), sizes: Rc::new(vec![]), pdf_open: false, _subs: subs };
        me.rebuild_sizes();
        me
    }

    pub fn rebuild_sizes(&mut self) {
        let w = self.engine.timeline.width;
        self.sizes = Rc::new(
            self.engine.timeline.items.iter().map(|m| gpui_kit::size(px(w), px(m.height(w)))).collect(),
        );
    }

    fn mirror_draft(&mut self, ta: &Entity<TextareaState>, cx: &mut Context<Self>) {
        let room = self.engine.composer.current;
        let text = ta.read(cx).value().to_string();
        self.engine.composer.set_text(room, &text);
    }

    fn press_enter(&mut self, ta: &Entity<TextareaState>, window: &mut Window, cx: &mut Context<Self>) {
        self.mirror_draft(ta, cx);
        let room = self.engine.composer.current;
        let composing = ta.update(cx, |s, _| s.is_composing());
        if composing {
            // The IME owns this Enter: it confirms the conversion.
            return;
        }
        self.engine.dispatch(Command::Input { room, input: Input::Enter { shift: false } });
        let text = self.engine.composer.current_draft().text;
        ta.update(cx, |s, cx| s.set_value(text, window, cx));
        cx.notify();
    }

    pub fn switch_room(&mut self, r: u32, window: &mut Window, cx: &mut Context<Self>) {
        let ta = self.textarea.clone();
        self.mirror_draft(&ta, cx);
        self.engine.dispatch(Command::SwitchRoom(r));
        let text = self.engine.composer.current_draft().text;
        self.textarea.update(cx, |s, cx| s.set_value(text, window, cx));
        cx.notify();
    }

    /// The virtual list does not keep a reading anchor, so the adapter reads the
    /// handle's offset into the shared timeline before an update and writes the
    /// anchor-corrected offset back afterwards.
    pub fn sync_scroll_in(&mut self) {
        let y = -f32::from(self.scroll.offset().y);
        let tl = &mut self.engine.timeline;
        if (tl.scroll_top - y).abs() > 0.5 {
            tl.scroll_to(y);
        }
    }

    pub fn sync_scroll_out(&mut self) {
        let y = self.engine.timeline.scroll_top;
        self.scroll.set_offset(point(px(0.0), px(-y)));
    }

    /// User scroll: the handle is the source of truth, mirrored into the engine.
    pub fn scroll_to(&mut self, y: f32, cx: &mut Context<Self>) {
        self.engine.dispatch(Command::Scroll { y });
        self.sync_scroll_out();
        cx.notify();
    }

    pub fn dispatch(&mut self, c: Command, cx: &mut Context<Self>) {
        let rebuild = matches!(c, Command::Timeline(_) | Command::Resize { .. });
        if rebuild {
            self.sync_scroll_in();
        }
        self.engine.dispatch(c);
        if rebuild {
            self.rebuild_sizes();
            self.sync_scroll_out();
        }
        cx.notify();
    }
}

fn row(m: &Message, cx: &App) -> AnyElement {
    let body: AnyElement = match &m.body {
        Body::Text(s) => div().child(s.clone()).into_any_element(),
        Body::Code { source, .. } => div().font_family("Menlo").child(source.clone()).into_any_element(),
        Body::Image { .. } => div().w_full().h(px(m.height(cx.engine.timeline.width) - 28.0)).bg(rgb(0x334155)).child("image").into_any_element(),
        Body::Attachment { name, .. } => div().child(format!("📎 {name}")).into_any_element(),
        Body::Encrypted => div().child("🔒 Unable to decrypt").into_any_element(),
    };
    div().id(("m", m.id as usize)).test_support().w_full().h(px(m.height(cx.engine.timeline.width))).px_3().py_1()
        .child(div().text_xs().child(m.sender.clone()))
        .child(body)
        .into_any_element()
}

impl Render for App {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let rooms = v_flex().w(px(180.0)).h_full().p_2().gap_0p5().children((0..ROOMS).map(|r| {
            let sel = r == self.engine.composer.current;
            div().id(("room", r as usize)).h(px(32.0)).px_2().rounded_md().bg(rgb(if sel { 0x1e293b } else { 0x0f172a }))
                .child(format!("Room {r}"))
                .on_click(cx.listener(move |this, _, window, cx| this.switch_room(r, window, cx)))
        }));
        let list = v_virtual_list(this, "timeline", self.sizes.clone(), |app, range, _w, cx| {
            range.map(|i| row(&app.engine.timeline.items[i], app)).collect::<Vec<_>>()
        })
        .track_scroll(&self.scroll);
        h_flex().size_full().child(rooms)
            .child(v_flex().flex_1().h_full().child(div().id("timeline").test_support().flex_1().min_h_0().child(list)).child(Textarea::new(&self.textarea)))
            .child(v_flex().w(px(260.0)).h_full().p_2().child("Thread"))
    }
}
