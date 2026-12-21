//! Windowed benchmark plan and statistics shared by both adapters, so the
//! input trace and the reduction are identical.

use serde::Serialize;
use std::time::{Duration, Instant};

pub const SETTLE_FRAMES: u32 = 60;
pub const SCROLL_FRAMES: u32 = 900;
pub const SCROLL_STEP_PX: f32 = 36.0;
pub const ZOOM_STEPS: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Boot,
    Settle(u32),
    Scroll(u32),
    PdfOpen,
    Zoom(u32),
    Done,
}

#[derive(Default, Serialize, Clone, Debug)]
pub struct Results {
    pub framework: String,
    pub first_frame_ms: f64,
    pub idle_rss_kb: u64,
    pub frame_p50_ms: f64,
    pub frame_p95_ms: f64,
    pub frame_max_ms: f64,
    pub frames: usize,
    pub pdf_first_page_ms: f64,
    pub zoom_ms: Vec<f64>,
}

pub struct Bench {
    pub phase: Phase,
    pub start: Instant,
    pub last_frame: Option<Instant>,
    pub dts: Vec<f64>,
    pub mark: Option<Instant>,
    pub res: Results,
    pub scroll_origin: f32,
    /// Adapter-side count of frames already stepped (drawn-frame gating).
    pub last_seen: u64,
}

impl Bench {
    pub fn new(framework: &str, start: Instant) -> Self {
        Self {
            phase: Phase::Boot,
            start,
            last_frame: None,
            dts: vec![],
            mark: None,
            res: Results {
                framework: framework.into(),
                ..Default::default()
            },
            scroll_origin: 0.0,
            last_seen: 0,
        }
    }

    /// Scroll target for scroll-trace frame `i`: a back-and-forth sweep through
    /// history starting at `scroll_origin`.
    pub fn scroll_target(&self, i: u32) -> f32 {
        let leg = SCROLL_FRAMES / 2;
        let k = if i < leg { i } else { SCROLL_FRAMES - i };
        (self.scroll_origin - k as f32 * SCROLL_STEP_PX).max(0.0)
    }

    pub fn since_mark_ms(&self) -> f64 {
        self.mark
            .map_or(0.0, |m| m.elapsed().as_secs_f64() * 1000.0)
    }

    pub fn tick_frame(&mut self) -> Option<Duration> {
        let now = Instant::now();
        let dt = self.last_frame.map(|l| now - l);
        self.last_frame = Some(now);
        dt
    }

    pub fn finish_scroll(&mut self) {
        let mut v = std::mem::take(&mut self.dts);
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let q = |p: f64| {
            v.get(((v.len() as f64 - 1.0) * p) as usize)
                .copied()
                .unwrap_or(0.0)
        };
        self.res.frames = v.len();
        self.res.frame_p50_ms = q(0.5);
        self.res.frame_p95_ms = q(0.95);
        self.res.frame_max_ms = v.last().copied().unwrap_or(0.0);
    }
}

/// Resident set size of this process in KiB (macOS/Linux via `ps`).
pub fn rss_kb() -> u64 {
    std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

pub fn emit(res: &Results) {
    println!("{}", serde_json::to_string(res).unwrap());
}
