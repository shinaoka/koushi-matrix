use koushi_protocol::event::{ComposerPreview, TimelineMessageKind};
use koushi_state::{ComposerDocument, ComposerFormattingOptions, ComposerInline, MentionTarget};

use super::render_composer_preview;

const MATH_ON: ComposerFormattingOptions = ComposerFormattingOptions { math_mode: true };
const MATH_OFF: ComposerFormattingOptions = ComposerFormattingOptions { math_mode: false };

fn preview(text: &str) -> ComposerPreview {
    render_composer_preview(ComposerDocument::from_plain_text(text), MATH_ON)
}

struct Message {
    body: Option<String>,
    kind: TimelineMessageKind,
    sender_label: Option<String>,
    html: Option<String>,
    spoilers: usize,
    links: usize,
    mentioned_user_ids: Vec<String>,
    mentions_room: bool,
}

fn message(preview: ComposerPreview) -> Message {
    match preview {
        ComposerPreview::Message {
            body,
            message_kind,
            sender_label,
            spoiler_spans,
            formatted,
            link_ranges,
            mentioned_user_ids,
            mentions_room,
        } => Message {
            body,
            kind: message_kind,
            sender_label,
            html: formatted.map(|formatted| formatted.html),
            spoilers: spoiler_spans.len(),
            links: link_ranges.len(),
            mentioned_user_ids,
            mentions_room,
        },
        other => panic!("expected a message preview, got {other:?}"),
    }
}

#[test]
fn plain_text_previews_as_an_unformatted_text_message() {
    let preview = message(preview("hello there"));
    assert_eq!(preview.body.as_deref(), Some("hello there"));
    assert_eq!(preview.kind, TimelineMessageKind::Text);
    assert_eq!(preview.html, None);
}

#[test]
fn markdown_previews_as_the_formatted_body_that_is_sent() {
    let preview = message(preview("**bold** and `code`\n\n- one\n- two"));
    let html = preview.html.expect("markdown is sent formatted");
    assert!(html.contains("<strong>bold</strong>"), "{html}");
    assert!(html.contains("<code>code</code>"), "{html}");
    assert!(html.contains("<li>one</li>"), "{html}");
}

#[test]
fn math_follows_the_formatting_options() {
    let on = message(preview("area $x^2$"));
    assert!(
        on.html
            .expect("math is formatted")
            .contains("data-mx-maths")
    );

    let off = message(render_composer_preview(
        ComposerDocument::from_plain_text("area $x^2$"),
        MATH_OFF,
    ));
    assert!(!off.html.unwrap_or_default().contains("data-mx-maths"));
}

#[test]
fn spoilers_and_links_carry_the_timeline_projection() {
    let preview = message(preview("see https://example.org and ||hidden||"));
    assert_eq!(preview.links, 1);
    assert_eq!(preview.spoilers, 1);
}

#[test]
fn mentions_preview_as_pills_with_their_mention_facts() {
    let document = ComposerDocument::new(vec![
        ComposerInline::Text {
            text: "hi ".to_owned(),
        },
        ComposerInline::Mention {
            target: MentionTarget::User {
                user_id: "@member1:example.invalid".to_owned(),
                display_label: "Member 1".to_owned(),
            },
            display_label: "Member 1".to_owned(),
        },
        ComposerInline::Text {
            text: " and ".to_owned(),
        },
        ComposerInline::Mention {
            target: MentionTarget::RoomMention {
                display_label: "room".to_owned(),
            },
            display_label: "room".to_owned(),
        },
    ]);
    let preview = message(render_composer_preview(document, MATH_ON));
    let html = preview.html.expect("mentions are sent formatted");
    assert!(
        html.contains("https://matrix.to/#/%40member1%3Aexample.invalid"),
        "{html}"
    );
    assert_eq!(preview.mentioned_user_ids, vec!["@member1:example.invalid"]);
    assert!(preview.mentions_room);
}

#[test]
fn me_previews_as_the_emote_it_sends() {
    let preview = message(preview("/me waves *slowly*"));
    assert_eq!(preview.kind, TimelineMessageKind::Emote);
    assert_eq!(preview.body.as_deref(), Some("waves *slowly*"));
    assert!(
        preview
            .html
            .expect("emote markdown")
            .contains("<em>slowly</em>")
    );
}

#[test]
fn custom_emoji_shortcodes_survive_html_sanitizer_in_composer_preview() {
    use koushi_state::{
        ImagePack, ImagePackImage, ImagePackInfo, ImagePackScope, ImagePackUsage, ImagePacksState,
    };
    use std::collections::BTreeMap;

    let mut images = BTreeMap::new();
    images.insert(
        "party_blob".to_owned(),
        ImagePackImage {
            url: "mxc://example.invalid/party_blob".to_owned(),
            body: Some("Party blob".to_owned()),
            info: None,
            usage: vec![ImagePackUsage::Emoticon],
        },
    );
    let packs = ImagePacksState {
        account_pack: Some(ImagePack {
            scope: ImagePackScope::Account,
            pack: ImagePackInfo {
                display_name: Some("User Emotes".to_owned()),
                avatar_url: None,
                attribution: None,
                usage: vec![ImagePackUsage::Emoticon],
            },
            images,
        }),
        ..ImagePacksState::default()
    };
    let preview = message(super::render_composer_preview_with_packs(
        ComposerDocument::from_plain_text("hello :party_blob:!"),
        MATH_ON,
        Some(&packs),
        None,
    ));
    let html = preview.html.expect("custom emoji produces formatted html");
    assert!(html.contains("data-mx-emoticon"), "html={html}");
    assert!(
        html.contains("mxc://example.invalid/party_blob"),
        "html={html}"
    );
    assert!(html.contains("alt=\":party_blob:\""), "html={html}");
}

#[test]
fn double_slash_previews_as_the_escaped_text() {
    let preview = message(preview("//shrug"));
    assert_eq!(preview.body.as_deref(), Some("/shrug"));
}

/// #450: an unknown command is ordinary text, sent with its slash.
#[test]
fn unknown_commands_preview_as_the_literal_text_they_send() {
    let preview = message(preview("/shrug ok"));
    assert_eq!(preview.kind, TimelineMessageKind::Text);
    assert_eq!(preview.body.as_deref(), Some("/shrug ok"));
}

/// A bare `/me` sends an empty emote, so the preview shows that emote rather
/// than "nothing to preview": the preview must not hide what Send would do.
#[test]
fn bare_me_previews_as_the_empty_emote_it_sends() {
    let preview = message(preview("/me"));
    assert_eq!(preview.kind, TimelineMessageKind::Emote);
    assert_eq!(preview.body.as_deref().unwrap_or_default(), "");
    assert_eq!(preview.html, None);
}

#[test]
fn commands_that_do_not_send_a_message_are_not_previewable() {
    for text in [
        "/join #lobby:example.invalid",
        "/invite @member2:example.invalid",
    ] {
        assert_eq!(preview(text), ComposerPreview::NotPreviewable, "{text}");
    }
}

#[test]
fn empty_and_blank_drafts_preview_as_empty() {
    for text in ["", "   ", "\n\n"] {
        assert_eq!(preview(text), ComposerPreview::Empty, "{text:?}");
    }
}

#[test]
fn me_emote_preview_for_state_resolves_sender_label_with_timeline_precedence() {
    use koushi_state::{AppState, SessionInfo, SessionState, UserProfile};
    use std::collections::BTreeMap;

    const OWN_USER: &str = "@member1:example.invalid";
    const ROOM_A: &str = "!room-a:example.invalid";
    const ROOM_B: &str = "!room-b:example.invalid";

    let mut state = AppState::default();
    let signed_out = message(super::render_composer_preview_for_state(
        ComposerDocument::from_plain_text("/me waves"),
        &state,
        Some(ROOM_A),
    ));
    assert_eq!(signed_out.kind, TimelineMessageKind::Emote);
    assert_eq!(signed_out.sender_label, None);

    state.session = SessionState::Ready(SessionInfo {
        user_id: OWN_USER.to_owned(),
        device_id: "DEVICE1".to_owned(),
        homeserver: "https://example.invalid".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::default(),
    });

    // No display name set -> account localpart fallback (same as timeline).
    let localpart = message(super::render_composer_preview_for_state(
        ComposerDocument::from_plain_text("/me waves"),
        &state,
        Some(ROOM_A),
    ));
    assert_eq!(localpart.sender_label.as_deref(), Some("member1"));

    // Account-wide own display name applies when the room has no override.
    state.profile.own.display_name = Some("Member 1".to_owned());
    let account_name = message(super::render_composer_preview_for_state(
        ComposerDocument::from_plain_text("/me waves"),
        &state,
        Some(ROOM_B),
    ));
    assert_eq!(account_name.sender_label.as_deref(), Some("Member 1"));

    // Room-specific display name outranks account-wide own display name in that room only.
    state.profile.room_users.insert(
        ROOM_A.to_owned(),
        BTreeMap::from([(
            OWN_USER.to_owned(),
            UserProfile {
                user_id: OWN_USER.to_owned(),
                display_name: Some("Room A Nick".to_owned()),
                display_label: "Room A Nick".to_owned(),
                original_display_label: "Room A Nick".to_owned(),
                mention_search_terms: Vec::new(),
                avatar: None,
            },
        )])
        .into(),
    );
    let room_name = message(super::render_composer_preview_for_state(
        ComposerDocument::from_plain_text("/me waves"),
        &state,
        Some(ROOM_A),
    ));
    assert_eq!(room_name.sender_label.as_deref(), Some("Room A Nick"));
    let other_room = message(super::render_composer_preview_for_state(
        ComposerDocument::from_plain_text("/me waves"),
        &state,
        Some(ROOM_B),
    ));
    assert_eq!(other_room.sender_label.as_deref(), Some("Member 1"));

    // Local alias outranks room display name.
    state
        .profile
        .local_aliases
        .insert(OWN_USER.to_owned(), "Own Alias".to_owned());
    let alias_name = message(super::render_composer_preview_for_state(
        ComposerDocument::from_plain_text("/me waves"),
        &state,
        Some(ROOM_A),
    ));
    assert_eq!(alias_name.sender_label.as_deref(), Some("Own Alias"));
}

#[test]
fn fenced_code_block_previews_as_one_code_block_without_visible_delimiters() {
    use koushi_protocol::event::TimelineCodeBlock;

    for options in [MATH_ON, MATH_OFF] {
        let ComposerPreview::Message {
            body, formatted, ..
        } = render_composer_preview(
            ComposerDocument::from_plain_text("```\none\ntwo\n```"),
            options,
        )
        else {
            panic!("expected message preview");
        };
        assert_eq!(body.as_deref(), Some("```\none\ntwo\n```"));
        let formatted = formatted.expect("fenced code must preview formatted");
        assert_eq!(formatted.html, "<pre><code>one\ntwo</code></pre>");
        assert_eq!(
            formatted.code_blocks,
            vec![TimelineCodeBlock {
                language: None,
                body: "one\ntwo".to_owned(),
            }]
        );
        assert!(!formatted.html.contains("```"));
    }

    let ComposerPreview::Message { formatted, .. } = render_composer_preview(
        ComposerDocument::from_plain_text("see \n```rust\n  one\n\n    **two**\n```\n here"),
        MATH_ON,
    ) else {
        panic!("expected message preview");
    };
    let formatted = formatted.expect("prose + fenced code must preview formatted");
    assert_eq!(
        formatted.html,
        "see \n<pre><code class=\"language-rust\">  one\n\n    **two**</code></pre>\n here"
    );
    assert_eq!(
        formatted.code_blocks,
        vec![TimelineCodeBlock {
            language: Some("rust".to_owned()),
            body: "  one\n\n    **two**".to_owned(),
        }]
    );

    let unclosed = message(preview("```\none\ntwo"));
    assert_eq!(unclosed.body.as_deref(), Some("```\none\ntwo"));
    assert_eq!(unclosed.html, None);
}
