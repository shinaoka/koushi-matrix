use crate::composer::{Composer, Draft, Input, RoomId, Sent};
use crate::dataset;
use crate::pdf_review::{PageRect, Review, ViewRect};
use crate::timeline::{Anchor, Timeline, TimelineEvent};
use serde::{Deserialize, Serialize};

pub const SEED: u64 = 2566;
pub const ROOMS: u32 = 40;
pub const MESSAGES: u64 = 10_000;

/// Typed commands: the only way an adapter changes product state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Command {
    Scroll {
        y: f32,
    },
    ScrollToBottom,
    Resize {
        w: f32,
        h: f32,
    },
    Timeline(TimelineEvent),
    SwitchRoom(RoomId),
    /// Input addressed to the room it was started in (delayed delivery).
    Input {
        room: RoomId,
        input: Input,
    },
    PdfZoom(f32),
    PdfResize {
        w: f32,
        h: f32,
    },
    PdfSelect {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
    },
    PdfComment {
        text: String,
    },
    PdfGoto {
        id: u32,
    },
    PdfReopen,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub anchor: Option<Anchor>,
    pub visible: Vec<u64>,
    pub follow_bottom: bool,
    pub room: RoomId,
    pub draft: Draft,
    pub sent: Vec<Sent>,
    pub pdf_highlight: Option<ViewRect>,
}

pub struct Engine {
    pub timeline: Timeline,
    pub composer: Composer,
    pub review: Review,
    pub pending_selection: Option<(u32, PageRect)>,
    pub last_goto: Option<ViewRect>,
    pub max_drift: f32,
}

impl Engine {
    pub fn new(width: f32, height: f32) -> Self {
        let mut tl = Timeline::new(dataset::messages(SEED, 0, MESSAGES), width, height);
        tl.scroll_to_bottom();
        Self {
            timeline: tl,
            composer: Composer::new(0),
            review: Review::new(12, 640.0, 800.0),
            pending_selection: None,
            last_goto: None,
            max_drift: 0.0,
        }
    }

    pub fn dispatch(&mut self, c: Command) {
        match c {
            Command::Scroll { y } => self.timeline.scroll_to(y),
            Command::ScrollToBottom => self.timeline.scroll_to_bottom(),
            Command::Resize { w, h } => self.timeline.resize(w, h),
            Command::Timeline(e) => {
                let d = self.timeline.apply(e);
                self.max_drift = self.max_drift.max(d);
            }
            Command::SwitchRoom(r) => self.composer.switch_room(r),
            Command::Input { room, input } => self.composer.input_for(room, input),
            Command::PdfZoom(z) => self.review.set_zoom(z),
            Command::PdfResize { w, h } => self.review.resize(w, h),
            Command::PdfSelect { x0, y0, x1, y1 } => {
                self.pending_selection = self.review.select(x0, y0, x1, y1)
            }
            Command::PdfComment { text } => {
                if let Some((p, r)) = self.pending_selection.take() {
                    self.review.add_comment(p, r, &text);
                }
            }
            Command::PdfGoto { id } => self.last_goto = self.review.goto_comment(id),
            Command::PdfReopen => self.review = self.review.reopen(),
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            anchor: self.timeline.anchor(),
            visible: self.timeline.visible_ids(),
            follow_bottom: self.timeline.follow_bottom,
            room: self.composer.current,
            draft: self.composer.current_draft(),
            sent: self.composer.sent.clone(),
            pdf_highlight: self.last_goto,
        }
    }
}
