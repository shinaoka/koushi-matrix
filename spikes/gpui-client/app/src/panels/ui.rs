//! Small pieces the panels share.

use gpui_kit::{
    component::{ActiveTheme as _, h_flex, v_flex},
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand, EventNavigationMissingTargetPolicy},
    state::EventNavigationSource,
};

use crate::{sidebar::dispatch, store::Store};

/// The scrolling body of a panel.
pub fn body(id: impl Into<ElementId>) -> Stateful<Div> {
    v_flex()
        .id(id)
        .size_full()
        .min_w_0()
        .overflow_y_scroll()
        .p_3()
        .gap_4()
}

/// A titled group inside a panel.
pub fn section(title: impl Into<SharedString>, cx: &App) -> Div {
    v_flex().gap_2().child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(title.into()),
    )
}

/// A label and a value on one line.
pub fn fact(label: impl Into<SharedString>, value: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .gap_3()
        .items_baseline()
        .text_sm()
        .child(
            div()
                .w(rems(7.))
                .flex_none()
                .text_color(cx.theme().muted_foreground)
                .child(label.into()),
        )
        .child(div().flex_1().min_w_0().child(value.into()))
}

/// Centred quiet text: loading, empty and error states.
pub fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .w_full()
        .p_4()
        .text_sm()
        .text_center()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

pub fn error_note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .w_full()
        .text_sm()
        .text_color(cx.theme().danger)
        .child(text.into())
}


/// Local date and time of a Core timestamp, or nothing when it is out of range.
pub fn format_time(ms: u64) -> String {
    let Some(stamp) = i64::try_from(ms)
        .ok()
        .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
    else {
        return String::new();
    };
    let then = stamp.to_zoned_datetime(jiff::tz::TimeZone::system());
    let now = jiff::ZonedDateTime::now();
    if then.date() == now.date() {
        then.strftime("%H:%M").to_string()
    } else if then.year() == now.year() {
        then.strftime("%b %-d %H:%M").to_string()
    } else {
        then.strftime("%Y-%m-%d %H:%M").to_string()
    }
}

/// Takes the timeline to a message. The panel covers the room on a narrow
/// window, so it closes there once the jump is sent.
pub fn jump(
    store: &Entity<Store>,
    room_id: String,
    event_id: String,
    source: EventNavigationSource,
    window: &Window,
    cx: &mut App,
) {
    dispatch(store, cx, "open the message", |request_id| {
        CoreCommand::App(AppCommand::NavigateToEvent {
            request_id,
            room_id,
            event_id,
            source,
            missing_target_policy: EventNavigationMissingTargetPolicy::LiveFallback,
        })
    });
    if narrow(window) {
        super::close(cx);
    }
}

/// The same threshold the window uses to put the right column over the room.
pub fn narrow(window: &Window) -> bool {
    window.viewport_size().width < px(960.) * (window.rem_size() / px(16.))
}

/// A full-width, clickable row of a list.
pub fn row(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    h_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .px_3()
        .py_2()
        .gap_3()
        .items_center()
        .cursor_pointer()
        .hover(|this| this.bg(cx.theme().accent))
}

/// Bytes as a short size, "1.5 MB".
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit + 1 < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn sizes_are_short() {
        assert_eq!(format_size(12), "12 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(5 * 1024 * 1024), "5.0 MB");
    }

    #[core::prelude::v1::test]
    fn out_of_range_times_are_empty() {
        assert_eq!(format_time(u64::MAX), "");
    }
}
