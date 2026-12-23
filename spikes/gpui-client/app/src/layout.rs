//! What the window remembers between starts: its place and size, whether it
//! was maximised, and the widths of the sidebar and the side panel.
//!
//! The file is this client's own. The Tauri client may share the data folder
//! and keeps its window state elsewhere in it; that file is never touched.

use std::path::{Path, PathBuf};

use gpui_kit::*;
use serde::{Deserialize, Serialize};

const FILE: &str = "gpui-layout.json";

/// Where the file is kept, and what it is to hold: one layout for the window,
/// whichever account's tab changed it. Set once at start.
pub struct Remembered {
    folder: PathBuf,
    layout: Layout,
}
impl Global for Remembered {}

impl Remembered {
    pub fn load(folder: PathBuf) -> Self {
        let layout = load(&folder);
        Self { folder, layout }
    }
}

/// Changes what is remembered; false when nothing is (no folder was set).
pub fn note(cx: &mut App, change: impl FnOnce(&mut Layout)) -> bool {
    if !cx.has_global::<Remembered>() {
        return false;
    }
    change(&mut cx.global_mut::<Remembered>().layout);
    true
}

/// Writes what is remembered. Not being able to loses a size, nothing else.
pub fn write(cx: &App) {
    if let Some(remembered) = cx.try_global::<Remembered>() {
        let _ = save(&remembered.folder, &remembered.layout);
    }
}

/// The window in logical pixels, in the coordinates of the screens.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Geometry {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// `width` and `height` are then the size to go back to.
    pub maximized: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub window: Option<Geometry>,
    pub sidebar: Option<f32>,
    pub right: Option<f32>,
}

fn sound(value: f32) -> bool {
    value.is_finite()
}

impl Geometry {
    fn is_sound(&self) -> bool {
        [self.x, self.y, self.width, self.height]
            .into_iter()
            .all(sound)
            && self.width >= 1.
            && self.height >= 1.
    }

    pub fn of(bounds: WindowBounds) -> Self {
        let (inner, maximized) = match bounds {
            WindowBounds::Windowed(bounds) | WindowBounds::Fullscreen(bounds) => (bounds, false),
            WindowBounds::Maximized(bounds) => (bounds, true),
        };
        Self {
            x: f32::from(inner.origin.x),
            y: f32::from(inner.origin.y),
            width: f32::from(inner.size.width),
            height: f32::from(inner.size.height),
            maximized,
        }
    }

    pub fn bounds(&self) -> WindowBounds {
        let bounds = Bounds::new(
            point(px(self.x), px(self.y)),
            size(px(self.width), px(self.height)),
        );
        if self.maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        }
    }
}

impl Rect {
    fn overlap(&self, other: &Geometry) -> f32 {
        let width = (self.x + self.width).min(other.x + other.width) - self.x.max(other.x);
        let height = (self.y + self.height).min(other.y + other.height) - self.y.max(other.y);
        width.max(0.) * height.max(0.)
    }
}

/// Where the window is to open so that it can be reached: on the screen it
/// mostly lay on, or the first one when that screen is gone, no larger than
/// the screen and no smaller than `min`, wholly inside it.
pub fn fit(saved: Geometry, screens: &[Rect], min: (f32, f32)) -> Geometry {
    let Some(first) = screens.first() else {
        return saved;
    };
    let screen = screens
        .iter()
        .max_by(|a, b| a.overlap(&saved).total_cmp(&b.overlap(&saved)))
        .filter(|screen| screen.overlap(&saved) > 0.)
        .unwrap_or(first);
    let width = saved.width.max(min.0).min(screen.width);
    let height = saved.height.max(min.1).min(screen.height);
    // Rounding can put the far limit a hair before the near one.
    let within = |at: f32, from: f32, room: f32| at.clamp(from, (from + room).max(from));
    Geometry {
        x: within(saved.x, screen.x, screen.width - width),
        y: within(saved.y, screen.y, screen.height - height),
        width,
        height,
        maximized: saved.maximized,
    }
}

/// The screens, the main one first.
pub fn screens(cx: &App) -> Vec<Rect> {
    let rect = |bounds: Bounds<Pixels>| Rect {
        x: f32::from(bounds.origin.x),
        y: f32::from(bounds.origin.y),
        width: f32::from(bounds.size.width),
        height: f32::from(bounds.size.height),
    };
    let primary = cx.primary_display().map(|display| display.id());
    let mut displays = cx.displays();
    displays.sort_by_key(|display| Some(display.id()) != primary);
    displays
        .iter()
        .map(|display| rect(display.visible_bounds()))
        .collect()
}

/// Content that cannot be read is as good as none.
pub fn parse(text: &str) -> Layout {
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str(text) else {
        return Layout::default();
    };
    let width = |key: &str| {
        let value = map.get(key)?.as_f64()? as f32;
        sound(value).then_some(value)
    };
    Layout {
        window: map
            .get("window")
            .and_then(|value| serde_json::from_value::<Geometry>(value.clone()).ok())
            .filter(Geometry::is_sound),
        sidebar: width("sidebar"),
        right: width("right"),
    }
}

fn render(layout: &Layout) -> String {
    let mut map = serde_json::Map::new();
    if let Some(window) = &layout.window {
        map.insert("window".into(), serde_json::json!(window));
    }
    for (key, value) in [("sidebar", layout.sidebar), ("right", layout.right)] {
        if let Some(value) = value {
            map.insert(key.into(), serde_json::json!(value));
        }
    }
    serde_json::Value::Object(map).to_string()
}

pub fn load(folder: &Path) -> Layout {
    std::fs::read_to_string(folder.join(FILE))
        .map(|text| parse(&text))
        .unwrap_or_default()
}

/// Written whole beside the file and moved over it, so that a crash leaves
/// the old one.
pub fn save(folder: &Path, layout: &Layout) -> std::io::Result<()> {
    let part = folder.join(format!("{FILE}.part"));
    std::fs::write(&part, render(layout))?;
    std::fs::rename(part, folder.join(FILE))
}

/// What is remembered now.
pub fn saved(cx: &App) -> Layout {
    cx.try_global::<Remembered>()
        .map(|remembered| remembered.layout.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    const MIN: (f32, f32) = (640., 420.);
    const MAIN: Rect = Rect {
        x: 0.,
        y: 0.,
        width: 1440.,
        height: 900.,
    };
    const SECOND: Rect = Rect {
        x: 1440.,
        y: 0.,
        width: 1920.,
        height: 1080.,
    };

    fn at(x: f32, y: f32, width: f32, height: f32) -> Geometry {
        Geometry {
            x,
            y,
            width,
            height,
            maximized: false,
        }
    }

    #[test]
    fn a_saved_layout_comes_back() {
        let layout = Layout {
            window: Some(Geometry {
                maximized: true,
                ..at(10., 20., 1000., 700.)
            }),
            sidebar: Some(300.),
            right: Some(400.),
        };
        assert_eq!(parse(&render(&layout)), layout);
    }

    #[test]
    fn unreadable_content_is_ignored() {
        for text in ["", "{", "[1]", "null", "\u{0}\u{1}"] {
            assert_eq!(parse(text), Layout::default());
        }
        let layout = parse(r#"{"window":{"x":"a"},"sidebar":"wide","right":350}"#);
        assert_eq!(
            layout,
            Layout {
                right: Some(350.),
                ..Default::default()
            }
        );
        let empty = parse(r#"{"window":{"x":0,"y":0,"width":0,"height":9,"maximized":false}}"#);
        assert_eq!(empty.window, None);
    }

    #[test]
    fn a_window_on_a_screen_stays_there() {
        let saved = at(1500., 100., 1000., 700.);
        assert_eq!(fit(saved, &[MAIN, SECOND], MIN), saved);
    }

    #[test]
    fn a_window_whose_screen_is_gone_moves_to_the_main_one() {
        let fitted = fit(at(1500., 100., 1000., 700.), &[MAIN], MIN);
        assert_eq!(fitted, at(440., 100., 1000., 700.));
        let far = fit(at(-5000., 4000., 1000., 700.), &[MAIN], MIN);
        assert_eq!(far, at(0., 200., 1000., 700.));
    }

    #[test]
    fn a_window_is_neither_larger_than_its_screen_nor_tiny() {
        let big = fit(at(-50., -50., 3000., 2000.), &[MAIN], MIN);
        assert_eq!(big, at(0., 0., 1440., 900.));
        let tiny = fit(at(10., 10., 20., 20.), &[MAIN], MIN);
        assert_eq!((tiny.width, tiny.height), MIN);
    }

    #[gpui_kit::test]
    fn the_tabs_share_one_layout(cx: &mut TestAppContext) {
        let folder = std::env::temp_dir().join(format!("koushi-layout-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        cx.update(|cx| {
            assert!(!note(cx, |_| {}));
            cx.set_global(Remembered::load(folder.clone()));
            // One tab widens the sidebar, another sees the window move.
            assert!(note(cx, |layout| layout.sidebar = Some(300.)));
            note(cx, |layout| layout.window = Some(at(1., 2., 800., 600.)));
            write(cx);
        });
        let read = load(&folder);
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(read.sidebar, Some(300.));
        assert_eq!(read.window, Some(at(1., 2., 800., 600.)));
    }

    #[test]
    fn a_window_as_wide_as_a_screen_at_a_fraction_fits() {
        let screen = Rect {
            x: 1920. / 1.25,
            y: 0.,
            width: 2560. / 1.5,
            height: 1440. / 1.5,
        };
        let fitted = fit(at(screen.x, 0., 3000., 2000.), &[screen], MIN);
        assert_eq!((fitted.x, fitted.width), (screen.x, screen.width));
    }

    #[test]
    fn without_screens_nothing_is_changed() {
        let saved = at(5., 5., 800., 600.);
        assert_eq!(fit(saved, &[], MIN), saved);
    }
}
