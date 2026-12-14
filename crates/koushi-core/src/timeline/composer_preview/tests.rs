use koushi_protocol::event::{ComposerPreview, TimelineMessageKind};
use koushi_state::{
    AppState, ComposerDocument, ComposerFormattingOptions, ComposerInline, MentionTarget,
    SessionInfo, SessionState, UserProfile,
};

use super::{
    composer_preview_sender_label, render_composer_preview, render_composer_preview_with_packs,
};

const MATH_ON: ComposerFormattingOptions = ComposerFormattingOptions { math_mode: true };
const MATH_OFF: ComposerFormattingOptions = ComposerFormattingOptions { math_mode: false };

fn preview(text: &str) -> ComposerPreview {
    render_composer_preview(ComposerDocument::from_plain_text(text), MATH_ON)
}

struct Message {
    body: Option<String>,
    kind: TimelineMessageKind,
    html: Option<String>,
    spoilers: usize,
    links: usize,
    mentioned_user_ids: Vec<String>,
    mentions_room: bool,
    sender_label: Option<String>,
}

fn message(preview: ComposerPreview) -> Message {
    match preview {
        ComposerPreview::Message {
            body,
            message_kind,
            spoiler_spans,
            formatted,
            link_ranges,
            mentioned_user_ids,
            mentions_room,
            sender_label,
        } => Message {
            body,
            kind: message_kind,
            html: formatted.map(|formatted| formatted.html),
            spoilers: spoiler_spans.len(),
            links: link_ranges.len(),
            mentioned_user_ids,
            mentions_room,
            sender_label,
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
    let preview = message(render_composer_preview_with_packs(
        ComposerDocument::from_plain_text("hello :party_blob:!"),
        MATH_ON,
        Some(&packs),
        None,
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
fn emote_preview_carries_the_room_aware_sender_label() {
    let preview = message(render_composer_preview_with_packs(
        ComposerDocument::from_plain_text("/me waves"),
        MATH_ON,
        None,
        None,
        Some("Member 1".to_owned()),
    ));
    assert_eq!(preview.sender_label.as_deref(), Some("Member 1"));
}

#[test]
fn sender_label_uses_the_room_member_name_then_the_account_fallback() {
    let user_id = "@member1:example.invalid";
    let state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: user_id.to_owned(),
            device_id: "DEVICE".to_owned(),
            authentication_method: Default::default(),
        }),
        profile: koushi_state::ProfileState {
            own: koushi_state::OwnProfile {
                display_name: Some("Account Name".to_owned()),
                avatar: None,
            },
            room_users: std::collections::BTreeMap::from([(
                "!room:example.invalid".to_owned(),
                std::collections::BTreeMap::from([(
                    user_id.to_owned(),
                    UserProfile {
                        user_id: user_id.to_owned(),
                        display_name: Some("Room Name".to_owned()),
                        display_label: "Room Name".to_owned(),
                        original_display_label: "Room Name".to_owned(),
                        mention_search_terms: Vec::new(),
                        avatar: None,
                    },
                )]),
            )]),
            ..Default::default()
        },
        ..Default::default()
    };

    assert_eq!(
        composer_preview_sender_label(&state, Some("!room:example.invalid")).as_deref(),
        Some("Room Name")
    );
    assert_eq!(
        composer_preview_sender_label(&state, None).as_deref(),
        Some("Account Name")
    );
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
