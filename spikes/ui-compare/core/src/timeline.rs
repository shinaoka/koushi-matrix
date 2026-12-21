use crate::dataset::{self, Body, Message};
use serde::{Deserialize, Serialize};

/// Visible message id plus pixel offset of the viewport top inside it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Anchor {
    pub id: u64,
    pub offset: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum TimelineEvent {
    Append(Message),
    PrependHistory(Vec<Message>),
    ImageSized { id: u64, w: u32, h: u32 },
    ReplaceDecrypted { id: u64, text: String },
}

#[derive(Clone, Debug)]
pub struct Timeline {
    pub items: Vec<Message>,
    pub width: f32,
    pub viewport_h: f32,
    pub scroll_top: f32,
    /// Bottom-follow: stays true only while the user is at the bottom.
    pub follow_bottom: bool,
}

impl Timeline {
    pub fn new(items: Vec<Message>, width: f32, viewport_h: f32) -> Self {
        let mut t = Self {
            items,
            width,
            viewport_h,
            scroll_top: 0.0,
            follow_bottom: true,
        };
        t.scroll_to_bottom();
        t
    }

    pub fn total_height(&self) -> f32 {
        self.items.iter().map(|m| m.height(self.width)).sum()
    }
    pub fn max_scroll(&self) -> f32 {
        (self.total_height() - self.viewport_h).max(0.0)
    }
    pub fn scroll_to_bottom(&mut self) {
        self.scroll_top = self.max_scroll();
        self.follow_bottom = true;
    }
    /// User-driven scroll. Leaving the bottom disables follow.
    pub fn scroll_to(&mut self, y: f32) {
        self.scroll_top = y.clamp(0.0, self.max_scroll());
        self.follow_bottom = self.max_scroll() - self.scroll_top < 1.0;
    }
    pub fn resize(&mut self, width: f32, viewport_h: f32) {
        let a = self.anchor();
        self.width = width;
        self.viewport_h = viewport_h;
        self.restore(a);
    }

    pub fn top_of(&self, id: u64) -> Option<f32> {
        let mut y = 0.0;
        for m in &self.items {
            if m.id == id {
                return Some(y);
            }
            y += m.height(self.width);
        }
        None
    }

    pub fn anchor(&self) -> Option<Anchor> {
        let mut y = 0.0;
        for m in &self.items {
            let h = m.height(self.width);
            if y + h > self.scroll_top {
                return Some(Anchor {
                    id: m.id,
                    offset: self.scroll_top - y,
                });
            }
            y += h;
        }
        None
    }

    fn restore(&mut self, a: Option<Anchor>) {
        if self.follow_bottom {
            self.scroll_top = self.max_scroll();
        } else if let Some(a) = a
            && let Some(top) = self.top_of(a.id)
        {
            self.scroll_top = (top + a.offset).clamp(0.0, self.max_scroll());
        }
    }

    /// Ids of messages intersecting the viewport.
    pub fn visible_ids(&self) -> Vec<u64> {
        let (mut y, mut out) = (0.0, vec![]);
        for m in &self.items {
            let h = m.height(self.width);
            if y + h > self.scroll_top && y < self.scroll_top + self.viewport_h {
                out.push(m.id);
            }
            y += h;
        }
        out
    }

    /// Applies an event while preserving the reading anchor. Returns the
    /// anchor drift in pixels (0.0 when the anchor message is unchanged).
    pub fn apply(&mut self, ev: TimelineEvent) -> f32 {
        let before = self.anchor();
        match ev {
            TimelineEvent::Append(m) => self.items.push(m),
            TimelineEvent::PrependHistory(mut older) => {
                older.extend(std::mem::take(&mut self.items));
                self.items = older;
            }
            TimelineEvent::ImageSized { id, w, h } => {
                if let Some(m) = self.items.iter_mut().find(|m| m.id == id) {
                    m.body = Body::Image { size: Some((w, h)) };
                }
            }
            TimelineEvent::ReplaceDecrypted { id, text } => {
                if let Some(m) = self.items.iter_mut().find(|m| m.id == id) {
                    m.body = Body::Text(text);
                }
            }
        }
        self.restore(before);
        match (before, self.anchor()) {
            (Some(b), Some(a)) if !self.follow_bottom => {
                // Same message id and offset means zero drift.
                if a.id == b.id {
                    (a.offset - b.offset).abs()
                } else {
                    f32::INFINITY
                }
            }
            _ => 0.0,
        }
    }

    pub fn pending_images(&self) -> Vec<u64> {
        self.items
            .iter()
            .filter(|m| matches!(m.body, Body::Image { size: None }))
            .map(|m| m.id)
            .collect()
    }

    pub fn image_event(seed: u64, id: u64) -> TimelineEvent {
        let (w, h) = dataset::image_size(seed, id);
        TimelineEvent::ImageSized { id, w, h }
    }
}
