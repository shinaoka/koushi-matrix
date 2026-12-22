use serde::{Deserialize, Serialize};

/// Rectangle in page-relative units: (0,0) top-left, (1,1) bottom-right of the
/// unscaled page. Independent of zoom, window size and PDF engine.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PageRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub id: u32,
    pub page: u32,
    pub rect: PageRect,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Vertical page strip layout: pages share width, are `aspect` tall, with a gap.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Review {
    pub pages: u32,
    pub aspect: f32,
    pub zoom: f32,
    pub viewport_w: f32,
    pub viewport_h: f32,
    pub scroll_y: f32,
    pub comments: Vec<Comment>,
    pub highlighted: Option<u32>,
    next_id: u32,
}

const GAP: f32 = 12.0;

impl Review {
    pub fn new(pages: u32, viewport_w: f32, viewport_h: f32) -> Self {
        Self {
            pages,
            aspect: 1.414,
            zoom: 1.0,
            viewport_w,
            viewport_h,
            scroll_y: 0.0,
            comments: vec![],
            highlighted: None,
            next_id: 1,
        }
    }
    pub fn page_w(&self) -> f32 {
        (self.viewport_w - 32.0).max(64.0) * self.zoom
    }
    pub fn page_h(&self) -> f32 {
        self.page_w() * self.aspect
    }
    pub fn page_top(&self, page: u32) -> f32 {
        page as f32 * (self.page_h() + GAP)
    }
    pub fn set_zoom(&mut self, zoom: f32) {
        // Keep the viewport-centre content point fixed across zoom.
        let c = (self.scroll_y + self.viewport_h / 2.0) / (self.page_h() + GAP);
        self.zoom = zoom.clamp(0.25, 8.0);
        self.scroll_y = (c * (self.page_h() + GAP) - self.viewport_h / 2.0).max(0.0);
    }
    pub fn resize(&mut self, w: f32, h: f32) {
        let c = (self.scroll_y + self.viewport_h / 2.0) / (self.page_h() + GAP);
        self.viewport_w = w;
        self.viewport_h = h;
        self.scroll_y = (c * (self.page_h() + GAP) - h / 2.0).max(0.0);
    }

    /// Converts a drag in content coordinates (x from page left edge, y from
    /// strip top) into a page-relative rect. `None` if it spans pages.
    pub fn select(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> Option<(u32, PageRect)> {
        let (ph, pw) = (self.page_h(), self.page_w());
        let page = (y0.min(y1) / (ph + GAP)).floor() as u32;
        let page_end = (y0.max(y1) / (ph + GAP)).floor() as u32;
        if page != page_end || page >= self.pages {
            return None;
        }
        let top = self.page_top(page);
        let r = PageRect {
            x: (x0.min(x1) / pw).clamp(0.0, 1.0),
            y: ((y0.min(y1) - top) / ph).clamp(0.0, 1.0),
            w: ((x0 - x1).abs() / pw).min(1.0),
            h: ((y0 - y1).abs() / ph).min(1.0),
        };
        Some((page, r))
    }
    pub fn add_comment(&mut self, page: u32, rect: PageRect, text: &str) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.comments.push(Comment {
            id,
            page,
            rect,
            text: text.into(),
        });
        id
    }
    pub fn view_rect(&self, c: &Comment) -> ViewRect {
        let (pw, ph) = (self.page_w(), self.page_h());
        ViewRect {
            x: c.rect.x * pw,
            y: self.page_top(c.page) + c.rect.y * ph - self.scroll_y,
            w: c.rect.w * pw,
            h: c.rect.h * ph,
        }
    }
    /// Scrolls so the comment's region is vertically centred and highlighted.
    pub fn goto_comment(&mut self, id: u32) -> Option<ViewRect> {
        let c = self.comments.iter().find(|c| c.id == id)?.clone();
        let mid = self.page_top(c.page) + (c.rect.y + c.rect.h / 2.0) * self.page_h();
        self.scroll_y = (mid - self.viewport_h / 2.0).max(0.0);
        self.highlighted = Some(id);
        Some(self.view_rect(&c))
    }
    /// In-session reopen: serialise and restore review state.
    pub fn reopen(&self) -> Self {
        let json = serde_json::to_string(self).expect("serialise");
        serde_json::from_str(&json).expect("deserialise")
    }
}
