//! Small pieces the panels share.

use gpui_kit::{component::v_flex, *};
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
