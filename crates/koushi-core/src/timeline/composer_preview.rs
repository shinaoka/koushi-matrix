//! Composer preview (#2341).
//!
//! The preview is the sent message as the timeline will draw it. It is not a
//! second renderer: the event content comes from the send path's own builder,
//! and the body-rendering fields come from the timeline's own projection of that
//! content. Whatever either side changes, the preview follows.

use koushi_protocol::event::ComposerPreview;
use koushi_state::{
    AppState, ComposerDocument, ComposerFormattingOptions, ImagePacksState, resolve_sender_label,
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
    render_composer_preview_with_packs(document, formatting_options, None, None)
}

/// Render a composer draft for `state` and `room_id`, using this account's
/// formatting settings, Rust-owned image packs, and the timeline's own
/// sender-label policy so `/me` emotes preview with the same sender label as
/// the sent row (#2474).
pub fn render_composer_preview_for_state(
    document: ComposerDocument,
    state: &AppState,
    room_id: Option<&str>,
) -> ComposerPreview {
    let own_user_id = crate::event_projection::timeline_projection_own_user_id(state);
    let sender_label =
        resolve_sender_label(&state.profile, room_id, own_user_id, None, own_user_id);
    render_composer_preview_with_packs_and_sender_label(
        document,
        state.settings.values.composer.formatting_options(),
        Some(&state.image_packs),
        room_id,
        sender_label,
    )
}

/// Render a composer draft with custom-emoji shortcode resolution from
/// Rust-owned image packs (#52).
pub fn render_composer_preview_with_packs(
    document: ComposerDocument,
    formatting_options: ComposerFormattingOptions,
    image_packs: Option<&ImagePacksState>,
    room_id: Option<&str>,
) -> ComposerPreview {
    render_composer_preview_with_packs_and_sender_label(
        document,
        formatting_options,
        image_packs,
        room_id,
        None,
    )
}

fn render_composer_preview_with_packs_and_sender_label(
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
        sender_label,
        spoiler_spans: projection.spoiler_spans,
        formatted: projection.formatted,
        link_ranges,
        mentioned_user_ids: mentioned_user_ids_from_event_json(&event),
        mentions_room: mentions_room_from_event_json(&event),
    }
}

#[cfg(test)]
mod tests;
