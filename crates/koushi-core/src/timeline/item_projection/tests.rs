use std::collections::{BTreeSet, HashMap};

use koushi_state::{
    ComposerDocument, ComposerFormattingOptions, ComposerInline, LiveEventReceipts,
    LiveReadReceipt, MentionIntent, MentionTarget, ReplyQuoteState,
};

use matrix_sdk::room::edit::EditedContent;

use matrix_sdk::ruma::events::room::message::{
    ImageMessageEventContent, MessageType, TextMessageEventContent,
};

use matrix_sdk::ruma::events::{
    Mentions, StateEventContentChange, room::name::RoomNameEventContent,
};

use matrix_sdk_ui::timeline::{EventSendState, MembershipChange, ReactionsByKeyBySender};

use super::{SendStateAuthority, carry_resolved_send_failures, retry_admission};
use crate::event_projection::message_actions_for_timeline_item;
use koushi_protocol::command::TimelineCommand;

#[tokio::test]
async fn empty_receipt_window_clears_only_scoped_events() {
    use super::super::test_support::live_tail_test_manager;
    use super::{ReceiptObservationTarget, emit_compact_receipt_summary_actions};
    use koushi_sdk::MatrixClientSession;
    use koushi_state::{
        AppState, LiveEventReceiptSummary, ReceiptScope, SessionAuthenticationMethod, SessionInfo,
        SessionState, reduce,
    };
    use matrix_sdk::test_utils::mocks::MatrixMockServer;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let info = SessionInfo {
        homeserver: server.server().uri(),
        user_id: "@alice:example.invalid".into(),
        device_id: "SYNTHETIC".into(),
        authentication_method: SessionAuthenticationMethod::Unknown,
    };
    let session = MatrixClientSession::from_client_for_testing(client, info.clone());
    let key = room_key();
    let room_id = "!r:test";
    let manager = live_tail_test_manager(Default::default());
    let gate = &manager.timeline_actor_generations;
    let generation = gate.activate_after_quiescence(&key).await.generation;
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let stale = "$stale:example.invalid";
    let unrelated = "$unrelated:example.invalid";
    for target in [
        ReceiptObservationTarget::Live {
            scope: ReceiptScope::Main,
            scoped_event_ids: vec![stale.into()],
        },
        ReceiptObservationTarget::Authoritative {
            scope: ReceiptScope::Main,
            scoped_event_ids: vec![stale.into()],
        },
    ] {
        let mut state = AppState {
            session: SessionState::Ready(info.clone()),
            ..Default::default()
        };
        let receipts = &mut state
            .live_signals
            .rooms
            .get_or_insert_default(&room_id.to_owned())
            .receipts_by_event;
        for id in [stale, unrelated] {
            receipts.insert(
                id.into(),
                LiveEventReceiptSummary {
                    total_count: 1,
                    ..Default::default()
                },
            );
        }
        assert!(
            emit_compact_receipt_summary_actions(
                &session,
                &tx,
                gate,
                &key,
                generation,
                room_id,
                &BTreeSet::new(),
                Vec::new(),
                target
            )
            .await
        );
        for action in rx
            .try_recv()
            .expect("empty scoped window must emit an action")
        {
            reduce(&mut state, action);
        }
        let receipts = &state
            .live_signals
            .rooms
            .get(room_id)
            .unwrap()
            .receipts_by_event;
        assert!(!receipts.contains_key(stale));
        assert_eq!(receipts[unrelated].total_count, 1);
    }
}

#[test]
fn live_receipt_summary_compacts_large_reader_input_with_exact_total() {
    let receipts = (0..1_500)
        .map(|index| LiveReadReceipt {
            user_id: format!("@reader-{index}:example.invalid"),
            display_name: None,
            original_display_label: String::new(),
            avatar: None,
            timestamp_ms: Some(index),
        })
        .collect();
    let summaries = super::compact_live_receipt_summaries(
        vec![LiveEventReceipts {
            event_id: "$event:example.invalid".into(),
            receipts,
        }],
        None,
        &std::collections::BTreeSet::new(),
    );

    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].readers.len(), 3);
    assert_eq!(summaries[0].total_count, 1_500);
}
use koushi_protocol::event::{
    LinkPreview, LinkPreviewState, TimelineFormattedBody, TimelineItemId, TimelineMediaKind,
    TimelineMessageKind, TimelineNoticeI18n, TimelineNoticeI18nKey, TimelineSendFailureReason,
    TimelineSendState, TimelineSpoilerSpan,
};

use koushi_protocol::failure::TimelineFailureKind;

use koushi_diagnostics::DiagnosticValue;

use matrix_sdk::ruma::events::room::message::{
    EmoteMessageEventContent, NoticeMessageEventContent,
};
use matrix_sdk::ruma::{OwnedUserId, uint};
use matrix_sdk_ui::timeline::ReactionInfo;

use super::super::diagnostics::timeline_item_diagnostic_event;
use super::{
    apply_timeline_item_visibility, composer_document_from_event_json,
    edited_content_for_edit_target, edited_document_content_for_edit_target,
    eligible_activity_preview, has_user_visible_content, is_attention_eligible_event,
    link_ranges_for_message_projection, megolm_message_index_from_original_json,
    membership_change_projection, mention_marked_message_preview,
    mentioned_user_ids_from_event_json, mentions_room_from_event_json, message_edit_target_token,
    message_projection_from_msgtype, msgtype_carries_editable_caption,
    project_local_megolm_rotation_reason, raw_event_reply_quote_media, reaction_groups_from_sdk,
    reply_quote_from_message_projection, reply_quote_from_timeline_item,
    reset_loading_link_previews_to_pending, room_name_notice_projection, spoiler_masked_preview,
    state_event_notice_body, state_event_notice_projection, take_mention_marked_text_calls,
    timeline_item_can_edit, timeline_item_can_react, timeline_item_can_redact,
    timeline_item_should_be_hidden, validate_cancel_send, validate_redact_reaction,
    validate_retry_send, validate_send_reaction,
};

use super::super::test_support::{fake_rid, room_key, timeline_item};

#[test]
fn extracts_megolm_message_index_from_encrypted_event_source() {
    let mut session =
        vodozemac::megolm::GroupSession::new(vodozemac::megolm::SessionConfig::version_1());
    session.encrypt("index zero");
    session.encrypt("index one");
    let ciphertext = session.encrypt("index two").to_base64();
    let event = serde_json::json!({
            "type": "m.room.encrypted",
            "content": {
                "algorithm": "m.megolm.v1.aes-sha2",
                "ciphertext": ciphertext,
        }
    });

    assert_eq!(megolm_message_index_from_original_json(&event), Some(2));
}

#[test]
fn omits_megolm_message_index_for_unencrypted_or_invalid_source() {
    let unencrypted = serde_json::json!({
            "type": "m.room.message",
            "content": { "body": "hello", "msgtype": "m.text" }
    });
    let invalid = serde_json::json!({
            "type": "m.room.encrypted",
            "content": {
                "algorithm": "m.megolm.v1.aes-sha2",
                "ciphertext": "not-megolm",
        }
    });

    assert_eq!(megolm_message_index_from_original_json(&unencrypted), None);
    assert_eq!(megolm_message_index_from_original_json(&invalid), None);
}

#[test]
fn ignored_sender_suppression_preserves_divider_and_restores_event() {
    let mut divider = timeline_item("$divider:test", None, "@ignored:test", false);
    divider.id = TimelineItemId::Synthetic {
        synthetic_id: "date-divider:test".to_owned(),
    };
    let mut event = timeline_item("$ignored:test", Some("body"), "@ignored:test", false);
    let ignored = BTreeSet::from(["@ignored:test".to_owned()]);

    apply_timeline_item_visibility(&mut divider, false, &ignored, true);
    apply_timeline_item_visibility(&mut event, false, &ignored, true);
    assert!(
        !divider.is_hidden,
        "ignoring a sender must not hide a date divider"
    );
    assert!(event.is_hidden);

    apply_timeline_item_visibility(&mut divider, false, &BTreeSet::new(), true);
    apply_timeline_item_visibility(&mut event, false, &BTreeSet::new(), true);
    assert!(
        !divider.is_hidden,
        "unignore must leave the date divider visible"
    );
    assert!(!event.is_hidden, "unignore must restore eligible content");
}

#[test]
fn formatted_only_content_is_renderable_for_shared_eligibility() {
    let mut item = timeline_item("$formatted:test", None, "@sender:test", false);
    item.formatted = Some(TimelineFormattedBody {
        html: "<b>formatted</b>".to_owned(),
        plain_text: "formatted".to_owned(),
        code_blocks: Vec::new(),
    });

    assert!(has_user_visible_content(&item));
}

#[test]
fn local_megolm_reason_is_exact_and_missing_evidence_is_unavailable() {
    use koushi_protocol::event::TimelineMegolmSessionReason as Projected;
    use koushi_sdk::MatrixRoomKeyRotationReason as Sdk;

    assert_eq!(
        project_local_megolm_rotation_reason(false, Some(Sdk::ExpiredTime)),
        None
    );
    assert_eq!(
        project_local_megolm_rotation_reason(true, None),
        Some(Projected::NotRetained)
    );
    for (sdk, expected) in [
        (Sdk::Initial, Projected::Initial),
        (Sdk::ExpiredTime, Projected::ExpiredTime),
        (Sdk::ExpiredMessageCount, Projected::ExpiredMessageCount),
        (
            Sdk::MembershipOrDeviceChange,
            Projected::MembershipOrDeviceChange,
        ),
        (
            Sdk::EncryptionSettingsChanged,
            Projected::EncryptionSettingsChanged,
        ),
        (Sdk::ExplicitDiscard, Projected::ExplicitDiscard),
        (Sdk::FullMemberListReload, Projected::FullMemberListReload),
        (Sdk::RoomSubscription, Projected::RoomSubscription),
        (Sdk::LimitedSyncResponse, Projected::LimitedSyncResponse),
        (Sdk::KeyShareFailure, Projected::KeyShareFailure),
        (Sdk::StoreMissing, Projected::StoreMissing),
        (Sdk::Invalidated, Projected::Invalidated),
        (Sdk::Unknown, Projected::Unknown),
    ] {
        assert_eq!(
            project_local_megolm_rotation_reason(true, Some(sdk)),
            Some(expected)
        );
    }
}

fn reaction_groups_fixture() -> ReactionsByKeyBySender {
    let mut reactions = ReactionsByKeyBySender::default();
    let thumbs = reactions.entry("👍".to_owned()).or_default();
    thumbs.insert(
        OwnedUserId::try_from("@me:test").expect("user id"),
        ReactionInfo {
            timestamp: matrix_sdk::ruma::MilliSecondsSinceUnixEpoch(uint!(1)),
            send_state: None,
            event_id: Some(
                matrix_sdk::ruma::OwnedEventId::try_from("$reaction:me").expect("event id"),
            ),
        },
    );
    thumbs.insert(
        OwnedUserId::try_from("@alice:test").expect("user id"),
        ReactionInfo {
            timestamp: matrix_sdk::ruma::MilliSecondsSinceUnixEpoch(uint!(2)),
            send_state: None,
            event_id: Some(
                matrix_sdk::ruma::OwnedEventId::try_from("$reaction:alice").expect("event id"),
            ),
        },
    );
    thumbs.insert(
        OwnedUserId::try_from("@bob:test").expect("user id"),
        ReactionInfo {
            timestamp: matrix_sdk::ruma::MilliSecondsSinceUnixEpoch(uint!(3)),
            send_state: None,
            event_id: Some(
                matrix_sdk::ruma::OwnedEventId::try_from("$reaction:bob").expect("event id"),
            ),
        },
    );
    thumbs.insert(
        OwnedUserId::try_from("@carol:test").expect("user id"),
        ReactionInfo {
            timestamp: matrix_sdk::ruma::MilliSecondsSinceUnixEpoch(uint!(4)),
            send_state: None,
            event_id: Some(
                matrix_sdk::ruma::OwnedEventId::try_from("$reaction:carol").expect("event id"),
            ),
        },
    );

    reactions
}

#[test]
fn editable_document_uses_formatted_links_for_duplicate_mention_identity() {
    let document = composer_document_from_event_json(&serde_json::json!({
                "content": {
                    "body": "**hello** @Same @Same typed @Same",
                    "format": "org.matrix.custom.html",
                    "formatted_body": "<strong>hello</strong> <a href=\"https://matrix.to/#/%40alice%3Aexample.test\">@Same</a> <a href=\"https://matrix.to/#/%40bob%3Aexample.test\">@Same</a> typed @Same",
                    "m.mentions": {
                        "user_ids": ["@alice:example.test", "@bob:example.test"]
                }
            }
        }))
        .expect("structured document");

    assert_eq!(document.plain_body(), "**hello** @Same @Same typed @Same");
    assert_eq!(
        document.mention_intent().user_ids(),
        vec!["@alice:example.test", "@bob:example.test"]
    );
    assert!(
        matches!(document.inlines.last(), Some(ComposerInline::Text { text }) if text.ends_with("typed @Same"))
    );
}

const ELEMENT_X_BODY: &str =
    "候補 @bob:example.test\n[@bob:example.test](https://matrix.to/#/@bob:example.test) **確認**";
const ELEMENT_X_HTML: &str = "候補 @bob:example.test<br><a href=\"https://matrix.to/#/@bob:example.test\">@bob:example.test</a> <strong>確認</strong>";

#[test]
fn element_x_edit_replaces_the_entire_mention_link_in_place() {
    let document = composer_document_from_event_json(&serde_json::json!({
        "content": {
            "msgtype": "m.text", "body": ELEMENT_X_BODY,
            "format": "org.matrix.custom.html", "formatted_body": ELEMENT_X_HTML,
            "m.mentions": { "user_ids": ["@bob:example.test"] }
        }
    }))
    .expect("editable mention");

    assert!(matches!(document.inlines.as_slice(), [
        ComposerInline::Text { text: before },
        ComposerInline::Mention { display_label, target: MentionTarget::User { user_id, .. } },
        ComposerInline::Text { text: after }
    ] if before == "候補 @bob:example.test\n" && display_label == "bob:example.test"
        && user_id == "@bob:example.test" && after == " **確認**"));
    let EditedContent::RoomMessage(saved) = edited_document_content_for_edit_target(
        None,
        &document,
        ComposerFormattingOptions::default(),
    ) else {
        panic!("expected a message edit")
    };
    let MessageType::Text(text) = saved.msgtype else {
        panic!("expected a text edit")
    };
    assert_eq!(
        text.body,
        "候補 @bob:example.test\n@bob:example.test **確認**"
    );
    assert_eq!(text.formatted.unwrap().body.matches("matrix.to").count(), 1);
    assert_eq!(
        saved.mentions.unwrap().user_ids,
        BTreeSet::from([OwnedUserId::try_from("@bob:example.test").unwrap()])
    );
}

#[test]
fn element_x_preview_consumes_the_mention_permalink() {
    let msgtype = MessageType::Text(TextMessageEventContent::html(
        ELEMENT_X_BODY,
        ELEMENT_X_HTML,
    ));
    let mentions = Mentions::with_user_ids([OwnedUserId::try_from("@bob:example.test").unwrap()]);
    assert_eq!(
        mention_marked_message_preview(&msgtype, ELEMENT_X_BODY, Some(&mentions)),
        "候補 @bob:example.test\n@bob:example.test **確認**"
    );
}

#[test]
fn element_x_reopens_an_edit_with_the_old_nested_mention_link() {
    // Older edits could put the emitted mention anchor inside the fallback
    // Markdown link. HTML parsing leaves an empty outer anchor beside the pill.
    let href = "https://matrix.to/#/@bob:example.test";
    let raw = serde_json::json!({"content": {
        "body": format!("[@Bob]({href}) message"),
        "format": "org.matrix.custom.html",
        "formatted_body": format!(r#"<a href="{href}"><a href="{href}">@Bob</a></a> message"#),
        "m.mentions": { "user_ids": ["@bob:example.test"] }
    }});
    let document = composer_document_from_event_json(&raw).expect("recover a single mention");
    assert_eq!(document.plain_body(), "@Bob message");
    assert_eq!(document.inlines.len(), 2);
}

#[test]
fn element_x_link_without_mention_metadata_stays_an_ordinary_link() {
    let mut raw = serde_json::json!({"content": {
        "body": ELEMENT_X_BODY, "format": "org.matrix.custom.html",
        "formatted_body": ELEMENT_X_HTML,
    }});
    assert!(composer_document_from_event_json(&raw).is_none());
    raw["content"]["m.mentions"] = serde_json::json!({"user_ids": ["@other:example.test"]});
    assert!(composer_document_from_event_json(&raw).is_none());
}

const ELEMENT_MENTION_HTML: &str =
    "<a href=\"https://matrix.to/#/@bob:example.test\">Bob Example</a>: please take a look";

#[test]
fn activity_preview_spells_element_mention_fallback_with_at_marker() {
    // Element's plain fallback drops the `@` (`Name: ...`); the preview must
    // still read as the rendered mention pill.
    let mut item = timeline_item(
        "$reply:example.test",
        Some("Bob Example: please take a look"),
        "@carol:example.test",
        false,
    );
    item.formatted = Some(koushi_protocol::event::TimelineFormattedBody {
        html: ELEMENT_MENTION_HTML.to_owned(),
        plain_text: "Bob Example: please take a look".to_owned(),
        code_blocks: Vec::new(),
    });
    item.mentioned_user_ids = vec!["@bob:example.test".to_owned()];

    assert_eq!(
        eligible_activity_preview(&item).as_deref(),
        Some("@Bob Example: please take a look")
    );
}

#[test]
fn attention_eligibility_avoids_formatted_mention_parsing_for_a_nonempty_body() {
    let mut item = timeline_item(
        "$mention:example.test",
        Some("Bob Example: hello"),
        "@alice:example.test",
        false,
    );
    item.formatted = Some(koushi_protocol::event::TimelineFormattedBody {
        html: ELEMENT_MENTION_HTML.to_owned(),
        plain_text: "Bob Example: hello".to_owned(),
        code_blocks: Vec::new(),
    });
    item.mentioned_user_ids = vec!["@bob:example.test".to_owned()];
    take_mention_marked_text_calls();
    assert!(is_attention_eligible_event(&item));
    assert_eq!(
        take_mention_marked_text_calls(),
        0,
        "eligibility for a nonempty body must not parse formatted mentions"
    );
    // The exact preview still parses once when a preview consumer asks for it.
    assert_eq!(
        eligible_activity_preview(&item).as_deref(),
        Some("@Bob Example: hello")
    );
    assert_eq!(take_mention_marked_text_calls(), 1);
}

#[test]
fn activity_preview_keeps_link_text_without_mentions_metadata() {
    let mut item = timeline_item(
        "$reply:example.test",
        Some("Bob Example: please take a look"),
        "@carol:example.test",
        false,
    );
    item.formatted = Some(koushi_protocol::event::TimelineFormattedBody {
        html: ELEMENT_MENTION_HTML.to_owned(),
        plain_text: "Bob Example: please take a look".to_owned(),
        code_blocks: Vec::new(),
    });

    assert_eq!(
        eligible_activity_preview(&item).as_deref(),
        Some("Bob Example: please take a look")
    );
}

#[test]
fn message_preview_marks_mentions_without_doubling_an_existing_at() {
    let mut mentions = Mentions::new();
    mentions.user_ids = BTreeSet::from([
        OwnedUserId::try_from("@bob:example.test").unwrap(),
        OwnedUserId::try_from("@alice:example.test").unwrap(),
    ]);
    let msgtype = MessageType::Text(TextMessageEventContent::html(
        "Bob Example: ping @Alice\nsecond line",
        "<a href=\"https://matrix.to/#/@bob:example.test\">Bob Example</a>: ping <a href=\"https://matrix.to/#/%40alice%3Aexample.test\">@Alice</a><br>second line",
    ));

    assert_eq!(
        mention_marked_message_preview(
            &msgtype,
            "Bob Example: ping @Alice\nsecond line",
            Some(&mentions)
        ),
        "@Bob Example: ping @Alice\nsecond line"
    );
    assert_eq!(
        mention_marked_message_preview(&msgtype, "Bob Example: ping @Alice\nsecond line", None),
        "Bob Example: ping @Alice\nsecond line"
    );
}

#[test]
fn mentioned_user_ids_come_from_the_event_mentions_metadata() {
    assert_eq!(
        mentioned_user_ids_from_event_json(&serde_json::json!({
            "content": {
                "body": "@Alice please look",
                "format": "org.matrix.custom.html",
                "formatted_body": "<a href=\"https://matrix.to/#/%40alice%3Aexample.test\">@Alice</a> please look",
                "m.mentions": { "user_ids": ["@alice:example.test"] }
            }
        })),
        vec!["@alice:example.test"]
    );
}

#[test]
fn mentioned_user_ids_ignore_text_that_only_looks_like_a_mention() {
    // Raw "@Alice" without `m.mentions` names nobody, so no viewer may render a
    // pill for it (#874).
    assert!(
        mentioned_user_ids_from_event_json(&serde_json::json!({
            "content": { "body": "@Alice please look" }
        }))
        .is_empty()
    );
}

#[test]
fn mentioned_user_ids_ignore_room_mentions() {
    assert!(
        mentioned_user_ids_from_event_json(&serde_json::json!({
            "content": { "body": "@room", "m.mentions": { "room": true } }
        }))
        .is_empty()
    );
}

/// #1123: the spec-standard Element room mention carries only the plain body
/// and the flag, so the flag itself has to drive the pill.
#[test]
fn room_mentions_come_from_the_event_mentions_metadata() {
    assert!(mentions_room_from_event_json(&serde_json::json!({
        "content": { "body": "@room ", "m.mentions": { "room": true }, "msgtype": "m.text" }
    })));
    // A text that only looks like one, and a flag that is false or missing,
    // never become a room mention.
    assert!(!mentions_room_from_event_json(&serde_json::json!({
        "content": { "body": "@room" }
    })));
    assert!(!mentions_room_from_event_json(&serde_json::json!({
        "content": { "body": "@room", "m.mentions": { "room": false } }
    })));
    assert!(!mentions_room_from_event_json(&serde_json::json!({
        "content": { "body": "@Alice", "m.mentions": { "user_ids": ["@alice:example.test"] } }
    })));
}

#[test]
fn room_mentions_follow_the_edit_replacement() {
    assert!(mentions_room_from_event_json(&serde_json::json!({
        "content": {
            "body": "* plain",
            "m.relates_to": { "rel_type": "m.replace", "event_id": "$original:example.test" },
            "m.new_content": { "body": "@room", "m.mentions": { "room": true } }
        }
    })));
    // The edited-away room mention no longer applies.
    assert!(!mentions_room_from_event_json(&serde_json::json!({
        "content": {
            "body": "* @room",
            "m.mentions": { "room": true },
            "m.relates_to": { "rel_type": "m.replace", "event_id": "$original:example.test" },
            "m.new_content": { "body": "plain", "m.mentions": {} }
        }
    })));
}

#[test]
fn mentioned_user_ids_follow_the_edit_replacement() {
    assert_eq!(
        mentioned_user_ids_from_event_json(&serde_json::json!({
            "content": {
                "body": "* @Bob",
                "m.mentions": { "user_ids": ["@alice:example.test"] },
                "m.relates_to": {
                    "rel_type": "m.replace",
                    "event_id": "$original:example.test"
                },
                "m.new_content": {
                    "body": "@Bob",
                    "m.mentions": { "user_ids": ["@bob:example.test"] }
                }
            }
        })),
        vec!["@bob:example.test"]
    );
}

#[test]
fn editable_document_keeps_room_link_identity_without_user_mentions_metadata() {
    let document = composer_document_from_event_json(&serde_json::json!({
                "content": {
                    "body": "visit **@Project**",
                    "format": "org.matrix.custom.html",
                    "formatted_body": "visit <strong><a href=\"https://matrix.to/#/%23project%3Aexample.test\">@Project</a></strong>"
            }
        }))
        .expect("structured room mention");

    assert_eq!(document.plain_body(), "visit **@Project**");
    assert!(matches!(
        &document.inlines[1],
        ComposerInline::Mention {
            target: MentionTarget::Room { room_id, .. },
            ..
        } if room_id == "#project:example.test"
    ));
}

#[test]
fn editable_document_rejects_unsafe_links_even_when_labels_match() {
    let document = composer_document_from_event_json(&serde_json::json!({
            "content": {
                "body": "@Same",
                "format": "org.matrix.custom.html",
                "formatted_body": "<a href=\"http://matrix.to/#/%40alice%3Aexample.test\">@Same</a>",
                "m.mentions": { "user_ids": ["@alice:example.test"] }
        }
    }));

    assert!(document.is_none());
}

#[test]
fn message_projection_carries_msgtype_and_plain_spoiler_spans() {
    let projection = message_projection_from_msgtype(
        &MessageType::Notice(NoticeMessageEventContent::plain("keep ||secret|| hidden")),
        "keep ||secret|| hidden",
    );

    assert_eq!(projection.message_kind, TimelineMessageKind::Notice);
    assert_eq!(projection.body.as_deref(), Some("keep secret hidden"));
    assert_eq!(
        projection.spoiler_spans,
        vec![TimelineSpoilerSpan {
            start_utf16: 5,
            end_utf16: 11,
            reason: None,
        }]
    );
}

#[test]
fn membership_change_projection_is_a_supported_notice() {
    let projection =
        membership_change_projection("Alice", Some(MembershipChange::InvitationAccepted));

    assert_eq!(projection.message_kind, TimelineMessageKind::Notice);
    assert!(
        projection.body.is_none(),
        "membership wording comes from the catalog"
    );
    assert_eq!(
        projection.notice_i18n.as_ref().map(|notice| notice.key),
        Some(TimelineNoticeI18nKey::MemberJoined)
    );
    assert!(!projection.body_is_user_content);
}

#[test]
fn every_membership_change_projects_a_localizable_sentence() {
    use matrix_sdk_ui::timeline::MembershipChange as Change;
    let cases = [
        (Change::Joined, TimelineNoticeI18nKey::MemberJoined, None),
        (Change::Left, TimelineNoticeI18nKey::MemberLeft, None),
        (
            Change::InvitationRejected,
            TimelineNoticeI18nKey::MemberInvitationRejected,
            None,
        ),
        (Change::Knocked, TimelineNoticeI18nKey::MemberKnocked, None),
        (
            Change::KnockRetracted,
            TimelineNoticeI18nKey::MemberKnockRetracted,
            None,
        ),
        (
            Change::None,
            TimelineNoticeI18nKey::MemberUpdated,
            Some("Bob"),
        ),
        (
            Change::Error,
            TimelineNoticeI18nKey::MemberChanged,
            Some("Bob"),
        ),
        (
            Change::NotImplemented,
            TimelineNoticeI18nKey::MemberChanged,
            Some("Bob"),
        ),
        (
            Change::Invited,
            TimelineNoticeI18nKey::MemberInvited,
            Some("Bob"),
        ),
        (
            Change::InvitationRevoked,
            TimelineNoticeI18nKey::MemberInvitationRevoked,
            Some("Bob"),
        ),
        (
            Change::KnockAccepted,
            TimelineNoticeI18nKey::MemberKnockAccepted,
            Some("Bob"),
        ),
        (
            Change::KnockDenied,
            TimelineNoticeI18nKey::MemberKnockDenied,
            Some("Bob"),
        ),
        (
            Change::Kicked,
            TimelineNoticeI18nKey::MemberKicked,
            Some("Bob"),
        ),
        (
            Change::KickedAndBanned,
            TimelineNoticeI18nKey::MemberKickedAndBanned,
            Some("Bob"),
        ),
        (
            Change::Banned,
            TimelineNoticeI18nKey::MemberBanned,
            Some("Bob"),
        ),
        (
            Change::Unbanned,
            TimelineNoticeI18nKey::MemberUnbanned,
            Some("Bob"),
        ),
        (
            Change::InvitationAccepted,
            TimelineNoticeI18nKey::MemberJoined,
            None,
        ),
    ];
    for (change, key, target) in cases {
        let target_name = target.unwrap_or("Alice");
        let projection = membership_change_projection(target_name, Some(change));
        let notice = projection.notice_i18n.expect("membership notice has a key");
        assert_eq!(notice.key, key, "{change:?}");
        assert_eq!(notice.value.as_deref(), target, "{change:?}");
        assert!(projection.body.is_none(), "{change:?}");
    }
}

#[test]
fn pinned_events_projection_is_a_supported_notice() {
    assert_eq!(
        state_event_notice_body("m.room.pinned_events").as_ref(),
        "updated pinned messages"
    );
    assert_eq!(
        state_event_notice_body("m.room.create").as_ref(),
        "created the room"
    );
    assert_eq!(
        state_event_notice_body("m.room.power_levels").as_ref(),
        "updated room permissions"
    );
    assert_eq!(
        state_event_notice_body("m.room.guest_access").as_ref(),
        "updated guest access"
    );
    assert_eq!(
        state_event_notice_body("m.room.encryption").as_ref(),
        "enabled room encryption"
    );
    assert_eq!(
        state_event_notice_body("m.space.parent").as_ref(),
        "updated the parent space"
    );
    assert_eq!(
        state_event_notice_body("m.room.join_rules").as_ref(),
        "updated join rules"
    );
    assert_eq!(
        state_event_notice_body("m.room.history_visibility").as_ref(),
        "updated history visibility"
    );
    assert_eq!(state_event_notice_body("m.room.topic").as_ref(), "");
}

#[test]
fn supported_state_event_notices_carry_i18n_keys() {
    let projection = state_event_notice_projection("m.room.power_levels");

    assert_eq!(projection.body.as_deref(), Some("updated room permissions"));
    assert_eq!(
        projection.notice_i18n,
        Some(TimelineNoticeI18n {
            value: None,
            replacement_room_id: None,
            key: TimelineNoticeI18nKey::RoomPowerLevels,
            old_name: None,
            new_name: None,
        })
    );
    assert!(!projection.body_is_user_content);
}

fn original_room_name_change(
    name: &str,
    previous_name: Option<&str>,
) -> StateEventContentChange<RoomNameEventContent> {
    StateEventContentChange::Original {
        content: RoomNameEventContent::new(name.to_owned()),
        prev_content: previous_name.map(|previous_name| {
            serde_json::from_value(serde_json::json!({ "name": previous_name }))
                .expect("previous room name should deserialize")
        }),
    }
}

#[test]
fn room_name_notice_projects_initial_name_as_structured_set_notice() {
    let projection = room_name_notice_projection(&original_room_name_change("研究室 🧪", None));

    assert_eq!(
        projection.body.as_deref(),
        Some("set the room name to 研究室 🧪")
    );
    assert_eq!(
        projection.notice_i18n,
        Some(TimelineNoticeI18n {
            value: None,
            replacement_room_id: None,
            key: TimelineNoticeI18nKey::RoomNameSet,
            old_name: None,
            new_name: Some("研究室 🧪".to_owned()),
        })
    );
    assert_eq!(projection.message_kind, TimelineMessageKind::Notice);
    assert!(!projection.body_is_user_content);
}

#[test]
fn room_name_notice_projects_old_and_new_names_for_change() {
    let projection =
        room_name_notice_projection(&original_room_name_change("<新しい部屋>", Some("Old room")));

    assert_eq!(
        projection.body.as_deref(),
        Some("changed the room name from Old room to <新しい部屋>")
    );
    assert_eq!(
        projection.notice_i18n,
        Some(TimelineNoticeI18n {
            value: None,
            replacement_room_id: None,
            key: TimelineNoticeI18nKey::RoomNameChanged,
            old_name: Some("Old room".to_owned()),
            new_name: Some("<新しい部屋>".to_owned()),
        })
    );
}

#[test]
fn room_name_notice_projects_empty_name_as_removal() {
    let projection =
        room_name_notice_projection(&original_room_name_change("   ", Some("Old room")));

    assert_eq!(projection.body.as_deref(), Some("removed the room name"));
    assert_eq!(
        projection.notice_i18n,
        Some(TimelineNoticeI18n {
            value: None,
            replacement_room_id: None,
            key: TimelineNoticeI18nKey::RoomNameRemoved,
            old_name: None,
            new_name: None,
        })
    );
}

#[test]
fn room_name_notice_uses_set_wording_for_identical_names() {
    let projection =
        room_name_notice_projection(&original_room_name_change("Same room", Some("Same room")));

    assert_eq!(
        projection.notice_i18n.as_ref().map(|notice| notice.key),
        Some(TimelineNoticeI18nKey::RoomNameSet)
    );
}

#[test]
fn room_name_notice_projects_redacted_content_as_safe_generic_notice() {
    let redacted = StateEventContentChange::Redacted(
        serde_json::from_value(serde_json::json!({}))
            .expect("redacted room name should deserialize"),
    );
    let projection = room_name_notice_projection(&redacted);

    assert_eq!(projection.body.as_deref(), Some("changed the room name"));
    assert_eq!(
        projection.notice_i18n,
        Some(TimelineNoticeI18n {
            value: None,
            replacement_room_id: None,
            key: TimelineNoticeI18nKey::RoomNameChangedGeneric,
            old_name: None,
            new_name: None,
        })
    );
    assert!(!projection.body.unwrap_or_default().contains("m.room.name"));
}

#[test]
fn thread_title_preview_hides_spoiler() {
    use matrix_sdk::ruma::events::room::message::{MessageType, TextMessageEventContent};

    let body = "Winner: hidden words.";
    let msgtype = MessageType::Text(TextMessageEventContent::html(
        body,
        "Winner: <span data-mx-spoiler>hidden words</span>.",
    ));
    assert_eq!(
        mention_marked_message_preview(&msgtype, body, None),
        "Winner: █████."
    );
}

#[test]
fn spoiler_masked_preview_handles_formatted_and_plain_bodies() {
    assert_eq!(
        spoiler_masked_preview(
            "Winner: Team Blue.",
            Some("Winner: <span data-mx-spoiler>Team Blue</span>.")
        )
        .as_deref(),
        Some("Winner: █████.")
    );
    assert_eq!(
        spoiler_masked_preview("Winner: ||Team Blue||.", None).as_deref(),
        Some("Winner: █████.")
    );
    assert_eq!(spoiler_masked_preview("Winner: Team Blue.", None), None);
}

#[test]
fn message_projection_extracts_formatted_spoiler_spans_with_reason() {
    let msgtype = MessageType::Emote(EmoteMessageEventContent::html(
        "plain fallback",
        r#"keep <span data-mx-spoiler="because">secret</span> hidden"#,
    ));

    let projection = message_projection_from_msgtype(&msgtype, "plain fallback");

    assert_eq!(projection.message_kind, TimelineMessageKind::Emote);
    assert_eq!(
        projection.spoiler_spans,
        vec![TimelineSpoilerSpan {
            start_utf16: 5,
            end_utf16: 11,
            reason: Some("because".to_owned()),
        }]
    );
}

#[test]
fn formatted_message_paragraph_boundary_yields_one_preview_candidate() {
    // Regression for #870: a URL paragraph followed by a separate paragraph must
    // not concatenate into a phantom candidate like ".../projectYou" because the
    // formatted plain text loses the paragraph boundary.
    let msgtype = MessageType::Text(TextMessageEventContent::html(
        "https://example.invalid/project\n\nYou can try this.",
        "<p>https://example.invalid/project</p><p>You can try this.</p>",
    ));

    let projection = message_projection_from_msgtype(
        &msgtype,
        "https://example.invalid/project\n\nYou can try this.",
    );
    let formatted = projection
        .formatted
        .as_ref()
        .expect("html formatted_body should project");

    let urls = crate::link_preview::extract_urls(projection.body.as_deref(), Some(formatted));

    assert_eq!(urls, vec!["https://example.invalid/project"]);
}

#[test]
fn message_projection_sanitizes_formatted_html_and_extracts_code_blocks() {
    let msgtype = MessageType::Text(TextMessageEventContent::html(
        "plain fallback",
        r#"<strong>ok</strong><script>alert(1)</script><a href="javascript:alert(1)">bad</a><a href="https://example.invalid/path">safe</a><pre><code class="language-rust ignored">fn main() {}</code></pre>"#,
    ));

    let projection = message_projection_from_msgtype(&msgtype, "plain fallback");
    let formatted = projection
        .formatted
        .expect("html formatted_body should project to a Rust-owned render model");

    assert!(formatted.html.contains("<strong>ok</strong>"));
    assert!(!formatted.html.contains("<script"));
    assert!(!formatted.html.contains("alert(1)"));
    assert!(!formatted.html.contains("javascript:"));
    assert!(formatted.html.contains("https://example.invalid/path"));
    assert_eq!(formatted.plain_text, "okbadsafefn main() {}");
    assert_eq!(formatted.code_blocks.len(), 1);
    assert_eq!(formatted.code_blocks[0].language.as_deref(), Some("rust"));
    assert_eq!(formatted.code_blocks[0].body, "fn main() {}");
}

#[test]
fn formatted_message_link_ranges_use_formatted_plain_text_basis() {
    let msgtype = MessageType::Text(TextMessageEventContent::html(
        "fallback without url",
        r#"<strong>Visit https://example.invalid/path</strong>"#,
    ));

    let projection = message_projection_from_msgtype(&msgtype, "fallback without url");
    let ranges = link_ranges_for_message_projection(
        projection.body.as_deref(),
        projection.formatted.as_ref(),
    );

    assert_eq!(ranges.len(), 1);
    assert_eq!(ranges[0].url, "https://example.invalid/path");
    assert_eq!(ranges[0].start_utf16, "Visit ".encode_utf16().count());
    assert_eq!(
        ranges[0].end_utf16,
        "Visit https://example.invalid/path".encode_utf16().count()
    );
}

#[test]
fn message_projection_keeps_allowed_formatted_blocks_and_spoilers() {
    let msgtype = MessageType::Emote(EmoteMessageEventContent::html(
        "plain fallback",
        r#"<blockquote>quote</blockquote><ul><li>one</li></ul><span data-mx-spoiler="reason">secret</span>"#,
    ));

    let projection = message_projection_from_msgtype(&msgtype, "plain fallback");
    let formatted = projection
        .formatted
        .expect("allowed formatted_body should project to a render model");

    assert!(formatted.html.contains("<blockquote>quote</blockquote>"));
    assert!(formatted.html.contains("<ul><li>one</li></ul>"));
    assert!(formatted.html.contains("data-mx-spoiler=\"reason\""));
    assert!(formatted.html.contains(">secret<"));
}

#[test]
fn reply_quote_projection_retains_sanitized_formatted_body() {
    let msgtype = MessageType::Text(TextMessageEventContent::html(
        "plain fallback",
        r#"<ul><li>one</li><li>two</li></ul><script>bad()</script><pre><code class="language-rust">fn main() {}</code></pre>"#,
    ));

    let projection = message_projection_from_msgtype(&msgtype, "plain fallback");
    let quote = reply_quote_from_message_projection(
        "!room:example.invalid",
        "$root:example.invalid",
        Some("@bob:example.invalid".to_owned()),
        Some(projection),
        Vec::new(),
    );

    assert_eq!(quote.state, ReplyQuoteState::Ready);
    let formatted = quote.formatted.expect("formatted quote body");
    assert!(formatted.html.contains("<ul><li>one</li><li>two</li></ul>"));
    assert!(!formatted.html.contains("<script"));
    assert_eq!(formatted.code_blocks.len(), 1);
    assert_eq!(formatted.code_blocks[0].language.as_deref(), Some("rust"));
    assert_eq!(formatted.code_blocks[0].body, "fn main() {}");
}

#[test]
fn reply_quote_preview_masks_spoilers_before_collapsing() {
    for message in [
        TextMessageEventContent::html("a secret", "a <span data-mx-spoiler>secret</span>"),
        TextMessageEventContent::plain("a ||secret||"),
    ] {
        let body = message.body.clone();
        let projection = message_projection_from_msgtype(&MessageType::Text(message), &body);
        let quote = reply_quote_from_message_projection(
            "!room:test",
            "$reply:test",
            None,
            Some(projection),
            Vec::new(),
        );
        assert_eq!(quote.body_preview.as_deref(), Some("a █████"));
    }
}

#[test]
fn reply_quote_carries_the_rust_owned_permalink_and_openability() {
    let projection = message_projection_from_msgtype(
        &MessageType::Text(TextMessageEventContent::plain("quoted body")),
        "quoted body",
    );
    let ready = reply_quote_from_message_projection(
        "!room:example.invalid",
        "$root:example.invalid",
        Some("@bob:example.invalid".to_owned()),
        Some(projection),
        Vec::new(),
    );

    assert_eq!(ready.state, ReplyQuoteState::Ready);
    assert!(ready.can_open);
    assert_eq!(
        ready.permalink.as_deref(),
        Some("https://matrix.to/#/!room%3Aexample.invalid/%24root%3Aexample.invalid")
    );

    let unsupported = reply_quote_from_message_projection(
        "!room:example.invalid",
        "$root:example.invalid",
        None,
        None,
        Vec::new(),
    );

    assert_eq!(unsupported.state, ReplyQuoteState::Unsupported);
    assert!(!unsupported.can_open);
    assert_eq!(
        unsupported.permalink.as_deref(),
        Some("https://matrix.to/#/!room%3Aexample.invalid/%24root%3Aexample.invalid")
    );
}

#[test]
fn captionless_media_projections_can_reply_and_carry_a_media_descriptor() {
    use koushi_state::ReplyQuoteMediaKind;

    for msgtype in media_msgtype_fixtures() {
        let projection = message_projection_from_msgtype(&msgtype, "ignored fallback body");
        let media = projection
            .media
            .as_ref()
            .expect("media fixture projects media");
        let filename = media.filename.clone();
        let expected_kind = match media.kind {
            TimelineMediaKind::Audio => ReplyQuoteMediaKind::Audio,
            TimelineMediaKind::File => ReplyQuoteMediaKind::File,
            TimelineMediaKind::Image => ReplyQuoteMediaKind::Image,
            TimelineMediaKind::Video => ReplyQuoteMediaKind::Video,
            TimelineMediaKind::Sticker => ReplyQuoteMediaKind::Sticker,
        };

        assert!(
            projection.body.is_none(),
            "media fixture must be captionless"
        );

        let actions = message_actions_for_timeline_item(
            "!room:test",
            &TimelineItemId::Event {
                event_id: "$captionless-media:test".to_owned(),
            },
            projection.body.as_deref(),
            projection.media.is_some(),
            false,
            true,
        );
        assert!(actions.can_reply, "{filename} should be replyable");

        let quote = reply_quote_from_message_projection(
            "!room:example.invalid",
            "$captionless-media:test",
            None,
            Some(projection),
            Vec::new(),
        );
        assert_eq!(quote.state, ReplyQuoteState::Ready);
        let quote_media = quote.media.expect("media descriptor");
        assert_eq!(quote_media.kind, expected_kind);
        match expected_kind {
            ReplyQuoteMediaKind::Image | ReplyQuoteMediaKind::Video => {
                assert_eq!(
                    quote.body_preview, None,
                    "a captionless image or video renders the kind label, not the filename"
                );
            }
            ReplyQuoteMediaKind::File | ReplyQuoteMediaKind::Audio => {
                assert_eq!(quote.body_preview.as_deref(), Some(filename.as_str()));
            }
            ReplyQuoteMediaKind::Sticker => unreachable!("no sticker fixture here"),
        }
    }
}

#[test]
fn reply_quote_media_keeps_the_caption_and_the_image_hints() {
    use koushi_state::ReplyQuoteMediaKind;

    let msgtype = MessageType::Image(
        ImageMessageEventContent::new(
            "the plot goes to zero".to_owned(),
            matrix_sdk::ruma::events::room::MediaSource::Plain(matrix_sdk::ruma::owned_mxc_uri!(
                "mxc://fixture.invalid/captioned"
            )),
        )
        .info(Box::new(
            serde_json::from_value(serde_json::json!({
                "w": 640,
                "h": 480,
                "mimetype": "image/gif"
            }))
            .expect("image info"),
        )),
    );
    let mut msgtype = msgtype;
    if let MessageType::Image(image) = &mut msgtype {
        image.filename = Some("plot.png".to_owned());
    }

    let projection = message_projection_from_msgtype(&msgtype, "ignored");
    let quote = reply_quote_from_message_projection(
        "!room:example.invalid",
        "$captioned:test",
        None,
        Some(projection),
        Vec::new(),
    );

    assert_eq!(quote.body_preview.as_deref(), Some("the plot goes to zero"));
    let media = quote.media.expect("media descriptor");
    assert_eq!(media.kind, ReplyQuoteMediaKind::Image);
    assert_eq!(media.width, Some(640));
    assert_eq!(media.height, Some(480));
    assert!(media.animated);
    assert!(!media.has_thumbnail_source);
}

#[test]
fn reply_quote_video_reports_an_explicit_thumbnail_source() {
    use koushi_state::ReplyQuoteMediaKind;

    let msgtype: MessageType = serde_json::from_value(serde_json::json!({
        "msgtype": "m.video",
        "body": "clip.mp4",
        "url": "mxc://fixture.invalid/video",
        "info": {
            "mimetype": "video/mp4",
            "w": 1280,
            "h": 720,
            "thumbnail_url": "mxc://fixture.invalid/thumb",
            "thumbnail_info": { "mimetype": "image/jpeg", "w": 320, "h": 180 }
        }
    }))
    .expect("video message");
    let projection = message_projection_from_msgtype(&msgtype, "ignored");
    let quote = reply_quote_from_message_projection(
        "!room:example.invalid",
        "$video:test",
        None,
        Some(projection),
        Vec::new(),
    );

    assert_eq!(quote.body_preview, None);
    let media = quote.media.expect("media descriptor");
    assert_eq!(media.kind, ReplyQuoteMediaKind::Video);
    assert_eq!(media.width, Some(1280));
    assert_eq!(media.height, Some(720));
    assert!(media.has_thumbnail_source);
}

#[test]
fn reply_quote_sticker_media_comes_from_the_raw_event() {
    use koushi_state::ReplyQuoteMediaKind;

    let raw = serde_json::json!({
        "type": "m.sticker",
        "content": {
            "body": "party",
            "url": "mxc://fixture.invalid/sticker",
            "info": {
                "mimetype": "image/png",
                "w": 128,
                "h": 128,
                "thumbnail_url": "mxc://fixture.invalid/sticker-thumb",
                "thumbnail_info": { "mimetype": "image/png", "w": 64, "h": 64 }
            }
        }
    });
    let (_, media) = raw_event_reply_quote_media(&raw).expect("sticker media");

    assert_eq!(media.kind, ReplyQuoteMediaKind::Sticker);
    assert_eq!(media.width, Some(128));
    assert_eq!(media.height, Some(128));
    assert!(media.has_thumbnail_source);
    assert!(!media.animated);
}

#[test]
fn reply_quote_text_and_redacted_originals_have_no_media_descriptor() {
    let projection = message_projection_from_msgtype(
        &MessageType::Text(TextMessageEventContent::plain("quoted body")),
        "quoted body",
    );
    let text = reply_quote_from_message_projection(
        "!room:example.invalid",
        "$text:test",
        None,
        Some(projection),
        Vec::new(),
    );
    assert!(text.media.is_none());

    let mut redacted = timeline_item("$redacted:test", Some("gone"), "@alice:test", false);
    redacted.is_redacted = true;
    let quote =
        reply_quote_from_timeline_item("!room:example.invalid", "$redacted:test", &redacted)
            .expect("redacted quote");
    assert_eq!(quote.state, ReplyQuoteState::Redacted);
    assert!(quote.media.is_none());
}

#[test]
fn message_projection_falls_back_to_plain_body_when_formatted_body_is_empty() {
    let msgtype = MessageType::Text(TextMessageEventContent::html("plain fallback", "   "));

    let projection = message_projection_from_msgtype(&msgtype, "plain fallback");

    assert_eq!(projection.body.as_deref(), Some("plain fallback"));
    assert!(projection.formatted.is_none());
}

#[test]
fn message_projection_falls_back_to_plain_body_when_formatted_body_has_only_markup() {
    let msgtype = MessageType::Text(TextMessageEventContent::html(
        "plain fallback",
        "<p><br /></p>",
    ));

    let projection = message_projection_from_msgtype(&msgtype, "plain fallback");

    assert_eq!(projection.body.as_deref(), Some("plain fallback"));
    assert!(projection.formatted.is_none());
}

#[test]
fn user_visible_content_includes_formatted_body() {
    let mut item = timeline_item("$formatted:test", None, "@alice:test", false);
    item.formatted = Some(koushi_protocol::event::TimelineFormattedBody {
        html: "<strong>visible</strong>".to_owned(),
        plain_text: "visible".to_owned(),
        code_blocks: Vec::new(),
    });

    assert!(has_user_visible_content(&item));
}

#[test]
fn bodyless_event_backed_items_are_hidden_unless_redacted() {
    assert!(timeline_item_should_be_hidden(false, false));
    assert!(!timeline_item_should_be_hidden(true, false));
    assert!(!timeline_item_should_be_hidden(false, true));
}

#[test]
fn timeline_item_structured_fields_match_private_legacy_semantics() {
    let key = room_key();
    let mut item = timeline_item("$private-event:test", Some("   "), "   ", true);
    item.timestamp_ms = Some(1_783_076_820_000);
    item.thread_root = Some("   ".to_owned());
    item.in_reply_to_event_id = Some("   ".to_owned());
    item.formatted = Some(koushi_protocol::event::TimelineFormattedBody {
        html: "<br>".to_owned(),
        plain_text: "   ".to_owned(),
        code_blocks: Vec::new(),
    });

    let event = timeline_item_diagnostic_event("initial", &key, "item", Some(7), &item);

    assert_eq!(
        event
            .fields
            .iter()
            .map(|field| (field.key, field.value.clone()))
            .collect::<Vec<_>>(),
        vec![
            ("kind", DiagnosticValue::Token("item")),
            ("timeline", DiagnosticValue::Token("room")),
            ("id_kind", DiagnosticValue::Token("event")),
            ("count", DiagnosticValue::Count(1)),
            ("index", DiagnosticValue::Count(7)),
            ("index_present", DiagnosticValue::Boolean(true)),
            (
                "timestamp_minute",
                DiagnosticValue::Count(1_783_076_820_000 / 60_000),
            ),
            ("timestamp_present", DiagnosticValue::Boolean(true)),
            ("sender_present", DiagnosticValue::Boolean(false)),
            ("hidden", DiagnosticValue::Boolean(true)),
            ("thread_root_present", DiagnosticValue::Boolean(false)),
            ("reply_present", DiagnosticValue::Boolean(false)),
            ("body_present", DiagnosticValue::Boolean(false)),
            ("formatted_present", DiagnosticValue::Boolean(false)),
            ("media_present", DiagnosticValue::Boolean(false)),
            ("redacted", DiagnosticValue::Boolean(false)),
            ("unable_to_decrypt", DiagnosticValue::Boolean(false)),
            ("send_state_present", DiagnosticValue::Boolean(false)),
        ]
    );
    let serialized = serde_json::to_string(&event).expect("diagnostic event serializes");
    for private_value in ["$private-event:test", "!r:test"] {
        assert!(!serialized.contains(private_value));
    }
}

#[test]
fn send_operation_guards_allow_retry_and_cancel_only_from_outbound_states() {
    assert_eq!(
        validate_retry_send(Some(&TimelineSendState::NotSent {
            reason: TimelineSendFailureReason::Recoverable,
        })),
        Ok(())
    );
    assert_eq!(
        validate_retry_send(Some(&TimelineSendState::Sending)),
        Err(TimelineFailureKind::InvalidSendState)
    );
    assert_eq!(
        validate_retry_send(Some(&TimelineSendState::Sent)),
        Err(TimelineFailureKind::InvalidSendState)
    );
    assert_eq!(
        validate_cancel_send(Some(&TimelineSendState::Sending)),
        Ok(())
    );
    assert_eq!(
        validate_cancel_send(Some(&TimelineSendState::NotSent {
            reason: TimelineSendFailureReason::Unrecoverable,
        })),
        Ok(())
    );
    assert_eq!(
        validate_cancel_send(Some(&TimelineSendState::Sent)),
        Err(TimelineFailureKind::InvalidSendState)
    );
    assert_eq!(
        validate_cancel_send(None),
        Err(TimelineFailureKind::InvalidSendTarget)
    );
}

#[test]
fn reaction_groups_project_my_sender_and_remote_event_id() {
    let own_user_id = OwnedUserId::try_from("@me:test").expect("user id");
    let groups = reaction_groups_from_sdk(&reaction_groups_fixture(), Some(own_user_id.as_ref()));

    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].key, "👍");
    assert_eq!(groups[0].count, 4);
    assert!(groups[0].reacted_by_me);
    assert_eq!(
        groups[0].my_reaction_event_id.as_deref(),
        Some("$reaction:me")
    );
    // #2111: every sender of a small group is named; the cap only matters for
    // a group past `DOCUMENTED_REACTION_SENDER_PREVIEW_LIMIT`.
    assert_eq!(
        groups[0]
            .sender_preview
            .iter()
            .map(|sender| sender.user_id.as_str())
            .collect::<Vec<_>>(),
        vec!["@me:test", "@alice:test", "@bob:test", "@carol:test"]
    );
}

#[test]
fn reaction_groups_report_no_event_id_for_an_unsent_local_echo() {
    // Ported from the pre-0.19 `ReactionStatus::LocalToRemote` shape: the SDK
    // only knows a reaction's own event ID once the server assigned it, so an
    // own local echo can be counted but not yet redacted by event ID.
    let own_user_id = OwnedUserId::try_from("@me:test").expect("user id");
    let mut reactions = ReactionsByKeyBySender::default();
    reactions.entry("👍".to_owned()).or_default().insert(
        own_user_id.clone(),
        ReactionInfo {
            timestamp: matrix_sdk::ruma::MilliSecondsSinceUnixEpoch(uint!(1)),
            send_state: Some(EventSendState::NotSentYet { progress: None }),
            event_id: None,
        },
    );

    let groups = reaction_groups_from_sdk(&reactions, Some(own_user_id.as_ref()));

    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].count, 1);
    assert!(groups[0].reacted_by_me);
    assert_eq!(groups[0].my_reaction_event_id, None);
}

#[test]
fn reaction_groups_count_unique_senders_after_sdk_deduplication() {
    let mut reactions = ReactionsByKeyBySender::default();
    let thumbs = reactions.entry("👍".to_owned()).or_default();
    let alice = OwnedUserId::try_from("@alice:test").expect("user id");
    thumbs.insert(
        alice.clone(),
        ReactionInfo {
            timestamp: matrix_sdk::ruma::MilliSecondsSinceUnixEpoch(uint!(1)),
            send_state: None,
            event_id: Some(
                matrix_sdk::ruma::OwnedEventId::try_from("$reaction:old").expect("event id"),
            ),
        },
    );
    thumbs.insert(
        alice,
        ReactionInfo {
            timestamp: matrix_sdk::ruma::MilliSecondsSinceUnixEpoch(uint!(2)),
            send_state: None,
            event_id: Some(
                matrix_sdk::ruma::OwnedEventId::try_from("$reaction:new").expect("event id"),
            ),
        },
    );

    let groups = reaction_groups_from_sdk(&reactions, None);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].count, 1);
    assert_eq!(
        groups[0]
            .sender_preview
            .iter()
            .map(|sender| sender.user_id.as_str())
            .collect::<Vec<_>>(),
        vec!["@alice:test"]
    );
}

#[test]
fn reaction_groups_follow_sdk_redaction_removal() {
    let mut reactions = reaction_groups_fixture();
    reactions
        .get_mut("👍")
        .expect("thumbs reaction")
        .shift_remove(&OwnedUserId::try_from("@me:test").expect("user id"));
    let own_user_id = OwnedUserId::try_from("@me:test").expect("user id");

    let groups = reaction_groups_from_sdk(&reactions, Some(own_user_id.as_ref()));

    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].count, 3);
    assert!(!groups[0].reacted_by_me);
    assert_eq!(groups[0].my_reaction_event_id, None);
}

/// #2111: the documented cap on how many reaction senders one group names. The
/// count is always complete; only the names are bounded, so a row's payload does
/// not grow with a message's popularity. Pinned here, not read from the product
/// constant, so raising it is a deliberate change with a documented reason.
const DOCUMENTED_REACTION_SENDER_PREVIEW_LIMIT: usize = 50;

/// #2111: `n` senders on one reaction key, inserted in id order so the preview
/// order is a fact the test can read back.
fn reaction_groups_with_senders(n: usize) -> ReactionsByKeyBySender {
    let mut reactions = ReactionsByKeyBySender::default();
    let senders = reactions.entry("🎉".to_owned()).or_default();
    for index in 0..n {
        senders.insert(
            OwnedUserId::try_from(format!("@reactor-{index:03}:test").as_str()).expect("user id"),
            ReactionInfo {
                timestamp: matrix_sdk::ruma::MilliSecondsSinceUnixEpoch(
                    (index as u64).try_into().expect("timestamp"),
                ),
                send_state: None,
                event_id: Some(
                    matrix_sdk::ruma::OwnedEventId::try_from(
                        format!("$reaction-{index:03}:test").as_str(),
                    )
                    .expect("event id"),
                ),
            },
        );
    }
    reactions
}

#[test]
fn reaction_groups_name_every_sender_up_to_the_preview_limit() {
    let groups = reaction_groups_from_sdk(
        &reaction_groups_with_senders(DOCUMENTED_REACTION_SENDER_PREVIEW_LIMIT),
        None,
    );

    assert_eq!(groups.len(), 1);
    assert_eq!(
        groups[0].count as usize,
        DOCUMENTED_REACTION_SENDER_PREVIEW_LIMIT
    );
    assert_eq!(
        groups[0].sender_preview.len(),
        DOCUMENTED_REACTION_SENDER_PREVIEW_LIMIT
    );
    assert_eq!(
        groups[0].sender_preview[DOCUMENTED_REACTION_SENDER_PREVIEW_LIMIT - 1].user_id,
        format!(
            "@reactor-{:03}:test",
            DOCUMENTED_REACTION_SENDER_PREVIEW_LIMIT - 1
        )
    );
}

#[test]
fn reaction_groups_stop_the_named_preview_at_the_limit_and_keep_the_full_count() {
    let limit = DOCUMENTED_REACTION_SENDER_PREVIEW_LIMIT;
    let groups = reaction_groups_from_sdk(&reaction_groups_with_senders(limit + 1), None);

    assert_eq!(groups.len(), 1);
    // The count stays complete; only the names stop.
    assert_eq!(groups[0].count as usize, limit + 1);
    assert_eq!(groups[0].sender_preview.len(), limit);
    assert!(
        !groups[0]
            .sender_preview
            .iter()
            .any(|sender| sender.user_id == format!("@reactor-{limit:03}:test")),
        "the sender past the limit is not named"
    );
}

#[test]
fn timeline_item_can_react_requires_event_backed_renderable_content() {
    assert!(timeline_item_can_react(true, true, false, true));
    assert!(!timeline_item_can_react(false, true, false, true));
    assert!(!timeline_item_can_react(true, false, false, true));
    assert!(!timeline_item_can_react(true, true, false, false));
    assert!(!timeline_item_can_react(true, true, true, true));
}

#[test]
fn send_reaction_guard_requires_reactable_target_without_existing_own_reaction() {
    assert_eq!(validate_send_reaction(true, None), Ok(()));
    assert_eq!(
        validate_send_reaction(false, None),
        Err(TimelineFailureKind::InvalidReactionTarget)
    );
    assert_eq!(
        validate_send_reaction(true, Some("$reaction:example.test")),
        Err(TimelineFailureKind::InvalidReactionState)
    );
}

#[test]
fn redact_reaction_guard_requires_matching_own_reaction_event() {
    assert_eq!(
        validate_redact_reaction(
            true,
            Some("$reaction:example.test"),
            "$reaction:example.test"
        ),
        Ok(())
    );
    assert_eq!(
        validate_redact_reaction(
            false,
            Some("$reaction:example.test"),
            "$reaction:example.test"
        ),
        Err(TimelineFailureKind::InvalidReactionTarget)
    );
    assert_eq!(
        validate_redact_reaction(true, None, "$reaction:example.test"),
        Err(TimelineFailureKind::InvalidReactionState)
    );
    assert_eq!(
        validate_redact_reaction(
            true,
            Some("$other-reaction:example.test"),
            "$reaction:example.test"
        ),
        Err(TimelineFailureKind::InvalidReactionState)
    );
}

#[test]
fn timeline_item_can_redact_requires_own_renderable_event_content() {
    assert!(timeline_item_can_redact(true, true, false, true));
    assert!(!timeline_item_can_redact(false, true, false, true));
    assert!(!timeline_item_can_redact(true, false, false, true));
    assert!(!timeline_item_can_redact(true, true, true, true));
    assert!(!timeline_item_can_redact(true, true, false, false));
}

#[test]
fn timeline_item_can_edit_requires_own_editable_content() {
    assert!(timeline_item_can_edit(true, true, false, true));
    // A local echo without an event id stays non-editable, even when it has
    // editable content such as a captionless media attachment.
    assert!(!timeline_item_can_edit(false, true, false, true));
    assert!(!timeline_item_can_edit(true, false, false, true));
    assert!(!timeline_item_can_edit(true, true, true, true));
    assert!(!timeline_item_can_edit(true, true, false, false));
}

fn media_msgtype_fixtures() -> Vec<MessageType> {
    use matrix_sdk::ruma::events::room::message::{
        AudioMessageEventContent, FileMessageEventContent, ImageMessageEventContent,
        VideoMessageEventContent,
    };
    use matrix_sdk::ruma::owned_mxc_uri;

    vec![
        MessageType::Audio(AudioMessageEventContent::plain(
            "fixture-audio".to_owned(),
            owned_mxc_uri!("mxc://fixture.invalid/audio"),
        )),
        MessageType::File(FileMessageEventContent::plain(
            "fixture-file".to_owned(),
            owned_mxc_uri!("mxc://fixture.invalid/file"),
        )),
        MessageType::Image(ImageMessageEventContent::plain(
            "fixture-image".to_owned(),
            owned_mxc_uri!("mxc://fixture.invalid/image"),
        )),
        MessageType::Video(VideoMessageEventContent::plain(
            "fixture-video".to_owned(),
            owned_mxc_uri!("mxc://fixture.invalid/video"),
        )),
    ]
}

fn non_media_msgtype_fixtures() -> Vec<MessageType> {
    use matrix_sdk::ruma::events::room::message::{
        EmoteMessageEventContent, NoticeMessageEventContent, TextMessageEventContent,
    };

    vec![
        MessageType::Emote(EmoteMessageEventContent::plain("fixture-emote")),
        MessageType::Notice(NoticeMessageEventContent::plain("fixture-notice")),
        MessageType::Text(TextMessageEventContent::plain("fixture-text")),
    ]
}

#[test]
fn edit_replacement_preserves_media_attachment_as_caption() {
    // A text replacement carries no url/file/info/filename, so it silently
    // drops the attachment from the edited event (issue #328).
    for msgtype in media_msgtype_fixtures() {
        let target = message_edit_target_token(Some(&msgtype));
        match edited_content_for_edit_target(
            Some(&msgtype),
            "edited caption",
            &MentionIntent::default(),
        ) {
            EditedContent::MediaCaption {
                caption,
                formatted_caption,
                mentions,
            } => {
                assert_eq!(caption.as_deref(), Some("edited caption"));
                assert!(
                    formatted_caption.is_none(),
                    "{target}: plain caption edit must not add formatting"
                );
                assert!(
                    mentions.is_none(),
                    "{target}: plain caption edit must not add mentions"
                );
            }
            other => panic!("{target}: media edit must preserve the attachment, got {other:?}"),
        }
    }
}

#[test]
fn edit_replacement_preserves_non_media_message_kind() {
    for msgtype in non_media_msgtype_fixtures() {
        let target = message_edit_target_token(Some(&msgtype));
        match edited_content_for_edit_target(
            Some(&msgtype),
            "edited body",
            &MentionIntent::default(),
        ) {
            EditedContent::RoomMessage(content) => match &content.msgtype {
                MessageType::Text(text) => assert_eq!(text.body, "edited body"),
                MessageType::Notice(notice) => assert_eq!(notice.body, "edited body"),
                MessageType::Emote(emote) => assert_eq!(emote.body, "edited body"),
                other => {
                    panic!(
                        "{target}: non-media replacement expected, got {:?}",
                        other.msgtype()
                    )
                }
            },
            other => panic!("{target}: non-media replacement expected, got {other:?}"),
        }
    }
}

#[test]
fn edit_replacement_stays_plain_text_for_unresolved_target() {
    // A target missing from the timeline, or one that is not an
    // m.room.message, keeps the pre-existing text replacement instead of
    // guessing a caption edit the SDK would reject.
    assert!(matches!(
        edited_content_for_edit_target(None, "edited body", &MentionIntent::default()),
        EditedContent::RoomMessage(_)
    ));
}

#[test]
fn structured_edit_preserves_final_mentions_and_formats_text_and_media_captions() {
    let document = ComposerDocument::new(vec![
        ComposerInline::Text {
            text: "hello ".into(),
        },
        ComposerInline::Mention {
            target: MentionTarget::User {
                user_id: "@alice:example.org".into(),
                display_label: "Alice".into(),
            },
            display_label: "Alice".into(),
        },
    ]);
    let text = MessageType::Text(TextMessageEventContent::plain("old"));
    let EditedContent::RoomMessage(content) = edited_document_content_for_edit_target(
        Some(&text),
        &document,
        ComposerFormattingOptions::default(),
    ) else {
        panic!("text edit must stay a room message")
    };
    let MessageType::Text(text) = content.msgtype else {
        panic!("text edit must stay text")
    };
    assert_eq!(text.body, "hello @Alice");
    assert_eq!(
        text.formatted.map(|formatted| formatted.body),
        Some("hello <a href=\"https://matrix.to/#/%40alice%3Aexample.org\">@Alice</a>".into())
    );
    assert_eq!(content.mentions.expect("final mentions").user_ids.len(), 1);

    let media = media_msgtype_fixtures().pop().expect("media fixture");
    let EditedContent::MediaCaption {
        caption,
        formatted_caption,
        mentions,
    } = edited_document_content_for_edit_target(
        Some(&media),
        &document,
        ComposerFormattingOptions::default(),
    )
    else {
        panic!("media edit must remain a caption edit")
    };
    assert_eq!(caption.as_deref(), Some("hello @Alice"));
    assert!(formatted_caption.is_some());
    assert_eq!(mentions.expect("caption mentions").user_ids.len(), 1);
}

#[test]
fn edit_replacement_carries_final_mentions_and_sdk_filters_revision_mentions() {
    use matrix_sdk::ruma::events::room::message::ReplacementMetadata;

    let alice = matrix_sdk::ruma::user_id!("@alice:example.org");
    let bob = matrix_sdk::ruma::user_id!("@bob:example.org");
    let mentions = MentionIntent {
        targets: vec![
            MentionTarget::User {
                user_id: alice.to_string(),
                display_label: "alice".to_owned(),
            },
            MentionTarget::User {
                user_id: bob.to_string(),
                display_label: "bob".to_owned(),
            },
        ],
    };
    let target = MessageType::Text(TextMessageEventContent::plain("old"));
    let edited = match edited_content_for_edit_target(Some(&target), "@alice @bob", &mentions) {
        EditedContent::RoomMessage(content) => content,
        other => panic!("text edit must remain a room message: {other:?}"),
    };
    let original_mentions = Mentions::with_user_ids([alice.to_owned()]);
    let replacement = edited.make_replacement(ReplacementMetadata::new(
        matrix_sdk::ruma::event_id!("$edit:example.org").to_owned(),
        Some(original_mentions),
    ));
    assert_eq!(
        replacement
            .mentions
            .expect("new mention notification set")
            .user_ids
            .into_iter()
            .collect::<Vec<_>>(),
        vec![bob.to_owned()]
    );
    let Some(matrix_sdk::ruma::events::room::message::Relation::Replacement(replacement)) =
        replacement.relates_to
    else {
        panic!("replacement relation must carry final mentions");
    };
    assert_eq!(
        replacement
            .new_content
            .mentions
            .expect("final mention set")
            .user_ids
            .into_iter()
            .collect::<Vec<_>>(),
        vec![alice.to_owned(), bob.to_owned()]
    );

    let removed = match edited_content_for_edit_target(
        Some(&target),
        "no mentions remain",
        &MentionIntent::default(),
    ) {
        EditedContent::RoomMessage(content) => content,
        other => panic!("removed mentions must stay a room message: {other:?}"),
    };
    assert!(removed.mentions.is_none());

    let media = media_msgtype_fixtures().pop().expect("media fixture");
    let media_edit = edited_content_for_edit_target(Some(&media), "@bob", &mentions);
    let EditedContent::MediaCaption {
        mentions: media_mentions,
        ..
    } = media_edit
    else {
        panic!("media edit must remain a caption edit");
    };
    assert_eq!(
        media_mentions
            .expect("media final mentions")
            .user_ids
            .into_iter()
            .collect::<Vec<_>>(),
        vec![alice.to_owned(), bob.to_owned()]
    );
}

#[test]
fn edit_replacement_caption_support_matches_media_projection() {
    // Both sides of this equality are load-bearing: a type projected with
    // TimelineItem.media but edited as text loses its attachment, and a type
    // edited as a caption without media support is rejected by the SDK as an
    // incompatible edit.
    for msgtype in media_msgtype_fixtures()
        .into_iter()
        .chain(non_media_msgtype_fixtures())
    {
        let target = message_edit_target_token(Some(&msgtype));
        let projects_media = message_projection_from_msgtype(&msgtype, "fixture-body")
            .media
            .is_some();
        assert_eq!(
            projects_media,
            msgtype_carries_editable_caption(&msgtype),
            "{target}: media projection and caption-edit support must agree"
        );
    }
}

#[test]
fn timeline_send_command_bodies_are_not_visible_in_debug() {
    // Manager-owned enqueue payloads originate from the public command, so
    // its Debug implementation is the privacy boundary for the send body.
    let cmd = TimelineCommand::SendText {
        request_id: fake_rid(1),
        key: room_key(),
        transaction_id: "txn-vis".to_owned(),
        document: koushi_state::ComposerDocument::from_plain_text("very-private-body".to_owned()),
    };
    let debug = format!("{cmd:?}");
    assert!(
        !debug.contains("very-private-body"),
        "body leaked in Debug: {debug}"
    );
    assert!(
        !debug.contains("txn-vis"),
        "txn_id leaked in Debug: {debug}"
    );
    assert!(
        debug.contains("TransactionId(..)"),
        "txn_id placeholder missing: {debug}"
    );
}

#[test]
fn cancelled_link_preview_loads_return_loading_previews_to_pending() {
    let mut item = timeline_item(
        "$link:test",
        Some("https://example.test"),
        "@bob:test",
        false,
    );
    item.link_previews = Some(vec![
        LinkPreview {
            url: "https://example.test/loading".to_owned(),
            title: None,
            description: None,
            image: None,
            state: LinkPreviewState::Loading,
        },
        LinkPreview {
            url: "https://example.test/ready".to_owned(),
            title: Some("ready".to_owned()),
            description: None,
            image: None,
            state: LinkPreviewState::Ready,
        },
    ]);

    assert!(reset_loading_link_previews_to_pending(&mut item));
    let previews = item.link_previews.as_ref().expect("link previews");
    assert_eq!(previews[0].state, LinkPreviewState::Pending);
    assert_eq!(previews[1].state, LinkPreviewState::Ready);
    assert!(!reset_loading_link_previews_to_pending(&mut item));
}

#[test]
fn editable_document_reads_replacement_content_not_fallback() {
    let raw = serde_json::json!({"content": {
        "body": "* old fallback @Project", "format": "org.matrix.custom.html",
        "formatted_body": "* old fallback <a href=\"https://matrix.to/#/%23project%3Aexample.test\">@Project</a>",
        "m.relates_to": {"rel_type": "m.replace", "event_id": "$original:example.test"},
        "m.new_content": {"body": "edited text @Project", "format": "org.matrix.custom.html",
            "formatted_body": "edited text <a href=\"https://matrix.to/#/%23project%3Aexample.test\">@Project</a>"}
    }});
    assert_eq!(
        composer_document_from_event_json(&raw)
            .unwrap()
            .plain_body(),
        "edited text @Project"
    );
}

#[tokio::test]
async fn reopening_edit_uses_latest_sdk_revision() {
    check_reopening_edit(false).await;
}

#[tokio::test]
async fn reopening_thread_root_edit_uses_latest_sdk_revision() {
    check_reopening_edit(true).await;
}

#[tokio::test]
async fn real_bundled_projection_is_admitted_without_a_cached_edit() {
    use futures_util::StreamExt;
    use koushi_protocol::{
        CoreEvent,
        command::SearchCommand,
        event::SearchEvent,
        ids::{RequestId, RuntimeConnectionId},
    };
    use koushi_sdk::MatrixClientSession;
    use koushi_state::{AttachmentFilter, AttachmentScope, AttachmentSort, SearchCrawlerSettings};
    use koushi_state::{SessionAuthenticationMethod, SessionInfo};
    use matrix_sdk::{
        ruma::{event_id, room_id},
        test_utils::mocks::MatrixMockServer,
    };
    use matrix_sdk_test::JoinedRoomBuilder;
    use tokio::sync::{broadcast, mpsc};

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let rid = room_id!("!bundled:example.invalid");
    let room = server.sync_joined_room(&client, rid).await;
    let timeline = super::super::relay::koushi_timeline_builder(
        &room,
        matrix_sdk_ui::timeline::TimelineFocus::Live {
            hide_threaded_events: false,
        },
    )
    .build()
    .await
    .unwrap();
    let (mut items, mut updates) = timeline.subscribe().await;
    let root = serde_json::json!({"event_id": "$bundled-root", "type": "m.room.message", "sender": "@member:example.invalid",
        "origin_server_ts": 1, "content": {"msgtype": "m.file", "body": "original.pdf", "url": "mxc://example.invalid/original"},
        "unsigned": {"m.relations": {"m.replace": {"event_id": "$bundled-edit", "type": "m.room.message", "sender": "@member:example.invalid",
            "origin_server_ts": 2, "content": {"msgtype": "m.file", "body": "* bundled.pdf", "url": "mxc://example.invalid/bundled",
                "m.new_content": {"msgtype": "m.file", "body": "bundled.pdf", "url": "mxc://example.invalid/bundled"},
                "m.relates_to": {"rel_type": "m.replace", "event_id": "$bundled-root"}}}}}});
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(rid).add_timeline_event(
                serde_json::from_value::<
                    matrix_sdk::ruma::serde::Raw<matrix_sdk::ruma::events::AnySyncTimelineEvent>,
                >(root)
                .unwrap(),
            ),
        )
        .await;
    let item = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if let Some(item) = items.iter().find(|item| {
                item.as_event().is_some_and(|e| {
                    e.event_id() == Some(event_id!("$bundled-root"))
                        && e.content()
                            .as_message()
                            .is_some_and(|m| m.body() == "bundled.pdf")
                })
            }) {
                break item.clone();
            }
            for diff in updates.next().await.unwrap() {
                diff.apply(&mut items);
            }
        }
    })
    .await
    .unwrap();
    let (cache, _handles) = room
        .client()
        .event_cache()
        .unwrap()
        .room(room.room_id())
        .await
        .unwrap();
    assert!(
        cache
            .find_event(event_id!("$bundled-edit"))
            .await
            .unwrap()
            .is_none()
    );
    let current = room
        .resolve_cached_message(event_id!("$bundled-root"))
        .await
        .unwrap()
        .expect("rendered root must have verifiable current content");
    assert_eq!(
        current.attachment_filename.as_deref(),
        Some("bundled.pdf"),
        "search must verify the same replacement the real SDK timeline renders"
    );
    let messages =
        super::super::actor::TimelineActor::search_index_messages_for_item(rid.as_str(), &item);
    assert_eq!(messages.len(), 2);
    let session = MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().unwrap().to_string(),
            device_id: client.device_id().unwrap().to_string(),
            authentication_method: SessionAuthenticationMethod::Unknown,
        },
    );
    let (actions, _action_rx) = mpsc::channel(32);
    let (events, mut event_rx) = broadcast::channel(32);
    let handle = crate::search::SearchActor::spawn(
        std::sync::Arc::new(session),
        actions,
        events,
        crate::account_work::AccountWorkScheduler::default(),
    );
    let command = |sequence| SearchCommand::Attachments {
        request_id: RequestId {
            connection_id: RuntimeConnectionId(7),
            sequence,
        },
        scope: AttachmentScope::Account,
        filter: AttachmentFilter::default(),
        sort: AttachmentSort::NewestFirst,
    };
    assert!(
        handle
            .send_query_command(
                command(1),
                Some(SearchCrawlerSettings {
                    speed: koushi_state::SearchCrawlerSpeed::Paused,
                    include_filenames: true,
                    ..Default::default()
                })
            )
            .await
    );
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while !matches!(
            event_rx.recv().await.unwrap(),
            CoreEvent::Search(SearchEvent::AttachmentsResults { .. })
        ) {}
    })
    .await
    .unwrap();
    for message in messages {
        handle.index_sender().send(message).await.unwrap();
    }
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while !matches!(
            event_rx.recv().await.unwrap(),
            CoreEvent::Search(SearchEvent::IndexUpdated { .. })
        ) {}
    })
    .await
    .unwrap();
    assert!(handle.send_command(command(2)).await);
    let results = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if let CoreEvent::Search(SearchEvent::AttachmentsResults {
                request_id,
                results,
            }) = event_rx.recv().await.unwrap()
                && request_id.sequence == 2
            {
                break results;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(
        results
            .iter()
            .map(|r| r.filename.as_str())
            .collect::<Vec<_>>(),
        ["bundled.pdf"]
    );
    assert!(handle.shutdown().await);
}

async fn check_reopening_edit(with_reply: bool) {
    use futures_util::StreamExt;
    use koushi_protocol::{AccountKey, TimelineKey};
    use matrix_sdk::{
        ruma::{event_id, room_id, user_id},
        test_utils::mocks::MatrixMockServer,
    };
    use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
    use matrix_sdk_ui::timeline::TimelineFocus;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!edit:example.test");
    let room = server.sync_joined_room(&client, room_id).await;
    let timeline = super::super::relay::koushi_timeline_builder(
        &room,
        TimelineFocus::Live {
            hide_threaded_events: false,
        },
    )
    .build()
    .await
    .unwrap();
    let (mut items, mut updates) = timeline.subscribe().await;
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@alice:example.test"));
    let original_id = event_id!("$original:example.test");
    let key = TimelineKey::room(AccountKey("test".into()), room_id.as_str());
    let reply = factory
        .text_msg("reply")
        .in_thread(original_id, original_id)
        .into_raw_sync();
    let mut roots = crate::threads_list::ThreadRootProjectionService::default();
    for (revision, body) in [
        "original text @Project",
        "first edited text @Project",
        "second edited text @Project",
    ]
    .into_iter()
    .enumerate()
    {
        let html = body.replace(
            "@Project",
            "<a href=\"https://matrix.to/#/%23project%3Aexample.test\">@Project</a>",
        );
        let event = if revision == 0 {
            let mut original = factory.text_html(body, &html).event_id(original_id);
            if with_reply {
                original =
                    original.with_bundled_thread_summary(reply.clone().cast_unchecked(), 1, false);
            }
            original.into_raw_sync()
        } else {
            factory
                .text_msg(format!("* {body}"))
                .edit(
                    original_id,
                    MessageType::Text(TextMessageEventContent::html(body, &html)).into(),
                )
                .into_raw_sync()
        };
        let mut room_update = JoinedRoomBuilder::new(room_id).add_timeline_event(event);
        if with_reply && revision == 0 {
            room_update = room_update.add_timeline_event(reply.clone());
        }
        server.sync_room(&client, room_update).await;
        let projected = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                if let Some(item) = items.iter().find(|item| {
                    item.as_event().is_some_and(|e| {
                        e.event_id() == Some(original_id)
                            && e.content().as_message().is_some_and(|m| m.body() == body)
                    })
                }) {
                    return super::sdk_item_to_timeline_item(
                        &key,
                        item,
                        Some(user_id!("@alice:example.test")),
                    );
                }
                for diff in updates.next().await.unwrap() {
                    diff.apply(&mut items);
                }
            }
        })
        .await
        .expect("SDK projects revision");
        assert_eq!(
            projected
                .actions
                .editable_document
                .as_ref()
                .unwrap()
                .plain_body(),
            body,
            "reopening revision {revision} must retain the saved edit"
        );
        if with_reply {
            assert_eq!(projected.thread_summary.as_ref().unwrap().reply_count, 1);
            roots.seed_canonical_root(room_id.as_str(), &projected);
            assert_eq!(
                roots
                    .root_item(room_id.as_str(), original_id.as_str())
                    .unwrap()
                    .actions
                    .editable_document
                    .as_ref()
                    .unwrap()
                    .plain_body(),
                body
            );
        }
    }
}

#[test]
fn canonical_alias_housekeeping_has_no_conversation_body() {
    let projection = state_event_notice_projection("m.room.canonical_alias");
    assert!(
        projection.body.is_none(),
        "routine alias state must not produce an unsupported row"
    );
    assert!(projection.notice_i18n.is_none());
}

#[test]
fn malformed_encryption_is_not_a_success_notice() {
    use matrix_sdk_ui::timeline::TimelineItemContent;
    let content = TimelineItemContent::FailedToParseState {
        event_type: "m.room.encryption".into(),
        state_key: String::new(),
        error: std::sync::Arc::new(serde_json::from_str::<serde_json::Value>("{").unwrap_err()),
    };
    let projection = super::message_projection_from_timeline_content(&content);
    assert_ne!(projection.body.as_deref(), Some("enabled room encryption"));
    assert!(projection.notice_i18n.is_some());
}

fn recoverable_send() -> koushi_protocol::event::TimelineSendState {
    koushi_protocol::event::TimelineSendState::NotSent {
        reason: koushi_protocol::event::TimelineSendFailureReason::Recoverable,
    }
}

/// #1846: a settled row stays settled. Blocking is scoped to requests the room
/// has not sent yet, so a sent or cancelled row is never relabelled.
#[test]
fn settled_send_rows_are_not_blocked_by_a_later_failure() {
    use crate::timeline::test_support::send_row;
    use koushi_protocol::event::TimelineSendState;

    let authority = SendStateAuthority::new(&HashMap::from([
        ("sent".to_owned(), TimelineSendState::Sent),
        ("cancelled".to_owned(), TimelineSendState::Cancelled),
        ("failed".to_owned(), recoverable_send()),
        ("queued".to_owned(), TimelineSendState::Sending),
    ]));
    let mut rows = vec![
        send_row("sent", Some(TimelineSendState::Sent)),
        send_row("cancelled", None),
        send_row("failed", Some(recoverable_send())),
        send_row("queued", Some(TimelineSendState::Sending)),
    ];

    authority.apply_all(&mut rows);

    assert_eq!(rows[0].send_state, Some(TimelineSendState::Sent));
    assert_eq!(rows[1].send_state, Some(TimelineSendState::Cancelled));
    assert_eq!(rows[2].send_state, Some(recoverable_send()));
    assert_eq!(
        rows[3].send_state,
        Some(recoverable_send()),
        "only the unattempted request is blocked"
    );
}

/// #1846: rendering and admission read one derivation on the same input. Over the
/// whole product of (row report x actor record), a row renders `not_sent` exactly
/// when `RetrySend` accepts it — and both sides are handed the same row.
#[test]
fn rendered_not_sent_is_exactly_what_retry_accepts() {
    use koushi_protocol::event::TimelineSendState;

    let reported = [
        None,
        Some(TimelineSendState::Sending),
        Some(recoverable_send()),
        Some(TimelineSendState::NotSent {
            reason: koushi_protocol::event::TimelineSendFailureReason::Unrecoverable,
        }),
        Some(TimelineSendState::Cancelled),
        Some(TimelineSendState::Sent),
    ];
    let recorded = [
        None,
        Some(TimelineSendState::Sending),
        Some(recoverable_send()),
        Some(TimelineSendState::NotSent {
            reason: koushi_protocol::event::TimelineSendFailureReason::Unrecoverable,
        }),
        Some(TimelineSendState::Cancelled),
        Some(TimelineSendState::Sent),
    ];
    // The room's table either holds no recoverable failure or holds one for
    // another request, and either way the judgement must stay the same shape.
    let tables = [
        HashMap::new(),
        HashMap::from([("head".to_owned(), recoverable_send())]),
    ];
    for observed in &reported {
        for record in &recorded {
            for table in &tables {
                let mut statuses = table.clone();
                if let Some(state) = record.clone() {
                    statuses.insert("txn".to_owned(), state);
                }
                let authority = SendStateAuthority::new(&statuses);
                let row = crate::timeline::test_support::send_row("txn", observed.clone());

                let mut rows = vec![row.clone()];
                authority.apply_all(&mut rows);
                let rendered = rows[0].send_state.clone();
                let accepted = retry_admission(&authority, &row).is_ok();

                assert_eq!(
                    rendered,
                    authority.derive(observed.as_ref(), Some("txn")),
                    "the projection renders the derivation (observed={observed:?}, \
                     recorded={record:?})"
                );
                assert_eq!(
                    matches!(rendered, Some(TimelineSendState::NotSent { .. })),
                    accepted,
                    "rendered {rendered:?} but RetrySend accepted={accepted} \
                     (observed={observed:?}, recorded={record:?}, table={table:?})"
                );
            }
        }
    }
}

/// #1846 B2: a manager-owned row the SDK has not bound yet carries only a client
/// transaction id, so the room table has no entry for it and the actor holds no
/// `SendHandle`. It still renders `not_sent` while the room is stopped, and
/// admission must accept exactly that row.
#[test]
fn an_unbound_pending_row_is_accepted_exactly_as_it_renders() {
    use koushi_protocol::event::TimelineSendState;

    let authority =
        SendStateAuthority::new(&HashMap::from([("head".to_owned(), recoverable_send())]));
    let row = crate::timeline::test_support::send_row(
        "client-transaction",
        Some(TimelineSendState::Sending),
    );

    assert_eq!(authority.derive_for_item(&row), Some(recoverable_send()));
    assert!(
        retry_admission(&authority, &row).is_ok(),
        "a rendered Resend must be accepted for a row without an SDK binding"
    );

    let mut rows = vec![row];
    authority.apply_all(&mut rows);
    assert_eq!(rows[0].send_state, Some(recoverable_send()));
}

/// #1851: the send table is rebuilt from the SDK's local echoes when the queue
/// update stream lags. Those echoes cannot express a resolved *recoverable*
/// failure (the SDK records only unrecoverable ones), so the rebuild must not be
/// allowed to put `Sending` back on a row the user can still resend.
#[test]
fn a_table_rebuild_keeps_a_resolved_recoverable_failure() {
    use koushi_protocol::event::{TimelineSendFailureReason, TimelineSendState};

    let unrecoverable = TimelineSendState::NotSent {
        reason: TimelineSendFailureReason::Unrecoverable,
    };
    let previous = HashMap::from([
        // Stopped queue: the actor recorded the transient failure.
        ("kept".to_owned(), recoverable_send()),
        // A row the SDK reports as unrecoverable carries it on its own echo.
        ("echo_wins".to_owned(), unrecoverable.clone()),
        // The echo is gone: the request settled, so there is nothing to keep.
        ("settled".to_owned(), recoverable_send()),
        // The echo reports a newer terminal state.
        ("reported".to_owned(), recoverable_send()),
    ]);
    // What `remember_local_echo` produces: `Sending` for everything a recoverable
    // failure stopped, and only an unrecoverable error on the echo itself.
    let mut rebuilt = HashMap::from([
        ("kept".to_owned(), TimelineSendState::Sending),
        ("echo_wins".to_owned(), TimelineSendState::Sending),
        ("reported".to_owned(), TimelineSendState::Sent),
    ]);

    carry_resolved_send_failures(&mut rebuilt, previous);

    assert_eq!(
        rebuilt.get("kept"),
        Some(&recoverable_send()),
        "the resolved failure survives the rebuild"
    );
    assert_eq!(
        rebuilt.get("echo_wins"),
        Some(&TimelineSendState::Sending),
        "an unrecoverable failure is reported by the echo itself, not carried"
    );
    assert_eq!(
        rebuilt.get("settled"),
        None,
        "a vanished echo is not revived"
    );
    assert_eq!(
        rebuilt.get("reported"),
        Some(&TimelineSendState::Sent),
        "the SDK's newer report wins"
    );
}

/// #2166: with the default settings a deleted message keeps its placeholder
/// row; hiding it is an explicit opt-in.
#[test]
fn redacted_row_is_visible_by_default_and_hidden_only_when_opted_in() {
    let mut redacted = timeline_item("$redacted:test", None, "@alice:test", false);
    redacted.is_redacted = true;
    let default_hide = koushi_state::DisplaySettings::default().hide_redacted;

    assert!(
        !super::timeline_item_is_hidden(&redacted, default_hide, false, true),
        "default settings keep the placeholder"
    );
    assert!(
        super::timeline_item_is_hidden(&redacted, true, false, true),
        "hide_redacted = true hides it"
    );
}

#[test]
fn live_receipt_summary_omits_ignored_readers_from_list_and_count() {
    let receipt = |user: &str, ts| LiveReadReceipt {
        user_id: user.to_owned(),
        display_name: None,
        original_display_label: String::new(),
        avatar: None,
        timestamp_ms: Some(ts),
    };
    let ignored = std::collections::BTreeSet::from(["@bad:example.invalid".to_owned()]);
    let summaries = super::compact_live_receipt_summaries(
        vec![LiveEventReceipts {
            event_id: "$event:example.invalid".into(),
            receipts: vec![
                receipt("@bad:example.invalid", 30),
                receipt("@good:example.invalid", 20),
            ],
        }],
        None,
        &ignored,
    );
    assert_eq!(summaries[0].total_count, 1);
    assert_eq!(summaries[0].readers.len(), 1);
    assert_eq!(summaries[0].readers[0].user_id, "@good:example.invalid");
}

/// #2515: the timeline-backed Activity row and the thread-root title read
/// `eligible_activity_preview`; the spoiler the room row hides stays hidden.
#[test]
fn activity_preview_hides_spoiler_spans() {
    let body = "The best answer came from Dana.";
    let msgtype = MessageType::Text(
        matrix_sdk::ruma::events::room::message::TextMessageEventContent::html(
            body,
            "The best answer came from <span data-mx-spoiler>Dana</span>.",
        ),
    );
    let projection = message_projection_from_msgtype(&msgtype, body);
    let mut item = timeline_item(
        "$reply:example.test",
        Some(body),
        "@bob:example.test",
        false,
    );
    item.formatted = projection.formatted;
    item.spoiler_spans = projection.spoiler_spans;

    assert_eq!(
        eligible_activity_preview(&item).as_deref(),
        Some("The best answer came from █████.")
    );

    let raw_plain_body = "The best answer came from ||Dana||.";
    let plain_msgtype = MessageType::Text(
        matrix_sdk::ruma::events::room::message::TextMessageEventContent::plain(raw_plain_body),
    );
    let projection = message_projection_from_msgtype(&plain_msgtype, raw_plain_body);
    let rendered_plain_body = projection.body.as_deref().expect("projected plain body");
    let mut plain_item = timeline_item(
        "$plain-reply:example.test",
        Some(rendered_plain_body),
        "@bob:example.test",
        false,
    );
    plain_item.formatted = projection.formatted;
    plain_item.spoiler_spans = projection.spoiler_spans;
    assert_eq!(
        eligible_activity_preview(&plain_item).as_deref(),
        Some("The best answer came from █████.")
    );
}

#[tokio::test]
async fn link_preview_projection_distinguishes_too_large_from_network_failure() {
    use std::sync::Arc;
    use std::time::Duration;

    use koushi_protocol::event::{CoreEvent, TimelineDiff, TimelineEvent};
    use koushi_protocol::ids::{AccountKey, TimelineKey};
    use koushi_sdk::MatrixClientSession;
    use koushi_state::{SessionAuthenticationMethod, SessionInfo};
    use matrix_sdk::ruma::{event_id, room_id};
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk_test::{JoinedRoomBuilder, User, event_factory::EventFactory};
    use matrix_sdk_ui::timeline::TimelineFocus;
    use tokio::sync::{broadcast, mpsc};
    use wiremock::{
        Mock, ResponseTemplate,
        matchers::{method, path, query_param},
    };

    use super::super::actor::{TimelineActor, TimelineActorMessage};
    use super::super::relay::koushi_timeline_builder;
    use super::super::test_support::live_tail_test_manager;
    use crate::link_preview::LinkPreviewContext;
    use crate::media_download::MEDIA_DOWNLOAD_LINK_PREVIEW_METADATA_MAX_BYTES;

    let server = MatrixMockServer::new().await;
    let client = server
        .client_builder()
        .logged_in_with_token("synthetic".into(), User::Alice.into(), "SYNTHETIC".into())
        .build()
        .await;
    let room_id = room_id!("!preview-projection:example.invalid");
    let room = server.sync_joined_room(&client, room_id).await;
    let factory = EventFactory::new().room(room_id).sender(User::Alice);
    let oversized_url = "https://example.invalid/oversized";
    let network_url = "https://example.invalid/network-fail";
    let message_event_id = "$preview-urls:example.invalid";

    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(
                factory
                    .text_msg(format!("{oversized_url} {network_url}"))
                    .event_id(event_id!("$preview-urls:example.invalid")),
            ),
        )
        .await;

    Mock::given(method("GET"))
        .and(path("/_matrix/media/v3/preview_url"))
        .and(query_param("url", oversized_url))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            vec![b'x'; (MEDIA_DOWNLOAD_LINK_PREVIEW_METADATA_MAX_BYTES + 1) as usize],
            "application/json",
        ))
        .mount(server.server())
        .await;
    Mock::given(method("GET"))
        .and(path("/_matrix/media/v3/preview_url"))
        .and(query_param("url", network_url))
        .respond_with(ResponseTemplate::new(502))
        .mount(server.server())
        .await;

    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: false,
            },
        )
        .build()
        .await
        .expect("live timeline"),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: server.uri(),
            user_id: User::Alice.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey(User::Alice.to_string()), room_id.to_string());
    let mut manager = live_tail_test_manager(Default::default());
    let (action_tx, _actions) = mpsc::channel(256);
    manager.action_tx = action_tx;
    manager.event_tx = broadcast::channel(256).0;
    let mut events = manager.event_tx.subscribe();
    let actor_generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let preview_context = LinkPreviewContext {
        unencrypted_global_enabled: true,
        encrypted_global_enabled: true,
        room_enabled: Some(true),
        room_overrides: std::collections::BTreeMap::from([(room_id.to_string(), true)]),
        ..Default::default()
    };
    let actor = TimelineActor::spawn_unclaimed(
        key.clone(),
        Arc::clone(&timeline),
        session,
        fake_rid(1),
        false,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        None,
        preview_context,
        manager.account_work.clone(),
        manager.thread_root_projection_service.clone(),
        false,
        true,
        manager.timeline_actor_generations.clone(),
        actor_generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;

    let mut manager_rx = std::mem::replace(&mut manager.msg_rx, mpsc::channel(1).1);
    let drain = crate::executor::spawn(async move {
        let _manager = manager;
        while manager_rx.recv().await.is_some() {}
    });

    // Wait for initial projection to publish both URLs as Pending.
    let initial_previews = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let Ok(event) = events.recv().await else {
                continue;
            };
            let CoreEvent::Timeline(TimelineEvent::InitialItems { items, .. }) = event else {
                continue;
            };
            if let Some(item) = items.into_iter().find(|item| {
                matches!(&item.id, TimelineItemId::Event { event_id } if event_id == message_event_id)
            }) && let Some(previews) = item.link_previews
            {
                break previews;
            }
        }
    })
    .await
    .expect("initial timeline item with pending link previews");
    assert_eq!(initial_previews.len(), 2);
    assert!(
        initial_previews
            .iter()
            .all(|preview| preview.state == LinkPreviewState::Pending)
    );

    // Trigger link preview fetch through the timeline actor projection path.
    actor
        .tx
        .send(TimelineActorMessage::LoadLinkPreviews {
            request_id: fake_rid(2),
            event_id: message_event_id.to_owned(),
        })
        .await
        .expect("send LoadLinkPreviews");

    let mut seen_events = Vec::new();
    let settled_previews = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let Ok(event) = events.recv().await else {
                continue;
            };
            seen_events.push(format!("{event:?}"));
            let CoreEvent::Timeline(TimelineEvent::ItemsUpdated { diffs, .. }) = event else {
                continue;
            };
            for diff in diffs {
                let items_in_diff: Vec<_> = match diff {
                    TimelineDiff::Set { item, .. } => vec![item],
                    TimelineDiff::Reset { items } => items,
                    _ => continue,
                };
                for item in items_in_diff {
                    if !matches!(&item.id, TimelineItemId::Event { event_id } if event_id == message_event_id)
                    {
                        continue;
                    }
                    let Some(previews) = item.link_previews else {
                        continue;
                    };
                    if previews.iter().all(|preview| {
                        !matches!(
                            preview.state,
                            LinkPreviewState::Pending | LinkPreviewState::Loading
                        )
                    }) {
                        return previews;
                    }
                }
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("settled link preview projection update; seen={seen_events:?}"));

    drain.abort();

    let oversized = settled_previews
        .iter()
        .find(|preview| preview.url == oversized_url)
        .expect("oversized url preview");
    let network = settled_previews
        .iter()
        .find(|preview| preview.url == network_url)
        .expect("network url preview");

    assert_eq!(oversized.state, LinkPreviewState::TooLarge);
    assert_eq!(network.state, LinkPreviewState::Failed);
    assert_ne!(oversized.state, network.state);
}
