//! Timeline-row visibility: the one rule and the content checks it calls.

use koushi_protocol::event::{TimelineFormattedBody, TimelineItem, TimelineMedia};

/// The single authoritative timeline-row visibility policy (#1110).
///
/// Every reason is derived from the current content and viewer state, never
/// from a previously projected `is_hidden`. That keeps redaction toggles and
/// ignore/unignore reversible, and it keeps deliberate content suppression from
/// being lost when another reason is recomputed.
pub fn timeline_item_is_hidden(
    item: &TimelineItem,
    hide_redacted: bool,
    sender_ignored: bool,
    show_room_and_member_changes: bool,
) -> bool {
    // A redacted message keeps its redaction placeholder, so `hide_redacted`
    // alone decides it; any other event with no renderable content is
    // suppressed by the content policy itself.
    let content_suppressed = !item.is_redacted && !has_user_visible_content(item);
    // #2041: the preference hides profile and membership lines. `notice_category`
    // is set only by `membership_notice_category`, so that one field carries the
    // whole exception: every row this must never hide has none.
    let room_and_member_change_hidden =
        !show_room_and_member_changes && item.notice_category.is_some();
    content_suppressed
        || (hide_redacted && item.is_redacted)
        || sender_ignored
        || room_and_member_change_hidden
}

pub fn has_user_visible_content(item: &TimelineItem) -> bool {
    timeline_content_is_renderable(
        item.body.as_deref(),
        item.media.as_ref(),
        item.formatted.as_ref(),
    ) || item.notice_i18n.is_some()
        || item.poll.is_some()
}

pub fn timeline_content_is_renderable(
    body: Option<&str>,
    media: Option<&TimelineMedia>,
    formatted: Option<&TimelineFormattedBody>,
) -> bool {
    body.is_some_and(|body| !body.trim().is_empty())
        || media.is_some()
        || formatted.is_some_and(timeline_formatted_body_is_renderable)
}

pub fn timeline_formatted_body_is_renderable(formatted: &TimelineFormattedBody) -> bool {
    !formatted.plain_text.trim().is_empty()
        || formatted
            .code_blocks
            .iter()
            .any(|block| !block.body.trim().is_empty())
}
