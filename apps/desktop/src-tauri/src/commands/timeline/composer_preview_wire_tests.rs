//! #2341: `render_composer_preview` answers the frontend with a
//! `ComposerPreview`, and the TypeScript mirror in `coreEvents.ts` is kept by
//! hand. This test pins the serialized shapes in a checked-in artifact that
//! `composerPreviewWire.test.ts` compares with a literal of the mirror type, so
//! a key renamed on either side fails a test instead of reaching the renderer
//! as `undefined`.
//!
//! The regeneration procedure is in `docs/agents/state-ownership.md`.

use koushi_protocol::event::{
    ComposerPreview, TimelineCodeBlock, TimelineFormattedBody, TimelineLinkRange,
    TimelineMessageKind, TimelineSpoilerSpan,
};

/// Every field populated (synthetic text), so every key reaches the artifact.
fn populated_message() -> ComposerPreview {
    ComposerPreview::Message {
        body: Some("synthetic body".to_owned()),
        message_kind: TimelineMessageKind::Emote,
        spoiler_spans: vec![TimelineSpoilerSpan {
            start_utf16: 0,
            end_utf16: 9,
            reason: Some("synthetic reason".to_owned()),
        }],
        formatted: Some(TimelineFormattedBody {
            html: "<em>synthetic</em> body".to_owned(),
            plain_text: "synthetic body".to_owned(),
            code_blocks: vec![TimelineCodeBlock {
                language: Some("rust".to_owned()),
                body: "fn main() {}".to_owned(),
            }],
        }),
        link_ranges: vec![TimelineLinkRange {
            url: "https://example.invalid/".to_owned(),
            start_utf16: 10,
            end_utf16: 14,
        }],
        mentioned_user_ids: vec!["@member1:example.invalid".to_owned()],
        mentions_room: true,
        sender_label: Some("Member 1".to_owned()),
    }
}

#[test]
fn composer_preview_wire_format_matches_checked_in_contract_artifact() {
    let serialize = |preview: ComposerPreview| {
        serde_json::to_value(preview).expect("serialize composer preview")
    };
    let actual = serde_json::json!({
        "message": serialize(populated_message()),
        "empty": serialize(ComposerPreview::Empty),
        "notPreviewable": serialize(ComposerPreview::NotPreviewable),
    });
    // Run-time path: `env!` would bake the absolute checkout path into dep-info (#1937).
    let manifest_dir =
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo test sets CARGO_MANIFEST_DIR");
    let contract_path =
        std::path::Path::new(&manifest_dir).join("../src/domain/composerPreview.generated.json");
    if std::env::var("UPDATE_COMPOSER_PREVIEW_GOLDEN").as_deref() == Ok("1") {
        let mut text = serde_json::to_string_pretty(&actual).expect("format contract");
        text.push('\n');
        std::fs::write(contract_path, text).expect("write composer preview contract");
        return;
    }
    let checked_in: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(contract_path).expect("read composer preview contract"),
    )
    .expect("checked-in composer preview contract must be valid JSON");
    assert_eq!(actual, checked_in);
}
