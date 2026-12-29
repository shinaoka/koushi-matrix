//! Row sizes by display density, from `.desktop[data-density]` in the shipped
//! stylesheet.

use gpui_kit::*;
use koushi_gpui_bridge::state::DisplayDensity;

use crate::store::Store;

/// Where a message places its pin badge, reactions and read receipts so
/// that nothing moves when they come and go.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusPlacement {
    /// Inline on the message's header line: keeps compact vertical spacing
    /// without reserving an extra row beneath every message.
    InlineHeader,
    /// Reserved strip beneath the message body.
    ReservedStrip,
}

#[derive(Clone, Copy)]
pub(crate) struct Metrics {
    pub compact: bool,
    pub avatar: f32,
    /// Text of a message; the stylesheet enlarges it by 5% when comfortable.
    pub body: f32,
    /// Block padding of a message.
    pub pad_top: f32,
    pub pad_bottom: f32,
    /// Where every message keeps room for its pin badge, reactions and readers
    /// so its height stays stable when they come and go.
    pub status: StatusPlacement,
    /// Block padding of a notice line.
    pub notice_pad_y: f32,
}

impl Metrics {
    pub fn of(density: DisplayDensity) -> Self {
        match density {
            DisplayDensity::Compact => Self {
                compact: true,
                avatar: 28.,
                body: 16.,
                pad_top: 6.,
                pad_bottom: 6.,
                status: StatusPlacement::InlineHeader,
                notice_pad_y: 2.,
            },
            DisplayDensity::Default => Self {
                compact: false,
                avatar: 32.,
                body: 16.,
                pad_top: 4.,
                pad_bottom: 1.,
                status: StatusPlacement::ReservedStrip,
                notice_pad_y: 4.,
            },
            DisplayDensity::Comfortable => Self {
                compact: false,
                avatar: 36.,
                body: 16.8,
                pad_top: 4.,
                pad_bottom: 1.,
                status: StatusPlacement::ReservedStrip,
                notice_pad_y: 8.,
            },
        }
    }

    pub fn current(store: &Entity<Store>, cx: &App) -> Self {
        Self::of(store.read(cx).state().settings.values.appearance.density)
    }

    /// The width of the avatar column.
    pub fn column(&self) -> f32 {
        self.avatar + 4.
    }

    pub fn line_height(&self) -> f32 {
        (self.body * 1.48).round()
    }
}
