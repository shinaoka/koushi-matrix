//! Composer preview (#2341).
//!
//! The preview is the sent message as the timeline will draw it. It is not a
//! second renderer: the event content comes from the send path's own builder,
//! and the body-rendering fields come from the timeline's own projection of that
//! content. Whatever either side changes, the preview follows.

use koushi_protocol::event::ComposerPreview;
use koushi_state::{
    AppState, ComposerDocument, ComposerFormattingOptions, ImagePacksState, SessionState,
    resolve_timeline_user_display_label, resolve_timeline_user_display_label_in_room,
};
use matrix_sdk::ruma::events::room::message::RoomMessageEventContentWithoutRelation;

use super::composer::build_room_message_content_without_relation_from_composer_document_with_packs;
use super::item_projection::{
    link_ranges_for_message_projection, mentioned_user_ids_from_event_json,
    mentions_room_from_event_json, message_projection_from_msgtype,
};

/// Render a composer draft the way its sent message will appear.
pub fn render_composer_preview(
    document: ComposerDocument,
    formatting_options: ComposerFormattingOptions,
) -> ComposerPreview {
    render_composer_preview_with_packs(document, formatting_options, None, None, None)
}

/// Render a composer draft with custom-emoji shortcode resolution from
/// Rust-owned image packs (#52).
pub fn render_composer_preview_with_packs(
    document: ComposerDocument,
    formatting_options: ComposerFormattingOptions,
    image_packs: Option<&ImagePacksState>,
    room_id: Option<&str>,
    sender_label: Option<String>,
) -> ComposerPreview {
    // The send button refuses a blank draft, so nothing would be sent.
    if document.plain_body().trim().is_empty() {
        return ComposerPreview::Empty;
    }
    let Ok(content) = build_room_message_content_without_relation_from_composer_document_with_packs(
        document,
        formatting_options,
        image_packs,
        room_id,
    ) else {
        return ComposerPreview::NotPreviewable;
    };
    preview_from_content(&content, sender_label)
}

/// The timeline label the current account's own emote will carry, resolved the
/// same way a timeline row resolves a sender label.
pub fn composer_preview_sender_label(state: &AppState, room_id: Option<&str>) -> Option<String> {
    let SessionState::Ready(info) = &state.session else {
        return None;
    };
    let user_id = info.user_id.as_str();
    match room_id {
        Some(room_id) => resolve_timeline_user_display_label_in_room(
            &state.profile,
            room_id,
            user_id,
            None,
            Some(user_id),
        ),
        None => resolve_timeline_user_display_label(&state.profile, user_id, None, Some(user_id)),
    }
}

fn preview_from_content(
    content: &RoomMessageEventContentWithoutRelation,
    sender_label: Option<String>,
) -> ComposerPreview {
    let projection = message_projection_from_msgtype(&content.msgtype, content.msgtype.body());
    let link_ranges = link_ranges_for_message_projection(
        projection.body.as_deref(),
        projection.formatted.as_ref(),
    );
    // The timeline reads mention facts from the event JSON; read them the same
    // way from the content the send would carry.
    let event = serde_json::json!({ "content": content });
    ComposerPreview::Message {
        body: projection.body,
        message_kind: projection.message_kind,
        spoiler_spans: projection.spoiler_spans,
        formatted: projection.formatted,
        link_ranges,
        mentioned_user_ids: mentioned_user_ids_from_event_json(&event),
        mentions_room: mentions_room_from_event_json(&event),
        sender_label,
    }
}

#[cfg(test)]
mod tests;
