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

/// What Core expects for a jump from `source`; anything else is refused.
pub fn missing_policy(source: EventNavigationSource) -> EventNavigationMissingTargetPolicy {
    match source {
        EventNavigationSource::Activity | EventNavigationSource::Search => {
            EventNavigationMissingTargetPolicy::LiveFallback
        }
        _ => EventNavigationMissingTargetPolicy::Fail,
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
    // Core accepts one policy per source: a pinned or quoted message that is
    // gone is an error, a search or activity hit falls back to the live end.
    let missing_target_policy = missing_policy(source);
    dispatch(store, cx, "open the message", |request_id| {
        CoreCommand::App(AppCommand::NavigateToEvent {
            request_id,
            room_id,
            event_id,
            source,
            missing_target_policy,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn pinned_jumps_fail_on_a_missing_target_and_search_falls_back() {
        assert_eq!(
            missing_policy(EventNavigationSource::Pinned),
            EventNavigationMissingTargetPolicy::Fail
        );
        for source in [
            EventNavigationSource::Search,
            EventNavigationSource::Activity,
        ] {
            assert_eq!(
                missing_policy(source),
                EventNavigationMissingTargetPolicy::LiveFallback
            );
        }
    }
}
