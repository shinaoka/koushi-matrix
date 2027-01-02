//! Event projection at its original path (#2899). The rules live in
//! `koushi-core-projection`; the tests that need a `CoreConnection` stay here.

pub(crate) use koushi_core_projection::event_projection::{
    TimelineSenderHints, derive_display_label_updates_for_user_ids, matrix_to_event_permalink,
    message_actions_for_timeline_item, message_source_for_timeline_item,
    project_room_event_display_labels, project_timeline_event_display_labels,
    timeline_projection_own_user_id,
};

/// Room-less projection of one row, for Core tests that build rows directly.
#[cfg(test)]
pub(crate) fn project_timeline_item_display_labels(
    item: &mut koushi_protocol::event::TimelineItem,
    state: &koushi_state::AppState,
) {
    koushi_core_projection::event_projection::project_timeline_item_display_labels_in_room(
        item, state, None,
    );
}

#[cfg(test)]
mod sender_label_patch_tests;
