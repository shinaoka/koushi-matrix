//! #2771: own captionless media messages can receive a caption later without
//! losing their attachment.

use std::time::Duration;

use futures_util::StreamExt;
use koushi_protocol::{AccountKey, TimelineKey};
use koushi_state::{ComposerDocument, ComposerFormattingOptions};
use matrix_sdk::room::edit::EditedContent;
use matrix_sdk::ruma::events::AnyMessageLikeEventContent;
use matrix_sdk::ruma::events::room::message::RoomMessageEventContent;
use matrix_sdk::ruma::{EventId, event_id, room_id, user_id};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use matrix_sdk_test::{JoinedRoomBuilder, User, event_factory::EventFactory};
use matrix_sdk_ui::timeline::TimelineFocus;
use serde_json::{Value, json};

use super::edited_document_content_for_edit_target;

fn media_content_value(msgtype: &str, encrypted: bool, filename: &str) -> Value {
    let source = if encrypted {
        json!({
            "file": {
                "url": format!("mxc://example.test/{msgtype}-encrypted"),
                "key": {
                    "kty": "oct",
                    "key_ops": ["decrypt", "encrypt"],
                    "alg": "A256CTR",
                    "k": "b50ACIv6LMn9AfMCFD1POJI_UAFWIclxAN1kWrEO2X8",
                    "ext": true
                },
                "iv": "AK1wyzigZtQAAAABAAAAKA",
                "hashes": { "sha256": "/NogKqW5bz/m8xHgFiH5haFGjCNVmUIPLzfvOhHdrxY" },
                "v": "v2"
            }
        })
    } else {
        json!({ "url": format!("mxc://example.test/{msgtype}-plain") })
    };
    let mut content = json!({
        "msgtype": msgtype,
        "body": filename,
        "filename": filename,
        "info": { "mimetype": "application/octet-stream", "size": 42 }
    });
    content
        .as_object_mut()
        .expect("content object")
        .extend(source.as_object().expect("source object").clone());
    content
}

fn media_content(msgtype: &str, encrypted: bool, filename: &str) -> RoomMessageEventContent {
    serde_json::from_value(media_content_value(msgtype, encrypted, filename))
        .expect("media room message content")
}

#[tokio::test]
async fn captionless_media_is_editable_only_for_own_event_backed_live_items() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!captionless-edit:example.test");
    let room = server.sync_joined_room(&client, room_id).await;
    let own = user_id!("@alice:example.test");
    let other = user_id!("@bob:example.test");
    let factory = EventFactory::new().room(room_id);
    let key = TimelineKey::room(AccountKey(own.to_string()), room_id.as_str());

    let mut events = Vec::new();
    let mut own_media_ids = Vec::new();
    for msgtype in ["m.image", "m.video", "m.audio", "m.file"] {
        for encrypted in [false, true] {
            let id = EventId::parse(format!(
                "$own-{}-{}:example.test",
                msgtype.replace('.', "-"),
                if encrypted { "encrypted" } else { "plain" }
            ))
            .expect("event id");
            events.push(
                factory
                    .event(media_content(msgtype, encrypted, "attachment.bin"))
                    .sender(own)
                    .event_id(id.clone())
                    .into_raw_sync(),
            );
            own_media_ids.push(id);
        }
    }

    let other_id = event_id!("$other-captionless:example.test");
    events.push(
        factory
            .event(media_content("m.image", false, "other.png"))
            .sender(other)
            .event_id(other_id)
            .into_raw_sync(),
    );
    let redacted_id = event_id!("$redacted-captionless:example.test");
    events.push(
        factory
            .redacted(
                own,
                matrix_sdk::ruma::events::room::message::RedactedRoomMessageEventContent::new(),
            )
            .sender(own)
            .event_id(redacted_id)
            .into_raw_sync(),
    );
    let poll_id = event_id!("$own-poll:example.test");
    events.push(
        factory
            .poll_start("poll fallback", "Question?", vec!["A", "B"])
            .sender(own)
            .event_id(poll_id)
            .into_raw_sync(),
    );

    let mut joined = JoinedRoomBuilder::new(room_id);
    for event in events {
        joined = joined.add_timeline_event(event);
    }
    server.sync_room(&client, joined).await;

    let timeline = super::super::relay::koushi_timeline_builder(
        &room,
        TimelineFocus::Live {
            hide_threaded_events: false,
        },
    )
    .build()
    .await
    .expect("live timeline");
    let (mut items, mut updates) = timeline.subscribe().await;
    let expected = own_media_ids
        .iter()
        .map(|id| id.to_string())
        .chain([
            other_id.to_string(),
            redacted_id.to_string(),
            poll_id.to_string(),
        ])
        .collect::<Vec<_>>();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if expected.iter().all(|id| {
                items.iter().any(|item| {
                    item.as_event()
                        .and_then(|event| event.event_id())
                        .is_some_and(|event_id| event_id.as_str() == id)
                })
            }) {
                return;
            }
            for diff in updates.next().await.expect("timeline update") {
                diff.apply(&mut items);
            }
        }
    })
    .await
    .expect("all fixture events projected");

    let projected = |id: &EventId| {
        let item = items
            .iter()
            .find(|item| {
                item.as_event()
                    .and_then(|event| event.event_id())
                    .is_some_and(|event_id| event_id == id)
            })
            .expect("projected event");
        super::sdk_item_to_timeline_item(&key, item, Some(own))
    };

    for id in &own_media_ids {
        let item = projected(id);
        assert!(
            item.can_edit,
            "{id}: own captionless media must be editable"
        );
        assert!(
            item.body.is_none(),
            "{id}: captionless media has no body to prefill"
        );
        assert!(
            item.actions.editable_document.is_none(),
            "{id}: edit box opens empty rather than with the filename"
        );
        assert!(item.media.is_some(), "{id}: media projection is present");
    }
    assert!(
        !projected(other_id).can_edit,
        "other people's captionless media stays non-editable"
    );
    assert!(
        !projected(redacted_id).can_edit,
        "redacted media stays non-editable"
    );
    assert!(
        !projected(poll_id).can_edit,
        "non-media without an editable body stays non-editable"
    );
}

#[tokio::test]
async fn adding_caption_to_captionless_media_preserves_the_attachment() {
    let server = MatrixMockServer::new().await;
    let client = server
        .client_builder()
        .logged_in_with_token("synthetic".into(), User::Alice.into(), "SYNTHETIC".into())
        .build()
        .await;
    let room_id = room_id!("!captionless-attachment:example.test");
    let room = server.sync_joined_room(&client, room_id).await;
    let factory = EventFactory::new().room(room_id).sender(User::Alice);

    let mut fixtures = Vec::new();
    let mut joined = JoinedRoomBuilder::new(room_id);
    for msgtype in ["m.image", "m.video", "m.audio", "m.file"] {
        for encrypted in [false, true] {
            let filename = format!(
                "attachment-{}-{}.bin",
                msgtype.replace('.', "-"),
                if encrypted { "encrypted" } else { "plain" }
            );
            let id = EventId::parse(format!(
                "$attachment-{}-{}:example.test",
                msgtype.replace('.', "-"),
                if encrypted { "encrypted" } else { "plain" }
            ))
            .expect("event id");
            let original = media_content_value(msgtype, encrypted, &filename);
            let content = media_content(msgtype, encrypted, &filename);
            joined = joined
                .add_timeline_event(factory.event(content).event_id(id.clone()).into_raw_sync());
            fixtures.push((id, msgtype, encrypted, filename, original));
        }
    }
    server.sync_room(&client, joined).await;

    for (id, msgtype, encrypted, filename, original) in fixtures {
        let content = media_content(msgtype, encrypted, &filename);
        let edited = edited_document_content_for_edit_target(
            Some(&content.msgtype),
            &ComposerDocument::from_plain_text("added caption"),
            ComposerFormattingOptions::default(),
        );
        assert!(matches!(edited, EditedContent::MediaCaption { .. }), "{id}");
        let event = room
            .make_edit_event(&id, edited)
            .await
            .unwrap_or_else(|error| panic!("{id}: make edit event failed: {error}"));
        let AnyMessageLikeEventContent::RoomMessage(message) = event else {
            panic!("{id}: expected a room message edit");
        };
        let Some(matrix_sdk::ruma::events::room::message::Relation::Replacement(replacement)) =
            message.relates_to
        else {
            panic!("{id}: expected a replacement relation");
        };
        assert_eq!(replacement.event_id, id);
        let saved = serde_json::to_value(&replacement.new_content.msgtype)
            .expect("serialize edited msgtype");
        assert_eq!(saved["msgtype"], msgtype, "{id}");
        assert_eq!(saved["body"], "added caption", "{id}");
        assert_eq!(saved["filename"], filename, "{id}");
        assert_eq!(saved["info"], original["info"], "{id}");
        if encrypted {
            assert_eq!(saved["file"], original["file"], "{id}");
            assert!(saved.get("url").is_none(), "{id}");
        } else {
            assert_eq!(saved["url"], original["url"], "{id}");
            assert!(saved.get("file").is_none(), "{id}");
        }
    }
}
