use std::sync::atomic::{AtomicUsize, Ordering};

use super::{
    CORE_EVENT_NAME, ForwarderLagDisposition, STATE_UPDATE_EVENT_NAME,
    forwarded_webview_events_for_core_event, forwarded_webview_events_for_lag_resync,
    forwarder_lag_disposition, serialize_core_event,
};

#[test]
fn timeline_items_updated_forwarding_emits_core_event_name_and_all_diffs() {
    use koushi_protocol::{
        AccountKey, CoreEvent, TimelineBatchId, TimelineDiff, TimelineEvent, TimelineGeneration,
        TimelineKey,
    };
    use serde_json::json;

    let timeline_items_count = AtomicUsize::new(500);
    let diffs = (0..1000)
        .map(|index| TimelineDiff::Remove { index })
        .collect::<Vec<_>>();
    let event = CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
        key: TimelineKey::room(
            AccountKey("@u:example.test".to_owned()),
            "!room:example.test",
        ),
        generation: TimelineGeneration(7),
        batch_id: TimelineBatchId(13),
        diffs,
    });

    let forwarded = forwarded_webview_events_for_core_event(&event, &timeline_items_count);

    assert_eq!(timeline_items_count.load(Ordering::Relaxed), 0);
    assert_eq!(forwarded.len(), 1);
    assert_eq!(forwarded[0].event_name, CORE_EVENT_NAME);
    assert_eq!(forwarded[0].payload["kind"], json!("Timeline"));
    let diffs = forwarded[0].payload["event"]["ItemsUpdated"]["diffs"]
        .as_array()
        .expect("timeline diffs should serialize as an array");
    assert_eq!(diffs.len(), 1000);
    assert_eq!(diffs[0], json!({ "Remove": { "index": 0 } }));
    assert_eq!(diffs[999], json!({ "Remove": { "index": 999 } }));
}
#[test]
fn scheduled_sends_list_forwarded_delta_covers_open_closed_and_omission() {
    use koushi_core::build_state_delta;
    use koushi_protocol::CoreEvent;
    use koushi_state::{
        AppState, ScheduledSendCapability, ScheduledSendHandle, ScheduledSendItem,
        ScheduledSendsListState, ScheduledSendsScope,
    };
    use serde_json::json;

    let timeline_items_count = AtomicUsize::new(0);
    let item = ScheduledSendItem {
        scheduled_id: "sched-1".to_owned(),
        room_id: "!room:example.invalid".to_owned(),
        thread_root_event_id: Some("$thread-root:example.invalid".to_owned()),
        body: "synthetic scheduled body".to_owned(),
        document: None,
        send_at_ms: 1_900_000_000_000,
        handle: ScheduledSendHandle::Server {
            delay_id: "delay-1".to_owned(),
        },
        is_dispatching: false,
    };
    let open = ScheduledSendsListState::Open {
        scope: ScheduledSendsScope::Home,
        capability: ScheduledSendCapability::ServerDelayedEvents,
        items: vec![item.clone()],
    };

    // Closed -> Open replacement.
    let previous = AppState::default();
    let mut next = previous.clone();
    next.scheduled_sends_list = open.clone();
    let delta = build_state_delta(1, &previous, &next).expect("open delta");
    let forwarded = forwarded_webview_events_for_core_event(
        &CoreEvent::StateDelta(delta),
        &timeline_items_count,
    );
    let open_slice = &forwarded[0].payload["changed"]["state"]["ui"]["scheduled_sends_list"];
    assert_eq!(open_slice["kind"], json!("open"));
    assert_eq!(open_slice["scope"]["kind"], json!("home"));
    assert_eq!(open_slice["capability"], json!("serverDelayedEvents"));
    assert_eq!(open_slice["items"][0]["scheduled_id"], json!("sched-1"));
    assert_eq!(
        open_slice["items"][0]["thread_root_event_id"],
        json!("$thread-root:example.invalid")
    );

    // Open -> explicit Closed replacement.
    let previous = next.clone();
    let mut next = previous.clone();
    next.scheduled_sends_list = ScheduledSendsListState::Closed;
    let delta = build_state_delta(2, &previous, &next).expect("closed delta");
    let forwarded = forwarded_webview_events_for_core_event(
        &CoreEvent::StateDelta(delta),
        &timeline_items_count,
    );
    assert!(
        forwarded[0].payload["changed"]["state"]["ui"]
            .get("scheduled_sends_list")
            .is_some(),
        "an explicit close must reach the forwarded delta"
    );
    assert_eq!(
        forwarded[0].payload["changed"]["state"]["ui"]["scheduled_sends_list"],
        json!({ "kind": "closed" })
    );

    // Unchanged slice stays out of the delta even when another UI field changes.
    let previous = AppState {
        scheduled_sends_list: open.clone(),
        ..AppState::default()
    };
    let mut next = previous.clone();
    next.navigation.active_room_id = Some("!other:example.invalid".to_owned());
    let delta = build_state_delta(3, &previous, &next).expect("navigation delta");
    let forwarded = forwarded_webview_events_for_core_event(
        &CoreEvent::StateDelta(delta),
        &timeline_items_count,
    );
    assert!(
        forwarded[0].payload["changed"]["state"]["ui"]
            .get("scheduled_sends_list")
            .is_none(),
        "an unchanged scheduled-sends slice must be omitted from the delta"
    );
}

#[test]
fn state_delta_forwarding_emits_core_event_changed_slices() {
    use koushi_core::build_state_delta;
    use koushi_protocol::CoreEvent;
    use koushi_state::{AppState, SearchCrawlerRoomState};
    use serde_json::json;

    let timeline_items_count = AtomicUsize::new(17);
    let previous = AppState::default();
    let mut next = previous.clone();
    next.navigation.active_room_id = Some("!selected:example.invalid".to_owned());
    next.navigation.active_space_id = Some("!space:example.invalid".to_owned());
    next.search_crawler.rooms.insert(
        "!crawler:example.invalid".to_owned(),
        SearchCrawlerRoomState::Queued,
    );
    let delta = build_state_delta(1, &previous, &next).expect("delta");
    let forwarded = forwarded_webview_events_for_core_event(
        &CoreEvent::StateDelta(delta),
        &timeline_items_count,
    );

    assert_eq!(timeline_items_count.load(Ordering::Relaxed), 17);
    assert_eq!(forwarded.len(), 1);
    assert_eq!(forwarded[0].event_name, STATE_UPDATE_EVENT_NAME);
    assert_eq!(forwarded[0].payload["protocol_version"], json!(1));
    assert_eq!(forwarded[0].payload["kind"], json!("delta"));
    assert_eq!(forwarded[0].payload["generation"], json!(1));
    assert_eq!(
        forwarded[0].payload["changed"]["state"]["domain"]["search_crawler_rooms_by_id"]["!crawler:example.invalid"]
            ["kind"],
        json!("queued")
    );
    assert_eq!(
        forwarded[0].payload["changed"]["state"]["ui"]["navigation"]["active_room_id"],
        json!("!selected:example.invalid")
    );
    assert_eq!(
        forwarded[0].payload["changed"]["state"]["ui"]["navigation"]["active_space_id"],
        json!("!space:example.invalid")
    );
}
#[test]
fn session_state_delta_forwarding_is_one_state_update_without_generic_duplicate() {
    use koushi_core::build_state_delta;
    use koushi_protocol::CoreEvent;
    use koushi_state::{AppState, ProvisionalPhase, SessionInfo, SessionState};
    use serde_json::json;

    let timeline_items_count = AtomicUsize::new(17);
    let previous = AppState {
        session: SessionState::Provisional {
            info: SessionInfo {
                homeserver: "https://example.test".to_owned(),
                user_id: "@u:example.test".to_owned(),
                device_id: "DEV".to_owned(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            },
            phase: ProvisionalPhase::CheckingTrust,
        },
        ..Default::default()
    };
    let mut next = previous.clone();
    next.session = SessionState::Provisional {
        info: SessionInfo {
            homeserver: "https://example.test".to_owned(),
            user_id: "@u:example.test".to_owned(),
            device_id: "DEV".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
        phase: ProvisionalPhase::DiscoveringMethods,
    };
    let delta = build_state_delta(1, &previous, &next).expect("session delta");

    let forwarded = forwarded_webview_events_for_core_event(
        &CoreEvent::StateDelta(delta),
        &timeline_items_count,
    );

    assert_eq!(forwarded.len(), 1);
    assert_eq!(forwarded[0].event_name, STATE_UPDATE_EVENT_NAME);
    assert_eq!(forwarded[0].payload["protocol_version"], json!(1));
    assert_eq!(forwarded[0].payload["kind"], json!("delta"));
    assert_eq!(
        forwarded[0].payload["changed"]["state"]["domain"]["session"]["phase"]["kind"],
        json!("discoveringMethods")
    );
}
#[test]
fn lag_resync_forwarding_emits_exact_snapshot_then_typed_resync_marker() {
    use koushi_protocol::state_update::VersionedAppStateSnapshot;
    use koushi_state::AppState;
    use serde_json::json;

    let forwarded = forwarded_webview_events_for_lag_resync(&VersionedAppStateSnapshot {
        generation: 42,
        state: AppState::default(),
    });

    assert_eq!(forwarded.len(), 2);
    assert_eq!(forwarded[0].event_name, STATE_UPDATE_EVENT_NAME);
    assert_eq!(forwarded[0].payload["protocol_version"], json!(1));
    assert_eq!(forwarded[0].payload["kind"], json!("snapshot"));
    assert_eq!(forwarded[0].payload["generation"], json!(42));
    assert_eq!(forwarded[0].payload["reason"], json!("lag"));
    assert_eq!(
        forwarded[0].payload["snapshot"]["state_generation"],
        json!(42)
    );
    assert_eq!(forwarded[1].event_name, CORE_EVENT_NAME);
    assert_eq!(forwarded[1].payload, json!({ "kind": "ResyncMarker" }));
}
#[test]
fn forwarder_lag_disposition_replays_positive_lag_and_stops_on_zero_sentinel() {
    assert_eq!(
        forwarder_lag_disposition(koushi_core::EventStreamLag { skipped: 1 }),
        ForwarderLagDisposition::ResyncAndReplay
    );
    assert_eq!(
        forwarder_lag_disposition(koushi_core::EventStreamLag { skipped: 0 }),
        ForwarderLagDisposition::ResyncAndStop
    );
}
/// Wire-format contract test: pins the serialized JSON shapes the React
/// layer types against (apps/desktop/src/domain/coreEvents.ts). Serde
/// enums are externally tagged: struct variants serialize as
/// {"Variant":{..}}, unit variants as "Variant". If this test changes,
/// coreEvents.ts and coreEvents.generated.json must change with it.
#[test]
fn core_event_wire_format_matches_checked_in_contract_artifact() {
    use koushi_core::build_state_delta;
    use koushi_protocol::{
        AccountKey, CoreEvent, TimelineDiff, TimelineKey,
        event::{
            AccountEvent, ActivityEvent, CjkTextPolicyEvent, E2eeTrustEvent,
            EventCacheFailureReasonClass, EventCacheSubscribeStatus, IntentNoOpReason,
            IntentOutcome, LinkPreview, LinkPreviewImage, LinkPreviewState, LiveSignalsEvent,
            LocalEncryptionEvent, MarkdownDocumentVersion, NativeAttentionEvent,
            PaginationDirection, PaginationState, ReactionGroup, RoomEvent, RoomKeyRequestStage,
            RoomKeyRequestStateDto, RoomKeyRequestWithheldCode, SearchEvent, SyncEvent,
            ThreadSummaryDto, ThreadsListEvent, TimelineCodeBlock, TimelineDisplayKind,
            TimelineDisplayLabelUpdate, TimelineDisplayMetadata, TimelineEvent,
            TimelineFormattedBody, TimelineGapId, TimelineGapPosition, TimelineItem,
            TimelineItemId, TimelineMedia, TimelineMediaKind, TimelineMediaSource,
            TimelineMediaThumbnail, TimelineMegolmSessionReason, TimelineMessageActions,
            TimelineMessageKind, TimelineMessageSource, TimelineNavigationSnapshot,
            TimelinePendingSendTransaction, TimelineResyncReason, TimelineSendFailureReason,
            TimelineSendState, TimelineSpoilerSpan, TimelineUnreadPosition,
        },
        failure::{CoreFailure, TimelineFailureKind},
        ids::{RequestId, RuntimeConnectionId, TimelineBatchId, TimelineGeneration},
    };
    use koushi_state::{
        ActivityRow, ActivityStream, ActivityTab, AppState, AttachmentKind, AttachmentResult,
        AvatarThumbnailState, ComposerDocument, ComposerInline, CurrentSessionBackupState,
        CurrentSessionStatusDetails, CurrentSessionStatusState, CurrentSessionSyncState,
        DeviceCleanupOfferReason, DeviceCleanupState, DirectoryPreviewJoinability,
        DirectoryPreviewMembership, DirectoryQuery, DirectoryRoomPreview, DirectoryRoomSummary,
        IdentityResetAuthType, IdentityResetState, JapaneseCatalogProfile, LocalEncryptionHealth,
        MediaTransferProgress, MentionTarget, NativeAttentionCapabilities,
        NativeAttentionCapability, NativeAttentionSummary, OwnIdentityVerification, PresenceKind,
        ReplyQuote, ReplyQuoteCodeBlock, ReplyQuoteFormattedBody, ReplyQuoteState,
        RoomHistoryVisibility, RoomJoinRule, RoomMemberRole, RoomModerationAction,
        RoomPermissionFacts, RoomSettingsSnapshot, RoomTagKind, SasEmoji, SearchCrawlerFailureKind,
        SearchCrawlerRoomState, SessionAuthenticationMethod, SubmissionId, UserTrustState,
        VerificationFlowState, VerificationTarget,
    };
    use serde_json::json;

    let request_id = RequestId {
        connection_id: RuntimeConnectionId(3),
        sequence: 7,
    };
    let key = TimelineKey::room(AccountKey("@u:example.test".to_owned()), "!r:example.test");
    let item = TimelineItem {
        request_state: Some(RoomKeyRequestStateDto {
            stage: RoomKeyRequestStage::Withheld,
            withheld_code: Some(RoomKeyRequestWithheldCode::Unavailable),
        }),
        id: TimelineItemId::Event {
            event_id: "$e1".to_owned(),
        },
        sender: Some("@u:example.test".to_owned()),
        sender_label: None,
        sender_avatar: None,
        body: Some("hello".to_owned()),
        notice_i18n: None,
        notice_category: None,
        message_kind: TimelineMessageKind::Emote,
        spoiler_spans: vec![TimelineSpoilerSpan {
            start_utf16: 0,
            end_utf16: 5,
            reason: Some("fixture".to_owned()),
        }],
        timestamp_ms: Some(123),
        in_reply_to_event_id: None,
        formatted: Some(TimelineFormattedBody {
            html:
                "<strong>hello</strong><pre><code class=\"language-rust\">fn main() {}</code></pre>"
                    .to_owned(),
            plain_text: "hellofn main() {}".to_owned(),
            code_blocks: vec![TimelineCodeBlock {
                language: Some("rust".to_owned()),
                body: "fn main() {}".to_owned(),
            }],
        }),
        reply_quote: None,
        thread_root: None,
        thread_summary: Some(ThreadSummaryDto {
            latest_preview_formulas: Vec::new(),
            reply_count: 2,
            unread_count: 0,
            latest_event_id: Some("$thread-reply:example.test".to_owned()),
            latest_sender: Some("@thread:example.test".to_owned()),
            latest_sender_label: None,
            latest_body_preview: Some("thread reply".to_owned()),
            latest_timestamp_ms: Some(124),
        }),
        media: None,
        poll: None,
        link_previews: None,
        remote_gifs: Vec::new(),
        link_ranges: Vec::new(),
        mentioned_user_ids: vec!["@mentioned:example.test".to_owned()],
        mentions_room: false,
        reactions: vec![ReactionGroup {
            key: "👍".to_owned(),
            count: 2,
            reacted_by_me: true,
            my_reaction_event_id: Some("$reaction:test".to_owned()),
            sender_preview: vec![koushi_core::ReactionSender {
                user_id: "@u:example.test".to_owned(),
                display_label: Some("Test User".to_owned()),
            }],
        }],
        can_react: true,
        is_redacted: false,
        is_hidden: false,
        can_redact: true,
        is_edited: true,
        can_edit: true,
        actions: TimelineMessageActions {
            can_copy: true,
            can_forward: true,
            can_reply: true,
            can_pin: true,
            can_permalink: true,
            can_view_source: true,
            permalink: Some("https://matrix.to/#/!r%3Aexample.test/%24e1".to_owned()),
            editable_document: Some(ComposerDocument::new(vec![
                ComposerInline::Text {
                    text: "Hello ".into(),
                },
                ComposerInline::Mention {
                    target: MentionTarget::User {
                        user_id: "@mention:example.test".into(),
                        display_label: "Mention User".into(),
                    },
                    display_label: "Mention User".into(),
                },
            ])),
        },
        send_state: None,
        unable_to_decrypt: None,
        display_metadata: Some(TimelineDisplayMetadata {
            row_id: "$e1".to_owned(),
            kind: TimelineDisplayKind::ThreadRoot,
            content_event_id: Some("$e1".to_owned()),
            activity_event_id: Some("$e1".to_owned()),
            display_timestamp_ms: Some(123),
            group_count: 1,
            group_position: 0,
            group_id: None,
        }),
    };
    let media_item = TimelineItem {
        request_state: None,
        id: TimelineItemId::Event {
            event_id: "$media1".to_owned(),
        },
        sender: Some("@u:example.test".to_owned()),
        sender_label: None,
        sender_avatar: None,
        body: Some("caption".to_owned()),
        notice_i18n: None,
        notice_category: None,
        message_kind: Default::default(),
        spoiler_spans: Vec::new(),
        timestamp_ms: Some(456),
        in_reply_to_event_id: None,
        formatted: None,
        reply_quote: None,
        thread_root: None,
        thread_summary: None,
        media: Some(TimelineMedia {
            source_revision: 0,
            kind: TimelineMediaKind::Image,
            filename: "fixture.png".to_owned(),
            source: TimelineMediaSource {
                mxc_uri: "mxc://example.test/media".to_owned(),
                encrypted: true,
                encryption_version: Some("v2".to_owned()),
            },
            mimetype: Some("image/png".to_owned()),
            size: Some(68),
            width: Some(2),
            height: Some(2),
            thumbnail: Some(TimelineMediaThumbnail {
                source: TimelineMediaSource {
                    mxc_uri: "mxc://example.test/thumb".to_owned(),
                    encrypted: false,
                    encryption_version: None,
                },
                mimetype: Some("image/png".to_owned()),
                size: Some(32),
                width: Some(1),
                height: Some(1),
            }),
            document_version: None,
        }),
        poll: None,
        link_previews: None,
        remote_gifs: Vec::new(),
        link_ranges: Vec::new(),
        mentioned_user_ids: Vec::new(),
        mentions_room: false,
        reactions: Vec::new(),
        can_react: true,
        is_redacted: false,
        is_hidden: false,
        can_redact: true,
        is_edited: false,
        can_edit: false,
        actions: TimelineMessageActions {
            can_copy: true,
            can_forward: true,
            can_reply: true,
            can_pin: true,
            can_permalink: true,
            can_view_source: true,
            permalink: Some("https://matrix.to/#/!r%3Aexample.test/%24media1".to_owned()),
            editable_document: None,
        },
        send_state: None,
        unable_to_decrypt: None,
        display_metadata: None,
    };
    let versioned_markdown_item = TimelineItem {
        request_state: None,
        id: TimelineItemId::Event {
            event_id: "$md2".to_owned(),
        },
        sender: Some("@u:example.test".to_owned()),
        sender_label: None,
        sender_avatar: None,
        body: Some("plan.md".to_owned()),
        notice_i18n: None,
        notice_category: None,
        message_kind: Default::default(),
        spoiler_spans: Vec::new(),
        timestamp_ms: Some(457),
        in_reply_to_event_id: Some("$md1".to_owned()),
        formatted: None,
        reply_quote: None,
        thread_root: Some("$md1".to_owned()),
        thread_summary: None,
        media: Some(TimelineMedia {
            source_revision: 0,
            kind: TimelineMediaKind::File,
            filename: "plan.md".to_owned(),
            source: TimelineMediaSource {
                mxc_uri: "mxc://example.test/plan-v2".to_owned(),
                encrypted: false,
                encryption_version: None,
            },
            mimetype: Some("text/markdown".to_owned()),
            size: Some(128),
            width: None,
            height: None,
            thumbnail: None,
            document_version: Some(MarkdownDocumentVersion {
                version: 2,
                previous_event_id: Some("$md1".to_owned()),
            }),
        }),
        poll: None,
        link_previews: None,
        remote_gifs: Vec::new(),
        link_ranges: Vec::new(),
        mentioned_user_ids: Vec::new(),
        mentions_room: false,
        reactions: Vec::new(),
        can_react: true,
        is_redacted: false,
        is_hidden: false,
        can_redact: true,
        is_edited: false,
        can_edit: false,
        actions: TimelineMessageActions::default(),
        send_state: None,
        unable_to_decrypt: None,
        display_metadata: None,
    };
    let send_state_item = TimelineItem {
        request_state: None,
        id: TimelineItemId::Transaction {
            transaction_id: "txn-not-sent".to_owned(),
        },
        sender: Some("@u:example.test".to_owned()),
        sender_label: None,
        sender_avatar: None,
        body: Some("queued".to_owned()),
        notice_i18n: None,
        notice_category: None,
        message_kind: Default::default(),
        spoiler_spans: Vec::new(),
        timestamp_ms: Some(789),
        in_reply_to_event_id: None,
        formatted: None,
        reply_quote: None,
        thread_root: None,
        thread_summary: None,
        media: None,
        poll: None,
        link_previews: None,
        remote_gifs: Vec::new(),
        link_ranges: Vec::new(),
        mentioned_user_ids: Vec::new(),
        mentions_room: false,
        reactions: Vec::new(),
        can_react: false,
        is_redacted: false,
        is_hidden: false,
        can_redact: false,
        is_edited: false,
        can_edit: false,
        actions: TimelineMessageActions::default(),
        send_state: Some(TimelineSendState::NotSent {
            reason: TimelineSendFailureReason::Recoverable,
        }),
        unable_to_decrypt: None,
        display_metadata: None,
    };
    let reply_quote_item = TimelineItem {
        request_state: None,
        id: TimelineItemId::Event {
            event_id: "$reply1".to_owned(),
        },
        sender: Some("@u:example.test".to_owned()),
        sender_label: None,
        sender_avatar: None,
        body: Some("reply body".to_owned()),
        notice_i18n: None,
        notice_category: None,
        message_kind: Default::default(),
        spoiler_spans: Vec::new(),
        timestamp_ms: Some(987),
        in_reply_to_event_id: Some("$root1".to_owned()),
        formatted: None,
        reply_quote: Some(ReplyQuote {
            event_id: "$root1".to_owned(),
            sender: Some("@other:example.test".to_owned()),
            sender_label: None,
            body_preview: Some("quoted preview".to_owned()),
            mentioned_user_ids: vec!["@quoted:example.test".to_owned()],
            media: Some(koushi_state::ReplyQuoteMedia {
                kind: koushi_state::ReplyQuoteMediaKind::Image,
                animated: false,
                width: Some(640),
                height: Some(480),
                has_thumbnail_source: false,
                source_revision: 7,
            }),
            permalink: None,
            can_open: false,
            formatted: Some(ReplyQuoteFormattedBody {
                html: "<p>quoted <strong>preview</strong></p><pre><code class=\"language-rust\">fn main() {}</code></pre>".to_owned(),
                plain_text: "quoted previewfn main() {}".to_owned(),
                code_blocks: vec![ReplyQuoteCodeBlock {
                    language: Some("rust".to_owned()),
                    body: "fn main() {}".to_owned(),
                }],
            }),
            state: ReplyQuoteState::Ready,
        }),
        thread_root: None,
        thread_summary: None,
        media: None,
        poll: None,
        link_previews: None,
        remote_gifs: Vec::new(),
        link_ranges: Vec::new(),
        mentioned_user_ids: Vec::new(),
        mentions_room: false,
        reactions: Vec::new(),
        can_react: true,
        is_redacted: false,
        is_hidden: false,
        can_redact: true,
        is_edited: false,
        can_edit: false,
        actions: TimelineMessageActions {
            can_copy: true,
            can_forward: true,
            can_reply: true,
            can_pin: true,
            can_permalink: true,
            can_view_source: true,
            permalink: Some("https://matrix.to/#/!r%3Aexample.test/%24reply1".to_owned()),
            editable_document: None,
        },
        send_state: None,
        unable_to_decrypt: None,
        display_metadata: None,
    };
    let link_preview_item = TimelineItem {
        request_state: None,
        id: TimelineItemId::Event {
            event_id: "$linkpreview1".to_owned(),
        },
        sender: Some("@u:example.test".to_owned()),
        sender_label: None,
        sender_avatar: None,
        body: Some("Check out https://example.invalid/page".to_owned()),
        notice_i18n: None,
        notice_category: None,
        message_kind: Default::default(),
        spoiler_spans: Vec::new(),
        timestamp_ms: Some(1111),
        in_reply_to_event_id: None,
        formatted: None,
        reply_quote: None,
        thread_root: None,
        thread_summary: None,
        media: None,
        poll: None,
        link_previews: Some(vec![LinkPreview {
            url: "https://example.invalid/page".to_owned(),
            title: Some("Example Page".to_owned()),
            description: Some("A synthetic fixture page.".to_owned()),
            image: Some(LinkPreviewImage {
                source: TimelineMediaSource {
                    mxc_uri: "mxc://example.invalid/preview-image".to_owned(),
                    encrypted: false,
                    encryption_version: None,
                },
                width: Some(1200),
                height: Some(630),
                thumbnail: AvatarThumbnailState::Ready {
                    source_ref: "link-preview/0123456789abcdef".to_owned(),
                    width: Some(600),
                    height: Some(315),
                    mime_type: Some("image/png".to_owned()),
                },
            }),
            state: LinkPreviewState::Ready,
        }]),
        remote_gifs: vec![koushi_protocol::event::TimelineRemoteGif {
            url: "https://media.giphy.com/media/fixture123/giphy.gif".to_owned(),
            provider: koushi_state::GifProviderKind::Giphy,
            standalone: false,
        }],
        link_ranges: Vec::new(),
        mentioned_user_ids: Vec::new(),
        mentions_room: false,
        reactions: Vec::new(),
        can_react: true,
        is_redacted: false,
        is_hidden: false,
        can_redact: true,
        is_edited: false,
        can_edit: false,
        actions: TimelineMessageActions {
            can_copy: true,
            can_forward: true,
            can_reply: true,
            can_pin: true,
            can_permalink: true,
            can_view_source: true,
            permalink: Some("https://matrix.to/#/!r%3Aexample.test/%24linkpreview1".to_owned()),
            editable_document: None,
        },
        send_state: None,
        unable_to_decrypt: None,
        display_metadata: None,
    };

    // InitialItems envelope + payload
    let initial = serialize_core_event(&CoreEvent::Timeline(TimelineEvent::InitialItems {
        request_id: Some(request_id),
        cause_request_id: Some(request_id),
        key: key.clone(),
        actor_generation: 1,
        generation: TimelineGeneration(1),
        items: vec![
            item.clone(),
            TimelineItem {
                notice_i18n: Some(koushi_protocol::event::TimelineNoticeI18n {
                    key: koushi_protocol::event::TimelineNoticeI18nKey::RoomUpgraded,
                    old_name: None,
                    new_name: None,
                    value: Some("Synthetic topic".to_owned()),
                    replacement_room_id: Some("!replacement:example.test".to_owned()),
                }),
                ..item.clone()
            },
        ]
        .into_iter()
        .chain(
            [
                koushi_protocol::event::TimelineNoticeI18nKey::ProfileDisplayNameChanged,
                koushi_protocol::event::TimelineNoticeI18nKey::ProfileAvatarChanged,
                koushi_protocol::event::TimelineNoticeI18nKey::ProfileDisplayNameAndAvatarChanged,
                koushi_protocol::event::TimelineNoticeI18nKey::ProfileUpdated,
            ]
            .into_iter()
            .map(|key| TimelineItem {
                message_kind: koushi_protocol::event::TimelineMessageKind::Notice,
                notice_i18n: Some(koushi_protocol::event::TimelineNoticeI18n {
                    key,
                    old_name: None,
                    new_name: None,
                    value: None,
                    replacement_room_id: None,
                }),
                ..item.clone()
            }),
        )
        .collect(),
    }))
    .expect("timeline events serialize");
    assert_eq!(initial["kind"], json!("Timeline"));
    let payload = &initial["event"]["InitialItems"];
    assert_eq!(
        payload["request_id"],
        json!({ "connection_id": 3, "sequence": 7 })
    );
    assert_eq!(
        payload["cause_request_id"],
        json!({ "connection_id": 3, "sequence": 7 })
    );
    assert_eq!(
        payload["key"],
        json!({
                "account_key": "@u:example.test",
                "kind": { "Room": { "room_id": "!r:example.test" } }
        })
    );
    assert_eq!(payload["generation"], json!(1));
    assert_eq!(
        payload["items"][0],
        json!({
                "id": { "Event": { "event_id": "$e1" } },
                "sender": "@u:example.test",
                "request_state": { "stage": "withheld", "withheldCode": "unavailable" },
                "sender_label": null,
                "body": "hello",
                "message_kind": "emote",
                "spoiler_spans": [
                {
                        "start_utf16": 0,
                        "end_utf16": 5,
                        "reason": "fixture"
                }
            ],
                "timestamp_ms": 123,
                "in_reply_to_event_id": null,
                "formatted": {
                    "html": "<strong>hello</strong><pre><code class=\"language-rust\">fn main() {}</code></pre>",
                    "plain_text": "hellofn main() {}",
                    "code_blocks": [
                    {
                            "language": "rust",
                            "body": "fn main() {}"
                    }
                ]
            },
                "thread_root": null,
                "thread_summary": {
                    "reply_count": 2,
                    "unread_count": 0,
                    "latest_event_id": "$thread-reply:example.test",
                    "latest_sender": "@thread:example.test",
                    "latest_sender_label": null,
                    "latest_body_preview": "thread reply",
                    "latest_timestamp_ms": 124
            },
                "can_react": true,
                "is_redacted": false,
                "is_hidden": false,
                "can_redact": true,
                "is_edited": true,
                "can_edit": true,
                "mentioned_user_ids": ["@mentioned:example.test"],
                "mentions_room": false,
                "display_metadata": {
                    "row_id": "$e1",
                    "kind": { "kind": "threadRoot" },
                    "content_event_id": "$e1",
                    "activity_event_id": "$e1",
                    "display_timestamp_ms": 123
            },
                "actions": {
                    "can_copy": true,
                    "can_forward": true,
                    "can_reply": true,
                    "can_pin": true,
                    "can_permalink": true,
                    "can_view_source": true,
                    "permalink": "https://matrix.to/#/!r%3Aexample.test/%24e1",
                    "editable_document": {
                        "version": 2,
                        "inlines": [
                        { "kind": "text", "text": "Hello " },
                        {
                                "kind": "mention",
                                "target": {
                                    "kind": "user",
                                    "user_id": "@mention:example.test",
                                    "display_label": "Mention User"
                            },
                                "display_label": "Mention User"
                        }
                    ]
                }
            },
                "reactions": [
                {
                        "key": "👍",
                        "count": 2,
                        "reacted_by_me": true,
                        "my_reaction_event_id": "$reaction:test",
                        "sender_preview": [
                        {
                                "user_id": "@u:example.test",
                                "display_label": "Test User"
                        }
                    ]
                }
            ]
        })
    );

    // ItemsUpdated: diffs are externally tagged; unit variants are strings
    let updated = serialize_core_event(&CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
        key: key.clone(),
        generation: TimelineGeneration(1),
        batch_id: TimelineBatchId(9),
        diffs: vec![
            TimelineDiff::PushFront { item: item.clone() },
            TimelineDiff::Remove { index: 2 },
            TimelineDiff::Clear,
        ],
    }))
    .expect("serialize");
    let diffs = &updated["event"]["ItemsUpdated"]["diffs"];
    assert!(diffs[0]["PushFront"]["item"]["id"]["Event"]["event_id"] == json!("$e1"));
    assert_eq!(diffs[1], json!({ "Remove": { "index": 2 } }));
    assert_eq!(diffs[2], json!("Clear"));
    assert_eq!(updated["event"]["ItemsUpdated"]["batch_id"], json!(9));

    let media_initial = serialize_core_event(&CoreEvent::Timeline(TimelineEvent::InitialItems {
        request_id: Some(request_id),
        cause_request_id: None,
        key: key.clone(),
        actor_generation: 2,
        generation: TimelineGeneration(2),
        items: vec![media_item, versioned_markdown_item],
    }))
    .expect("serialize media initial items");
    assert_eq!(
        media_initial["event"]["InitialItems"]["items"][0]["media"],
        json!({
                "kind": "Image",
                "source_revision": 0,
                "filename": "fixture.png",
                "source": {
                    "mxc_uri": "mxc://example.test/media",
                    "encrypted": true,
                    "encryption_version": "v2"
            },
                "mimetype": "image/png",
                "size": 68,
                "width": 2,
                "height": 2,
                "thumbnail": {
                    "source": {
                        "mxc_uri": "mxc://example.test/thumb",
                        "encrypted": false,
                        "encryption_version": null
                },
                    "mimetype": "image/png",
                    "size": 32,
                    "width": 1,
                    "height": 1
            }
        })
    );
    assert_eq!(
        media_initial["event"]["InitialItems"]["items"][1]["media"]["document_version"],
        json!({
            "version": 2,
            "previous_event_id": "$md1"
        })
    );

    let send_state_initial =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::InitialItems {
            request_id: Some(request_id),
            cause_request_id: None,
            key: key.clone(),
            actor_generation: 3,
            generation: TimelineGeneration(3),
            items: vec![send_state_item],
        }))
        .expect("serialize send-state initial items");
    assert_eq!(
        send_state_initial["event"]["InitialItems"]["items"][0]["send_state"],
        json!({
                "kind": "notSent",
                "reason": "recoverable"
        })
    );

    let reply_quote_initial =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::InitialItems {
            request_id: Some(request_id),
            cause_request_id: None,
            key: key.clone(),
            actor_generation: 4,
            generation: TimelineGeneration(4),
            items: vec![reply_quote_item],
        }))
        .expect("serialize reply quote initial items");
    assert_eq!(
        reply_quote_initial["event"]["InitialItems"]["items"][0]["reply_quote"],
        json!({
                "event_id": "$root1",
                "sender": "@other:example.test",
                "sender_label": null,
                "body_preview": "quoted preview",
                "mentioned_user_ids": [
                    "@quoted:example.test"
                ],
                "media": {
                    "kind": "image",
                    "animated": false,
                    "width": 640,
                    "height": 480,
                    "has_thumbnail_source": false,
                    "source_revision": 7
                },
                "can_open": false,
                "formatted": {
                    "html": "<p>quoted <strong>preview</strong></p><pre><code class=\"language-rust\">fn main() {}</code></pre>",
                    "plain_text": "quoted previewfn main() {}",
                    "code_blocks": [
                    {
                            "language": "rust",
                            "body": "fn main() {}"
                    }
                ]
            },
                "state": "ready"
        })
    );

    let link_preview_initial =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::InitialItems {
            request_id: Some(request_id),
            cause_request_id: None,
            key: key.clone(),
            actor_generation: 5,
            generation: TimelineGeneration(5),
            items: vec![link_preview_item],
        }))
        .expect("serialize link preview initial items");
    assert_eq!(
        link_preview_initial["event"]["InitialItems"]["items"][0]["link_previews"],
        json!([
            {
                    "url": "https://example.invalid/page",
                    "title": "Example Page",
                    "description": "A synthetic fixture page.",
                    "image": {
                        "source": {
                            "mxc_uri": "mxc://example.invalid/preview-image",
                            "encrypted": false,
                            "encryption_version": null
                    },
                        "width": 1200,
                        "height": 630,
                        "thumbnail": {
                            "kind": "ready",
                            "source_ref": "link-preview/0123456789abcdef",
                            "width": 600,
                            "height": 315,
                            "mime_type": "image/png"
                    }
                },
                    "state": "ready"
            }
        ])
    );

    let media_upload_progress =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::MediaUploadProgress {
            request_id: Some(request_id),
            key: key.clone(),
            transaction_id: "txn-media".to_owned(),
            index: 0,
            progress: MediaTransferProgress {
                current: 1,
                total: 2,
            },
            source: Some(TimelineMediaSource {
                mxc_uri: "mxc://example.test/media".to_owned(),
                encrypted: false,
                encryption_version: None,
            }),
        }))
        .expect("serialize media upload progress");

    let media_send_queued =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::MediaSendQueued {
            request_id,
            key: key.clone(),
            transaction_id: "txn-media".to_owned(),
        }))
        .expect("serialize media queue admission");

    let media_download_progress =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::MediaDownloadProgress {
            request_id,
            key: key.clone(),
            event_id: "$media1".to_owned(),
            progress: MediaTransferProgress {
                current: 0,
                total: 68,
            },
        }))
        .expect("serialize media download progress");

    let media_download_completed = serialize_core_event(&CoreEvent::Timeline(
        TimelineEvent::MediaDownloadCompleted {
            request_id,
            key: key.clone(),
            event_id: "$media1".to_owned(),
            source_ref: "download/1234567890123456/6543210987654321".to_owned(),
            byte_count: 68,
            mimetype: Some("image/png".to_owned()),
            width: Some(2),
            height: Some(2),
        },
    ))
    .expect("serialize media download completion");

    let media_download_failed =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::MediaDownloadFailed {
            request_id,
            key: key.clone(),
            event_id: "$media1".to_owned(),
            kind: TimelineFailureKind::Sdk,
        }))
        .expect("serialize media download failure");

    let message_source_loaded =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::MessageSourceLoaded {
            request_id,
            key: key.clone(),
            source: Box::new(TimelineMessageSource {
                event_id: "$e1".to_owned(),
                sender: Some("@u:example.test".to_owned()),
                timestamp_ms: Some(123),
                body: Some("hello".to_owned()),
                in_reply_to_event_id: None,
                thread_root: None,
                is_redacted: false,
                is_edited: true,
                has_media: false,
                megolm_session_fingerprint: Some("AbCdEfGhIjKl".to_owned()),
                megolm_message_index: Some(2),
                megolm_session_rotation_reason: Some(TimelineMegolmSessionReason::ExpiredTime),
                original_json: None,
            }),
        }))
        .expect("serialize message source loaded");
    let message_forwarded =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::MessageForwarded {
            request_id,
            key: key.clone(),
            destination_room_id: "!destination:example.test".to_owned(),
            transaction_id: "txn-forward".to_owned(),
            event_id: "$forwarded1".to_owned(),
        }))
        .expect("serialize message forwarded");

    // PaginationStateChanged: unit states are strings, Failed is tagged
    let pagination = serialize_core_event(&CoreEvent::Timeline(
        TimelineEvent::PaginationStateChanged {
            request_id: None,
            key: key.clone(),
            direction: PaginationDirection::Backward,
            state: PaginationState::EndReached,
            prepend_expected: Some(false),
        },
    ))
    .expect("serialize");
    let pagination = &pagination["event"]["PaginationStateChanged"];
    assert_eq!(pagination["request_id"], json!(null));
    assert_eq!(pagination["direction"], json!("Backward"));
    assert_eq!(pagination["state"], json!("EndReached"));
    assert_eq!(pagination["prepend_expected"], json!(false));

    // ResyncRequired reason is a string
    let resync = serialize_core_event(&CoreEvent::Timeline(TimelineEvent::ResyncRequired {
        key: key.clone(),
        reason: TimelineResyncReason::QueueOverflow,
    }))
    .expect("serialize");
    assert_eq!(
        resync["event"]["ResyncRequired"]["reason"],
        json!("QueueOverflow")
    );

    let navigation_updated =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::NavigationUpdated {
            key: key.clone(),
            snapshot: Box::new(TimelineNavigationSnapshot {
                display_window: None,
                pending_send_transactions: vec![TimelinePendingSendTransaction {
                    transaction_id: "t-failed".to_owned(),
                    send_state: TimelineSendState::NotSent {
                        reason: TimelineSendFailureReason::Recoverable,
                    },
                }],
                read_marker_event_id: Some("$read:example.test".to_owned()),
                read_marker_display_event_id: Some("$read:example.test".to_owned()),
                first_unread_event_id: Some("$unread:example.test".to_owned()),
                first_unread_display_event_id: Some("$unread:example.test".to_owned()),
                local_viewed_event_id: Some("$read:example.test".to_owned()),
                server_confirmed_read_event_id: Some("$read:example.test".to_owned()),
                read_state_sync: koushi_core::TimelineReadStateSync::Synced,
                unread_event_count: 2,
                unread_position: TimelineUnreadPosition::BelowViewport,
                newer_event_count: 3,
                can_jump_to_bottom: true,
            }),
        }))
        .expect("serialize navigation update event");
    assert_eq!(
        navigation_updated["event"]["NavigationUpdated"]["snapshot"]["unread_position"],
        json!("belowViewport")
    );

    let gap_positions_updated =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::GapPositionsUpdated {
            key: key.clone(),
            actor_generation: 3,
            generation: 4,
            positions: vec![TimelineGapPosition {
                id: TimelineGapId {
                    topology_revision: 14_695_981_039_346_656_037,
                    ordinal: 0,
                },
                before_item_index: 2,
            }],
        }))
        .expect("serialize gap positions update event");
    let gap_repair_released =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::GapRepairReleased {
            key: key.clone(),
            actor_generation: 3,
            generation: 5,
        }))
        .expect("serialize gap repair release event");

    let display_labels_updated =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::DisplayLabelsUpdated {
            labels: vec![TimelineDisplayLabelUpdate {
                user_id: "@u:example.test".to_owned(),
                room_id: None,
                display_label: "User Alias".to_owned(),
            }],
        }))
        .expect("serialize display label update event");
    assert_eq!(
        display_labels_updated["event"]["DisplayLabelsUpdated"]["labels"][0],
        json!({
                "user_id": "@u:example.test",
                "display_label": "User Alias"
        })
    );
    let display_policy_updated =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::DisplayPolicyUpdated {
            hide_redacted: true,
            show_room_and_member_changes: true,
        }))
        .expect("serialize display policy update event");
    assert_eq!(
        display_policy_updated["event"]["DisplayPolicyUpdated"]["hide_redacted"],
        json!(true)
    );

    let poll_item = TimelineItem {
        id: TimelineItemId::Event {
            event_id: "$poll-start:example.test".to_owned(),
        },
        sender: Some("@u:example.test".to_owned()),
        sender_label: Some("User".to_owned()),
        sender_avatar: None,
        body: Some("Synthetic poll question?".to_owned()),
        notice_i18n: None,
        notice_category: None,
        message_kind: TimelineMessageKind::Text,
        spoiler_spans: Vec::new(),
        timestamp_ms: Some(1_760_000_000_000),
        in_reply_to_event_id: None,
        formatted: None,
        reply_quote: None,
        thread_root: None,
        thread_summary: None,
        media: None,
        poll: Some(koushi_state::TimelinePoll {
            question: "Synthetic poll question?".to_owned(),
            kind: koushi_state::PollKind::Disclosed,
            max_selections: 1,
            options: vec![
                koushi_state::PollOptionProjection {
                    id: "opt-a".to_owned(),
                    text: "Option A".to_owned(),
                    vote_count: Some(2),
                    voted_by_me: true,
                    is_winner: false,
                },
                koushi_state::PollOptionProjection {
                    id: "opt-b".to_owned(),
                    text: "Option B".to_owned(),
                    vote_count: Some(1),
                    voted_by_me: false,
                    is_winner: false,
                },
            ],
            own_vote_option_ids: vec!["opt-a".to_owned()],
            pending_option_ids: None,
            total_votes: Some(3),
            results_visible: true,
            is_ended: false,
            ended_at_ms: None,
            has_been_edited: false,
            can_vote: true,
            can_end: true,
        }),
        link_previews: None,
        remote_gifs: Vec::new(),
        link_ranges: Vec::new(),
        mentioned_user_ids: Vec::new(),
        mentions_room: false,
        reactions: Vec::new(),
        can_react: true,
        is_redacted: false,
        is_hidden: false,
        can_redact: true,
        is_edited: false,
        can_edit: false,
        unable_to_decrypt: None,
        request_state: None,
        actions: TimelineMessageActions::default(),
        send_state: None,
        display_metadata: None,
    };
    let timeline_initial_poll =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::InitialItems {
            request_id: Some(request_id),
            cause_request_id: Some(request_id),
            key: key.clone(),
            actor_generation: 1,
            generation: TimelineGeneration(1),
            items: vec![poll_item],
        }))
        .expect("serialize poll initial items");
    let timeline_poll_started =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::PollStarted {
            request_id,
            key: key.clone(),
            event_id: "$poll-start:example.test".to_owned(),
        }))
        .expect("serialize poll started");
    let timeline_poll_vote_cast =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::PollVoteCast {
            request_id,
            key: key.clone(),
            poll_event_id: "$poll-start:example.test".to_owned(),
            event_id: "$poll-vote:example.test".to_owned(),
        }))
        .expect("serialize poll vote cast");
    let timeline_poll_ended =
        serialize_core_event(&CoreEvent::Timeline(TimelineEvent::PollEnded {
            request_id,
            key: key.clone(),
            poll_event_id: "$poll-start:example.test".to_owned(),
            event_id: "$poll-end:example.test".to_owned(),
        }))
        .expect("serialize poll ended");
    let operation_failed_poll_already_ended = serialize_core_event(&CoreEvent::OperationFailed {
        request_id,
        failure: CoreFailure::TimelineOperationFailed {
            kind: TimelineFailureKind::PollAlreadyEnded,
        },
    })
    .expect("serialize poll already ended failure");

    // Account events are externally tagged under the Account envelope
    let listed = serialize_core_event(&CoreEvent::Account(AccountEvent::SavedSessionsListed {
        request_id,
        sessions: vec![koushi_state::SessionInfo {
            homeserver: "https://example.test".to_owned(),
            user_id: "@u:example.test".to_owned(),
            device_id: "DEV".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }],
    }))
    .expect("serialize");
    assert_eq!(listed["kind"], json!("Account"));
    assert_eq!(
        listed["event"]["SavedSessionsListed"]["sessions"][0]["device_id"],
        json!("DEV")
    );
    let profile_updated = serialize_core_event(&CoreEvent::Account(AccountEvent::ProfileUpdated {
        request_id,
        account_key: AccountKey("@u:example.test".to_owned()),
    }))
    .expect("serialize profile update event");

    let account_report_completed =
        serialize_core_event(&CoreEvent::Account(AccountEvent::ReportCompleted {
            request_id,
            kind: koushi_protocol::event::ReportKind::User,
        }))
        .expect("serialize account report completed event");
    let account_oidc_authorization_created = serialize_core_event(&CoreEvent::Account(
        AccountEvent::OidcAuthorizationCreated {
            request_id,
            authorization_url: "https://auth.example.test/authorize".to_owned(),
            state: "synthetic-state".to_owned(),
        },
    ))
    .expect("serialize OIDC authorization event");
    let forwarded_oidc = &account_oidc_authorization_created["event"]["OidcAuthorizationCreated"];
    assert_eq!(forwarded_oidc["request_id"], json!(request_id));
    assert!(forwarded_oidc.get("authorization_url").is_none());
    assert!(forwarded_oidc.get("state").is_none());

    let account_saved_messages_updated =
        serialize_core_event(&CoreEvent::Account(AccountEvent::SavedMessagesUpdated {
            request_id,
            account_key: AccountKey("@u:example.test".to_owned()),
            items: vec![koushi_state::SavedMessageItem {
                room_id: "!room:example.invalid".to_owned(),
                event_id: "$saved-1:example.invalid".to_owned(),
                ts: 1_760_000_000_000,
            }],
        }))
        .expect("serialize saved messages updated event");
    assert_eq!(account_saved_messages_updated["kind"], json!("Account"));
    assert_eq!(
        account_saved_messages_updated["event"]["SavedMessagesUpdated"]["items"][0]["event_id"],
        json!("$saved-1:example.invalid")
    );

    let account_image_packs_updated =
        serialize_core_event(&CoreEvent::Account(AccountEvent::ImagePacksUpdated {
            request_id,
            account_key: AccountKey("@u:example.test".to_owned()),
            account_pack: Some(koushi_state::ImagePack {
                scope: koushi_state::ImagePackScope::Account,
                pack: koushi_state::ImagePackInfo {
                    display_name: Some("Fixture Pack".to_owned()),
                    avatar_url: None,
                    attribution: None,
                    usage: vec![koushi_state::ImagePackUsage::Emoticon],
                },
                images: std::collections::BTreeMap::from([(
                    "wave".to_owned(),
                    koushi_state::ImagePackImage {
                        url: "mxc://example.invalid/wave".to_owned(),
                        body: Some("Wave".to_owned()),
                        info: None,
                        usage: vec![
                            koushi_state::ImagePackUsage::Emoticon,
                            koushi_state::ImagePackUsage::Sticker,
                        ],
                    },
                )]),
            }),
            room_packs: std::collections::BTreeMap::new(),
        }))
        .expect("serialize image packs updated event");
    assert_eq!(account_image_packs_updated["kind"], json!("Account"));

    let account_image_pack_exported =
        serialize_core_event(&CoreEvent::Account(AccountEvent::ImagePackExported {
            request_id,
            account_key: AccountKey("@u:example.test".to_owned()),
            scope: koushi_state::ImagePackScope::Account,
            json: "{\"images\":{},\"pack\":{}}".to_owned(),
        }))
        .expect("serialize image pack exported event");
    assert_eq!(account_image_pack_exported["kind"], json!("Account"));

    // OperationFailed: unit failures are strings
    let failed = serialize_core_event(&CoreEvent::OperationFailed {
        request_id,
        failure: CoreFailure::SessionNotFound,
    })
    .expect("serialize");
    assert_eq!(failed["kind"], json!("OperationFailed"));
    assert_eq!(failed["failure"], json!("SessionNotFound"));

    let operation_failed_saved_messages = serialize_core_event(&CoreEvent::OperationFailed {
        request_id,
        failure: CoreFailure::SavedMessagesOperationFailed {
            kind: koushi_state::SavedMessagesFailureKind::NotSaved,
        },
    })
    .expect("serialize saved messages failure event");
    assert_eq!(
        operation_failed_saved_messages["kind"],
        json!("OperationFailed")
    );
    assert_eq!(
        operation_failed_saved_messages["failure"],
        json!({ "SavedMessagesOperationFailed": { "kind": "notSaved" } })
    );

    let operation_failed_image_packs = serialize_core_event(&CoreEvent::OperationFailed {
        request_id,
        failure: CoreFailure::ImagePacksOperationFailed {
            kind: koushi_state::ImagePacksFailureKind::InvalidShortcode,
        },
    })
    .expect("serialize image packs failure event");
    assert_eq!(
        operation_failed_image_packs["kind"],
        json!("OperationFailed")
    );
    assert_eq!(
        operation_failed_image_packs["failure"],
        json!({ "ImagePacksOperationFailed": { "kind": "invalidShortcode" } })
    );

    let history_keys_requested =
        serialize_core_event(&CoreEvent::Room(RoomEvent::HistoryKeysRequested {
            request_id,
            room_id: "!history:example.invalid".to_owned(),
            recipients: 2,
        }))
        .expect("serialize historical key request");
    let room_left = serialize_core_event(&CoreEvent::Room(RoomEvent::RoomLeft {
        request_id,
        room_id: "!r:example.test".to_owned(),
    }))
    .expect("serialize");
    assert_eq!(room_left["kind"], json!("Room"));
    assert_eq!(
        room_left["event"]["RoomLeft"]["room_id"],
        json!("!r:example.test")
    );
    let room_key_request_state_changed =
        serialize_core_event(&CoreEvent::Room(RoomEvent::RoomKeyRequestStateChanged {
            key: key.clone(),
            event_id: "$e1".to_owned(),
            request_id: Some(request_id),
            stage: RoomKeyRequestStage::Withheld,
            withheld_code: Some(RoomKeyRequestWithheldCode::Unavailable),
        }))
        .expect("serialize room key request state changed");
    let composer_slash_command_rejected =
        serialize_core_event(&CoreEvent::Room(RoomEvent::ComposerSlashCommandRejected {
            key: key.clone(),
            request_id,
        }))
        .expect("serialize composer slash command rejection");

    let room_invite_accepted = serialize_core_event(&CoreEvent::Room(RoomEvent::InviteAccepted {
        request_id,
        room_id: "!r:example.test".to_owned(),
    }))
    .expect("serialize");
    let room_invite_declined = serialize_core_event(&CoreEvent::Room(RoomEvent::InviteDeclined {
        request_id,
        room_id: "!r:example.test".to_owned(),
    }))
    .expect("serialize");
    let room_direct_message_started =
        serialize_core_event(&CoreEvent::Room(RoomEvent::DirectMessageStarted {
            request_id,
            room_id: "!dm:example.test".to_owned(),
        }))
        .expect("serialize");
    let room_direct_message_missing =
        serialize_core_event(&CoreEvent::Room(RoomEvent::DirectMessageMissing {
            request_id,
        }))
        .expect("serialize");
    let room_tag_set = serialize_core_event(&CoreEvent::Room(RoomEvent::RoomTagSet {
        request_id,
        room_id: "!r:example.test".to_owned(),
        tag: RoomTagKind::Favourite,
    }))
    .expect("serialize room tag set");
    let room_tag_removed = serialize_core_event(&CoreEvent::Room(RoomEvent::RoomTagRemoved {
        request_id,
        room_id: "!r:example.test".to_owned(),
        tag: RoomTagKind::LowPriority,
    }))
    .expect("serialize room tag removed");
    let room_marked_as_read = serialize_core_event(&CoreEvent::Room(RoomEvent::MarkedAsRead {
        request_id,
        room_id: "!r:example.test".to_owned(),
    }))
    .expect("serialize room marked as read");
    let room_marked_as_unread = serialize_core_event(&CoreEvent::Room(RoomEvent::MarkedAsUnread {
        request_id,
        room_id: "!r:example.test".to_owned(),
        unread: true,
    }))
    .expect("serialize room marked as unread");
    let room_report_completed =
        serialize_core_event(&CoreEvent::Room(RoomEvent::ReportCompleted {
            request_id,
            kind: koushi_protocol::event::ReportKind::Event,
        }))
        .expect("serialize room report completed event");
    let sync_started = serialize_core_event(&CoreEvent::Sync(SyncEvent::Started {
        request_id: Some(request_id),
    }))
    .expect("serialize sync started");
    let directory_query_completed =
        serialize_core_event(&CoreEvent::Room(RoomEvent::DirectoryQueryCompleted {
            request_id,
            query: DirectoryQuery {
                term: Some("public".to_owned()),
                server_name: Some("example.test".to_owned()),
                limit: Some(20),
                since: Some("page-2".to_owned()),
            },
            rooms: vec![DirectoryRoomSummary {
                room_id: "!public:example.test".to_owned(),
                canonical_alias: Some("#public:example.test".to_owned()),
                room_type: None,
                name: "Public Room".to_owned(),
                topic: Some("Directory sample".to_owned()),
                avatar_url: None,
                joined_members: 5,
                world_readable: true,
                guest_can_join: false,
            }],
            next_batch: Some("page-3".to_owned()),
        }))
        .expect("serialize directory query completion");
    let directory_preview_loaded =
        serialize_core_event(&CoreEvent::Room(RoomEvent::DirectoryPreviewLoaded {
            request_id,
            room: DirectoryRoomPreview {
                room_id: "!previewed:example.test".to_owned(),
                canonical_alias: Some("#previewed:example.test".to_owned()),
                room_type: Some("m.space".to_owned()),
                name: "Previewed Space".to_owned(),
                topic: Some("Directory preview sample".to_owned()),
                joined_members: 12,
                joinability: DirectoryPreviewJoinability::Restricted,
                membership: DirectoryPreviewMembership::Invited,
            },
        }))
        .expect("serialize room directory preview loaded event");
    let room_settings_snapshot = RoomSettingsSnapshot {
        room_id: "!r:example.test".to_owned(),
        name: Some("Room Settings Sample".to_owned()),
        topic: Some("Private topic sample".to_owned()),
        avatar_url: Some("mxc://example.test/avatar".to_owned()),
        canonical_alias: Some("#private:example.test".to_owned()),
        alternate_aliases: vec!["#private-alt:example.test".to_owned()],
        share_link: Some("https://matrix.to/#/%23private%3Aexample.test".to_owned()),
        join_rule: RoomJoinRule::Invite,
        history_visibility: RoomHistoryVisibility::Shared,
        access: koushi_state::RoomAccessCondition::default(),
        permissions: RoomPermissionFacts {
            can_edit_settings: true,
            can_change_join_rule: true,
            can_change_topic: true,
            can_edit_roles: true,
            can_invite: true,
            can_kick: true,
            can_ban: true,
            can_unban: true,
        },
        members: vec![koushi_state::RoomMemberSummary {
            membership: koushi_state::RoomMemberMembership::Joined,
            user_id: "@member:example.test".to_owned(),
            display_name: Some("Synthetic Member".to_owned()),
            display_label: "Synthetic Member".to_owned(),
            original_display_label: "Synthetic Member".to_owned(),
            avatar_url: Some("mxc://example.test/member-avatar".to_owned()),
            power_level: Some(50),
            role: RoomMemberRole::Moderator,
            role_options: Vec::new(),
            user_trust: Some(UserTrustState::Verified),
        }],
    };
    let room_settings_loaded =
        serialize_core_event(&CoreEvent::Room(RoomEvent::RoomSettingsLoaded {
            request_id,
            settings: room_settings_snapshot.clone(),
        }))
        .expect("serialize room settings loaded");
    let room_setting_updated =
        serialize_core_event(&CoreEvent::Room(RoomEvent::RoomSettingUpdated {
            request_id,
            settings: room_settings_snapshot,
        }))
        .expect("serialize room setting updated");
    let room_member_moderated =
        serialize_core_event(&CoreEvent::Room(RoomEvent::RoomMemberModerated {
            request_id,
            room_id: "!r:example.test".to_owned(),
            target_user_id: "@target:example.test".to_owned(),
            action: RoomModerationAction::Kick,
        }))
        .expect("serialize room member moderated");
    let room_member_role_updated =
        serialize_core_event(&CoreEvent::Room(RoomEvent::RoomMemberRoleUpdated {
            request_id,
            room_id: "!r:example.test".to_owned(),
            target_user_id: "@target:example.test".to_owned(),
            power_level: 50,
        }))
        .expect("serialize room member role updated");
    let space_member_role_update_settled =
        serialize_core_event(&CoreEvent::Room(RoomEvent::SpaceMemberRoleUpdateSettled {
            request_id,
            space_id: "!space:example.test".to_owned(),
            user_id: "@target:example.test".to_owned(),
            generation: 4,
            outcome: koushi_state::SpaceMemberRoleUpdateOutcome::Succeeded,
        }))
        .expect("serialize Space member role update settled");
    assert_eq!(
        room_settings_loaded["event"]["RoomSettingsLoaded"]["settings"]["permissions"]["can_edit_settings"],
        json!(true)
    );
    assert_eq!(
        room_settings_loaded["event"]["RoomSettingsLoaded"]["settings"]["permissions"]["can_edit_roles"],
        json!(true)
    );
    assert_eq!(
        room_settings_loaded["event"]["RoomSettingsLoaded"]["settings"]["members"][0]["role"],
        json!("moderator")
    );
    assert_eq!(
        room_member_moderated["event"]["RoomMemberModerated"]["action"],
        json!("kick")
    );
    assert_eq!(
        room_member_role_updated["event"]["RoomMemberRoleUpdated"]["power_level"],
        json!(50)
    );
    assert_eq!(
        space_member_role_update_settled["event"]["SpaceMemberRoleUpdateSettled"]["outcome"],
        json!("succeeded")
    );

    let e2ee_trust = serialize_core_event(&CoreEvent::E2eeTrust(
        E2eeTrustEvent::VerificationProgress {
            account_key: AccountKey("@u:example.test".to_owned()),
            state: VerificationFlowState::SasPresented {
                request_id: request_id.sequence,
                target: VerificationTarget {
                    user_id: "@other:example.test".to_owned(),
                    device_id: "OTHERDEVICE".to_owned(),
                },
                emojis: vec![SasEmoji {
                    symbol: "🐶".to_owned(),
                    description: "Dog".to_owned(),
                }],
            },
        },
    ))
    .expect("serialize");
    assert_eq!(e2ee_trust["kind"], json!("E2eeTrust"));
    assert_eq!(e2ee_trust["event"]["kind"], json!("verificationProgress"));
    assert_eq!(e2ee_trust["event"]["state"]["kind"], json!("sasPresented"));

    let e2ee_identity_reset = serialize_core_event(&CoreEvent::E2eeTrust(
        E2eeTrustEvent::IdentityResetChanged {
            account_key: AccountKey("@u:example.test".to_owned()),
            state: IdentityResetState::AwaitingAuth {
                request_id: request_id.sequence,
                auth_type: IdentityResetAuthType::Uiaa,
                approval_url: None,
            },
        },
    ))
    .expect("serialize identity reset event");
    assert_eq!(
        e2ee_identity_reset["event"]["kind"],
        json!("identityResetChanged")
    );
    assert_eq!(
        e2ee_identity_reset["event"]["state"]["kind"],
        json!("awaitingAuth")
    );

    let live_presence =
        serialize_core_event(&CoreEvent::LiveSignals(LiveSignalsEvent::PresenceSet {
            request_id,
            presence: PresenceKind::Away,
        }))
        .expect("serialize live presence event");
    assert_eq!(live_presence["event"]["kind"], json!("presenceSet"));

    let activity_opened =
        serialize_core_event(&CoreEvent::Activity(ActivityEvent::Opened { request_id }))
            .expect("serialize activity event");
    assert_eq!(activity_opened["kind"], json!("Activity"));
    assert_eq!(
        activity_opened["event"]["Opened"]["request_id"],
        json!({ "connection_id": 3, "sequence": 7 })
    );
    let activity_snapshot_loaded =
        serialize_core_event(&CoreEvent::Activity(ActivityEvent::SnapshotLoaded {
            request_id,
            active_tab: ActivityTab::Unread,
            recent: ActivityStream {
                rows: vec![ActivityRow {
                    kind: koushi_state::ActivityRowKind::Event,
                    room_id: "!activity-recent:example.test".to_owned(),
                    event_id: Some("$activity-recent:example.test".to_owned()),
                    room_label: "Recent room".to_owned(),
                    sender_label: Some("Recent sender".to_owned()),
                    preview: Some("Recent preview".to_owned()),
                    timestamp_ms: 20,
                    unread: false,
                    highlight: false,
                    ..Default::default()
                }],
                next_batch: Some("recent-next".to_owned()),
                resolution: Default::default(),
            },
            unread: ActivityStream {
                rows: vec![
                    ActivityRow {
                        kind: koushi_state::ActivityRowKind::Event,
                        room_id: "!activity-unread:example.test".to_owned(),
                        event_id: Some("$activity-unread:example.test".to_owned()),
                        room_label: "Unread room".to_owned(),
                        sender_label: Some("Unread sender".to_owned()),
                        preview: Some("Unread preview".to_owned()),
                        timestamp_ms: 10,
                        unread: true,
                        highlight: true,
                        ..Default::default()
                    },
                    ActivityRow::room_unread_placeholder(
                        "!activity-placeholder:example.test".to_owned(),
                        "Placeholder room".to_owned(),
                        9,
                        false,
                    ),
                ],
                next_batch: Some("unread-next".to_owned()),
                resolution: Default::default(),
            },
        }))
        .expect("serialize activity snapshot event");
    assert_eq!(
        activity_snapshot_loaded["event"]["SnapshotLoaded"]["active_tab"],
        json!("unread")
    );
    assert_eq!(
        activity_snapshot_loaded["event"]["SnapshotLoaded"]["unread"]["rows"][0]["highlight"],
        json!(true)
    );
    assert_eq!(
        activity_snapshot_loaded["event"]["SnapshotLoaded"]["unread"]["rows"][1]["kind"],
        json!("roomUnread")
    );
    assert_eq!(
        activity_snapshot_loaded["event"]["SnapshotLoaded"]["unread"]["rows"][1]["event_id"],
        serde_json::Value::Null
    );
    let activity_marked_read =
        serialize_core_event(&CoreEvent::Activity(ActivityEvent::MarkedRead {
            request_id,
            cleared_event_ids: vec!["$activity-unread:example.test".to_owned()],
        }))
        .expect("serialize activity marked-read event");
    let activity_resolution_retried =
        serialize_core_event(&CoreEvent::Activity(ActivityEvent::ResolutionRetried {
            request_id,
            generation: 4,
        }))
        .expect("serialize activity resolution retry event");
    assert_eq!(
        activity_marked_read["event"]["MarkedRead"]["cleared_event_ids"],
        json!(["$activity-unread:example.test"])
    );

    let local_encryption = serialize_core_event(&CoreEvent::LocalEncryption(
        LocalEncryptionEvent::HealthChanged {
            health: LocalEncryptionHealth::Healthy,
        },
    ))
    .expect("serialize local encryption event");
    assert_eq!(local_encryption["event"]["kind"], json!("healthChanged"));
    assert_eq!(local_encryption["event"]["health"], json!("healthy"));

    let local_encryption_event_cache_enabled = serialize_core_event(&CoreEvent::LocalEncryption(
        LocalEncryptionEvent::EventCacheStatus {
            encrypted_store: true,
            subscribed: true,
            subscribe_status: EventCacheSubscribeStatus::AlreadyEnabled,
            reason_class: None,
        },
    ))
    .expect("serialize enabled local encryption event cache status");
    assert_eq!(
        local_encryption_event_cache_enabled["event"]["kind"],
        json!("eventCacheStatus")
    );
    assert_eq!(
        local_encryption_event_cache_enabled["event"]["encrypted_store"],
        json!(true)
    );
    assert_eq!(
        local_encryption_event_cache_enabled["event"]["subscribed"],
        json!(true)
    );
    assert_eq!(
        local_encryption_event_cache_enabled["event"]["subscribe_status"],
        json!("already_enabled")
    );
    assert!(
        local_encryption_event_cache_enabled["event"]
            .get("reason_class")
            .is_none(),
        "success diagnostics should omit the optional failure reason"
    );

    let local_encryption_event_cache_failed = serialize_core_event(&CoreEvent::LocalEncryption(
        LocalEncryptionEvent::EventCacheStatus {
            encrypted_store: true,
            subscribed: false,
            subscribe_status: EventCacheSubscribeStatus::SubscribeFailed,
            reason_class: Some(EventCacheFailureReasonClass::SubscribeFailed),
        },
    ))
    .expect("serialize failed local encryption event cache status");
    assert_eq!(
        local_encryption_event_cache_failed["event"]["subscribe_status"],
        json!("subscribe_failed")
    );
    assert_eq!(
        local_encryption_event_cache_failed["event"]["reason_class"],
        json!("subscribe_failed")
    );

    let native_attention = serialize_core_event(&CoreEvent::NativeAttention(
        NativeAttentionEvent::SummaryUpdated {
            summary: NativeAttentionSummary {
                unread_count: 3,
                highlight_count: 1,
                badge_count: 3,
                alert_id: None,
                alert_room: None,
                candidate: None,
                capabilities: NativeAttentionCapabilities {
                    notifications: NativeAttentionCapability::Available,
                    badge: NativeAttentionCapability::Available,
                    overlay_icon: NativeAttentionCapability::Unknown,
                    sound: NativeAttentionCapability::Unavailable,
                    tray: NativeAttentionCapability::Unknown,
                    activation: NativeAttentionCapability::Available,
                },
            },
        },
    ))
    .expect("serialize native attention event");
    assert_eq!(native_attention["event"]["kind"], json!("summaryUpdated"));
    assert_eq!(
        native_attention["event"]["summary"]["badge_count"],
        json!(3)
    );

    let cjk_text_policy = serialize_core_event(&CoreEvent::CjkTextPolicy(
        CjkTextPolicyEvent::JapaneseCatalogProfileChanged {
            profile: JapaneseCatalogProfile {
                catalog_locale: "ja".to_owned(),
                complete: false,
                missing_message_ids: vec!["settings.title".to_owned()],
            },
        },
    ))
    .expect("serialize cjk text policy event");
    assert_eq!(
        cjk_text_policy["event"]["kind"],
        json!("japaneseCatalogProfileChanged")
    );

    let search_attachments_results =
        serialize_core_event(&CoreEvent::Search(SearchEvent::AttachmentsResults {
            request_id,
            results: vec![AttachmentResult {
                room_id: "!r:example.test".to_owned(),
                event_id: "$f1".to_owned(),
                sender: "@u:example.test".to_owned(),
                sender_label: Some("Test User".to_owned()),
                timestamp_ms: 1,
                kind: AttachmentKind::Image,
                filename: "photo.png".to_owned(),
                mimetype: Some("image/png".to_owned()),
                size: Some(1234),
                source_mxc: "mxc://example.invalid/abc".to_owned(),
                thumbnail_mxc: Some("mxc://example.invalid/abc-thumb".to_owned()),
                thread_root: None,
                encrypted: false,
                encryption_version: None,
                width: None,
                height: None,
                is_edited: false,
            }],
        }))
        .expect("serialize search attachments results event");
    assert_eq!(
        search_attachments_results["event"]["AttachmentsResults"]["results"][0]["kind"],
        json!("image")
    );

    let search_attachments_failed =
        serialize_core_event(&CoreEvent::Search(SearchEvent::AttachmentsFailed {
            request_id,
            message: "index unavailable".to_owned(),
        }))
        .expect("serialize search attachments failed event");
    assert_eq!(
        search_attachments_failed["event"]["AttachmentsFailed"]["message"],
        json!("index unavailable")
    );

    assert!(
        serialize_core_event(&CoreEvent::Search(SearchEvent::IndexUpdated {
            room_id: "!r:example.test".to_owned(),
            event_id: "$indexed:example.test".to_owned(),
        }))
        .is_none(),
        "per-message index updates are internal and must not cross WebView IPC"
    );

    // Search history crawler contract events (#77).
    let search_crawl_progress =
        serialize_core_event(&CoreEvent::Search(SearchEvent::HistoryCrawlProgress {
            room_id: "!r:example.test".to_owned(),
            processed: 100,
            indexed: 42,
        }))
        .expect("serialize history crawl progress event");
    assert_eq!(
        search_crawl_progress["event"]["HistoryCrawlProgress"]["processed"],
        json!(100u64)
    );

    let search_crawl_completed =
        serialize_core_event(&CoreEvent::Search(SearchEvent::HistoryCrawlCompleted {
            room_id: "!r:example.test".to_owned(),
            indexed: 42,
        }))
        .expect("serialize history crawl completed event");
    assert_eq!(
        search_crawl_completed["event"]["HistoryCrawlCompleted"]["indexed"],
        json!(42u64)
    );

    let search_crawl_failed =
        serialize_core_event(&CoreEvent::Search(SearchEvent::HistoryCrawlFailed {
            room_id: "!r:example.test".to_owned(),
            kind: SearchCrawlerFailureKind::Sdk,
        }))
        .expect("serialize history crawl failed event");
    assert_eq!(
        search_crawl_failed["event"]["HistoryCrawlFailed"]["failureKind"],
        json!("sdk")
    );
    // Privacy assertion: no raw error text in the failed event.
    assert!(
        !serde_json::to_string(&search_crawl_failed)
            .unwrap()
            .contains("message"),
        "crawl failure must not carry a raw message field"
    );

    let state_delta_previous = AppState::default();
    let mut state_delta_next = state_delta_previous.clone();
    state_delta_next.session_disclosure_epoch = 42;
    state_delta_next.search_crawler.rooms.insert(
        "!crawler:example.test".to_owned(),
        SearchCrawlerRoomState::Queued,
    );
    state_delta_next.device_cleanup = DeviceCleanupState::Offered {
        reason: DeviceCleanupOfferReason::NoProofMethod,
    };
    state_delta_next.current_session_status = CurrentSessionStatusState::Ready {
        request_id: 369,
        details: CurrentSessionStatusDetails::new(
            Some("Contract Device".to_owned()),
            "CONTRACTDEVICE".to_owned(),
            SessionAuthenticationMethod::OAuth,
            CurrentSessionSyncState::Running,
            koushi_state::CurrentDeviceTrustState::Verified,
            true,
            OwnIdentityVerification::Verified,
            CurrentSessionBackupState::Ready,
            1_722_000_000_000,
        ),
    };
    let state_delta_event = CoreEvent::StateDelta(
        build_state_delta(1, &state_delta_previous, &state_delta_next).expect("fixture delta"),
    );
    let state_delta =
        forwarded_webview_events_for_core_event(&state_delta_event, &AtomicUsize::new(0))
            .into_iter()
            .next()
            .expect("state delta should be forwarded")
            .payload;

    let actual_contract = json!({
            "activityOpened": activity_opened,
            "activityMarkedRead": activity_marked_read,
            "activityResolutionRetried": activity_resolution_retried,
            "activitySnapshotLoaded": activity_snapshot_loaded,
            "cjkTextPolicyJapaneseCatalogProfileChanged": cjk_text_policy,
            "e2eeTrustIdentityResetChanged": e2ee_identity_reset,
            "accountProfileUpdated": profile_updated,
            "accountOidcAuthorizationCreated": account_oidc_authorization_created,
            "accountReportCompleted": account_report_completed,
            "accountSavedMessagesUpdated": account_saved_messages_updated,
            "accountImagePacksUpdated": account_image_packs_updated,
            "accountImagePackExported": account_image_pack_exported,
            "accountSavedSessionsListed": listed,
            "e2eeTrustVerificationProgress": e2ee_trust,
            "localEncryptionHealthChanged": local_encryption,
            "localEncryptionEventCacheStatus": local_encryption_event_cache_failed,
            "liveSignalsPresenceSet": live_presence,
            "nativeAttentionSummaryUpdated": native_attention,
            "operationFailedPollAlreadyEnded": operation_failed_poll_already_ended,
            "operationFailedSavedMessages": operation_failed_saved_messages,
            "operationFailedImagePacks": operation_failed_image_packs,
            "operationFailedSessionNotFound": failed,
            "searchAttachmentsFailed": search_attachments_failed,
            "searchAttachmentsResults": search_attachments_results,
            "searchCrawlProgress": search_crawl_progress,
            "searchCrawlCompleted": search_crawl_completed,
            "searchCrawlFailed": search_crawl_failed,
            "stateDeltaSearchCrawlerQueued": state_delta,
            "roomDirectoryQueryCompleted": directory_query_completed,
            "roomDirectoryPreviewLoaded": directory_preview_loaded,
            "roomDirectMessageMissing": room_direct_message_missing,
            "roomDirectMessageStarted": room_direct_message_started,
            "roomInviteAccepted": room_invite_accepted,
            "roomInviteDeclined": room_invite_declined,
            "roomLeft": room_left,
            "historyKeysRequested": history_keys_requested,
            "roomKeyRequestStateChanged": room_key_request_state_changed,
            "composerSlashCommandRejected": composer_slash_command_rejected,
            "roomMarkedAsRead": room_marked_as_read,
            "roomMarkedAsUnread": room_marked_as_unread,
            "roomReportCompleted": room_report_completed,
            "roomMemberModerated": room_member_moderated,
            "roomMemberRoleUpdated": room_member_role_updated,
            "spaceMemberRoleUpdateSettled": space_member_role_update_settled,
            "roomSettingUpdated": room_setting_updated,
            "roomSettingsLoaded": room_settings_loaded,
            "roomTagRemoved": room_tag_removed,
            "roomTagSet": room_tag_set,
            "syncStarted": sync_started,
            "timelineDisplayLabelsUpdated": display_labels_updated,
            "timelineDisplayPolicyUpdated": display_policy_updated,
            "timelineInitialItems": initial,
            "timelineInitialPoll": timeline_initial_poll,
            "timelinePollStarted": timeline_poll_started,
            "timelinePollVoteCast": timeline_poll_vote_cast,
            "timelinePollEnded": timeline_poll_ended,
            "timelineItemsUpdated": updated,
            "timelineLinkPreviewInitialItems": link_preview_initial,
            "timelineMediaDownloadCompleted": media_download_completed,
            "timelineMediaDownloadFailed": media_download_failed,
            "timelineMediaDownloadProgress": media_download_progress,
            "timelineMediaInitialItems": media_initial,
            "timelineMediaUploadProgress": media_upload_progress,
            "timelineMediaSendQueued": media_send_queued,
            "timelineMessageForwarded": message_forwarded,
            "timelineMessageSourceLoaded": message_source_loaded,
            "timelineNavigationUpdated": navigation_updated,
            "timelineGapPositionsUpdated": gap_positions_updated,
            "timelineGapRepairReleased": gap_repair_released,
            "timelinePaginationEndReached": serialize_core_event(&CoreEvent::Timeline(
            TimelineEvent::PaginationStateChanged {
                request_id: None,
                key: key.clone(),
                direction: PaginationDirection::Backward,
                state: PaginationState::EndReached,
                prepend_expected: Some(false),
            },
        ))
        .expect("serialize"),
            "timelineReplyQuoteInitialItems": reply_quote_initial,
            "timelineResyncRequired": resync,
            "timelineSendStateInitialItems": send_state_initial,
            "timelineSubmissionAccepted": serialize_core_event(&CoreEvent::Timeline(
            TimelineEvent::SubmissionAccepted {
                request_id,
                key: TimelineKey {
                    account_key: AccountKey("@user:example.test".to_owned()),
                    kind: koushi_protocol::TimelineKind::Room {
                        room_id: "!room:example.test".to_owned(),
                    },
                },
                submission_id: SubmissionId::new("submission-contract"),
                transaction_id: "transaction-contract".to_owned(),
            }
        )).expect("serialize submission accepted"),
            "timelineSubmissionRejected": serialize_core_event(&CoreEvent::Timeline(
            TimelineEvent::SubmissionRejected {
                request_id,
                key: TimelineKey {
                    account_key: AccountKey("@user:example.test".to_owned()),
                    kind: koushi_protocol::TimelineKind::Room {
                        room_id: "!room:example.test".to_owned(),
                    },
                },
                submission_id: SubmissionId::new("submission-contract"),
                kind: TimelineFailureKind::NotSubscribed,
            }
        )).expect("serialize submission rejected"),
            "threadsListOpened": serialize_core_event(&CoreEvent::ThreadsList(
            ThreadsListEvent::Opened {
                request_id,
                room_id: "!room:example.test".to_owned(),
                items: vec![],
                end_reached: false,
            },
        ))
        .expect("serialize threads list opened"),
            "intentLifecycleCommitted": serialize_core_event(&CoreEvent::IntentLifecycle {
            request_id,
            outcome: IntentOutcome::Committed,
            published_generation: 9,
        })
        .expect("serialize intent lifecycle committed"),
            "intentLifecycleFailedNoOpRoomNotInState": serialize_core_event(
            &CoreEvent::IntentLifecycle {
                request_id,
                outcome: IntentOutcome::FailedNoOp(IntentNoOpReason::RoomNotInState),
                published_generation: 9,
            },
        )
        .expect("serialize intent lifecycle failed noop room not in state"),
    });
    // Run-time path: `env!` would bake the absolute checkout path into dep-info (#1937).
    let manifest_dir =
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo test sets CARGO_MANIFEST_DIR");
    let contract_path =
        std::path::Path::new(&manifest_dir).join("../src/domain/coreEvents.generated.json");
    if std::env::var("UPDATE_CORE_EVENT_GOLDEN").as_deref() == Ok("1") {
        std::fs::write(
            contract_path,
            serde_json::to_string_pretty(&actual_contract).expect("format core event contract"),
        )
        .expect("write core event contract artifact");
        return;
    }
    let checked_in_contract: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(contract_path).expect("read core event contract artifact"),
    )
    .expect("checked-in core event contract artifact must be valid JSON");
    assert_eq!(actual_contract, checked_in_contract);
}
/// CoreEvent IPC-contract key-completeness guard.
///
/// The `core_event_wire_format_matches_checked_in_contract_artifact` test
/// proves the Rust-serialized shapes equal the checked-in JSON. This
/// companion test locks in the EXACT SET of keys so a later refactor
/// cannot accidentally remove a variant from the artifact without being
/// caught — even if the remaining keys still match.
///
/// If a new `CoreEvent` variant is added, extend `core_event_wire_format_...`
/// first (to produce the serialized form), update the artifact, then this
/// expected set gains the new key automatically (it reads the artifact). The
/// test therefore functions as a "no-shrink" guard: the key count must not
/// decrease, and every key must remain in the known-valid set derived from
/// the Rust contract test above.
#[test]
fn core_event_contract_artifact_key_set_does_not_shrink() {
    // This set is the canonical key list produced by the Rust contract
    // test. It is spelled out here so that deleting a key from the artifact
    // (or from the contract test's `actual_contract` object) fails this test
    // immediately, requiring a deliberate update in both places.
    let expected_keys: std::collections::BTreeSet<&str> = [
        "accountProfileUpdated",
        "accountOidcAuthorizationCreated",
        "accountReportCompleted",
        "accountSavedMessagesUpdated",
        "accountImagePacksUpdated",
        "accountImagePackExported",
        "accountSavedSessionsListed",
        "activityMarkedRead",
        "activityOpened",
        "activityResolutionRetried",
        "activitySnapshotLoaded",
        "cjkTextPolicyJapaneseCatalogProfileChanged",
        "e2eeTrustIdentityResetChanged",
        "e2eeTrustVerificationProgress",
        "intentLifecycleCommitted",
        "intentLifecycleFailedNoOpRoomNotInState",
        "liveSignalsPresenceSet",
        "localEncryptionHealthChanged",
        "localEncryptionEventCacheStatus",
        "nativeAttentionSummaryUpdated",
        "operationFailedPollAlreadyEnded",
        "operationFailedSavedMessages",
        "operationFailedImagePacks",
        "operationFailedSessionNotFound",
        "roomDirectMessageMissing",
        "roomDirectMessageStarted",
        "roomDirectoryPreviewLoaded",
        "roomDirectoryQueryCompleted",
        "roomInviteAccepted",
        "roomInviteDeclined",
        "roomLeft",
        "historyKeysRequested",
        "roomKeyRequestStateChanged",
        "composerSlashCommandRejected",
        "roomMarkedAsRead",
        "roomMarkedAsUnread",
        "roomMemberModerated",
        "roomMemberRoleUpdated",
        "spaceMemberRoleUpdateSettled",
        "roomReportCompleted",
        "roomSettingUpdated",
        "roomSettingsLoaded",
        "roomTagRemoved",
        "roomTagSet",
        "searchAttachmentsFailed",
        "searchAttachmentsResults",
        "searchCrawlCompleted",
        "searchCrawlFailed",
        "searchCrawlProgress",
        "stateDeltaSearchCrawlerQueued",
        "syncStarted",
        "threadsListOpened",
        "timelineDisplayLabelsUpdated",
        "timelineDisplayPolicyUpdated",
        "timelineInitialItems",
        "timelineInitialPoll",
        "timelineItemsUpdated",
        "timelineLinkPreviewInitialItems",
        "timelineMediaDownloadCompleted",
        "timelineMediaDownloadFailed",
        "timelineMediaDownloadProgress",
        "timelineMediaInitialItems",
        "timelineMediaUploadProgress",
        "timelineMediaSendQueued",
        "timelineMessageForwarded",
        "timelineMessageSourceLoaded",
        "timelineNavigationUpdated",
        "timelineGapPositionsUpdated",
        "timelineGapRepairReleased",
        "timelinePaginationEndReached",
        "timelinePollEnded",
        "timelinePollStarted",
        "timelinePollVoteCast",
        "timelineReplyQuoteInitialItems",
        "timelineResyncRequired",
        "timelineSendStateInitialItems",
        "timelineSubmissionAccepted",
        "timelineSubmissionRejected",
    ]
    .iter()
    .copied()
    .collect();

    let artifact: serde_json::Value = serde_json::from_str(include_str!(
        "../../../src/domain/coreEvents.generated.json"
    ))
    .expect("contract artifact must be valid JSON");

    let artifact_keys: std::collections::BTreeSet<&str> = artifact
        .as_object()
        .expect("contract artifact must be a JSON object")
        .keys()
        .map(String::as_str)
        .collect();

    let missing_from_artifact: Vec<&&str> = expected_keys
        .iter()
        .filter(|k| !artifact_keys.contains(*k))
        .collect();
    assert!(
        missing_from_artifact.is_empty(),
        "CoreEvent contract artifact is missing keys that were previously present: {missing_from_artifact:?}. \
            If a variant was intentionally removed, update the expected set in this test \
            AND the coreEvents.ts TypeScript types in the same PR."
    );

    let unexpected_in_artifact: Vec<&&str> = artifact_keys
        .iter()
        .filter(|k| !expected_keys.contains(*k))
        .collect();
    assert!(
        unexpected_in_artifact.is_empty(),
        "CoreEvent contract artifact contains keys not present in the expected set: {unexpected_in_artifact:?}. \
            Add the new key to the expected set in this test after adding the corresponding \
            Rust serialization entry in core_event_wire_format_matches_checked_in_contract_artifact."
    );
}

#[test]
fn forced_rotation_settlement_stays_inside_rust() {
    let event = koushi_protocol::CoreEvent::Room(
        koushi_protocol::RoomEvent::OutboundSessionRotationForced {
            request_id: koushi_protocol::RequestId {
                connection_id: koushi_protocol::RuntimeConnectionId(1),
                sequence: 2,
            },
            room_id: "!private-room:example.invalid".to_owned(),
        },
    );
    assert!(serialize_core_event(&event).is_none());
}
