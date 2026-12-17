use koushi_state::{
    MediaGalleryPagination, TimelineMediaGalleryItem, TimelineMediaGalleryMedia,
    TimelineMediaGallerySource, TimelineMediaKind,
};
use matrix_sdk::ruma::events::AnySyncTimelineEvent;
use matrix_sdk::ruma::room_version_rules::RoomVersionRules;
use matrix_sdk::ruma::serde::Raw;
use serde_json::json;

use super::{
    MediaBrowserUpdate, media_event_filter, media_gallery_pagination_on_request,
    media_gallery_pagination_on_update, merge_media_gallery_items,
};

fn gallery_item(event_id: &str, timestamp_ms: u64) -> TimelineMediaGalleryItem {
    TimelineMediaGalleryItem {
        event_id: event_id.to_owned(),
        room_id: "!room:example.invalid".to_owned(),
        sender: None,
        sender_label: None,
        timestamp_ms,
        media: TimelineMediaGalleryMedia {
            kind: TimelineMediaKind::Image,
            filename: "fixture.png".to_owned(),
            source: TimelineMediaGallerySource {
                mxc_uri: "mxc://example.invalid/fixture".to_owned(),
                encrypted: false,
                encryption_version: None,
            },
            mimetype: Some("image/png".to_owned()),
            size: None,
            width: None,
            height: None,
            thumbnail: None,
        },
    }
}

fn sync_event(content: serde_json::Value, event_type: &str) -> AnySyncTimelineEvent {
    Raw::new(&json!({
        "type": event_type,
        "event_id": "$event:example.invalid",
        "sender": "@member:example.invalid",
        "origin_server_ts": 1_900_000_000_000_u64,
        "content": content,
    }))
    .expect("raw event")
    .cast_unchecked::<AnySyncTimelineEvent>()
    .deserialize()
    .expect("sync event")
}

fn rules() -> RoomVersionRules {
    matrix_sdk::ruma::RoomVersionId::V10
        .rules()
        .expect("v10 rules")
}

#[test]
fn media_filter_admits_media_messages_and_rejects_text_and_state() {
    for msgtype in ["m.image", "m.video", "m.file", "m.audio"] {
        let event = sync_event(
            json!({ "msgtype": msgtype, "body": "fixture", "url": "mxc://example.invalid/m" }),
            "m.room.message",
        );
        assert!(media_event_filter(&event, &rules()), "{msgtype}");
    }
    let text = sync_event(
        json!({ "msgtype": "m.text", "body": "hello" }),
        "m.room.message",
    );
    assert!(!media_event_filter(&text, &rules()));
    let reaction = sync_event(
        json!({ "m.relates_to": { "rel_type": "m.annotation", "event_id": "$x:example.invalid", "key": "+" } }),
        "m.reaction",
    );
    assert!(!media_event_filter(&reaction, &rules()));
}

#[test]
fn pagination_request_starts_from_idle_or_failed_and_coalesces_otherwise() {
    assert_eq!(
        media_gallery_pagination_on_request(MediaGalleryPagination::Idle),
        Some(MediaGalleryPagination::Loading)
    );
    assert_eq!(
        media_gallery_pagination_on_request(MediaGalleryPagination::Failed),
        Some(MediaGalleryPagination::Loading)
    );
    assert_eq!(
        media_gallery_pagination_on_request(MediaGalleryPagination::Loading),
        None,
        "a duplicate request while a page is in flight coalesces"
    );
    assert_eq!(
        media_gallery_pagination_on_request(MediaGalleryPagination::ReachedStart),
        None,
        "the room start is terminal"
    );
}

#[test]
fn pagination_settles_from_page_outcomes_and_browser_stop() {
    let loading = MediaGalleryPagination::Loading;
    assert_eq!(
        media_gallery_pagination_on_update(loading, &MediaBrowserUpdate::Rows(Vec::new())),
        None
    );
    assert_eq!(
        media_gallery_pagination_on_update(
            loading,
            &MediaBrowserUpdate::PageFinished {
                reached_start: false
            }
        ),
        Some(MediaGalleryPagination::Idle)
    );
    assert_eq!(
        media_gallery_pagination_on_update(
            loading,
            &MediaBrowserUpdate::PageFinished {
                reached_start: true
            }
        ),
        Some(MediaGalleryPagination::ReachedStart)
    );
    assert_eq!(
        media_gallery_pagination_on_update(loading, &MediaBrowserUpdate::PageFailed),
        Some(MediaGalleryPagination::Failed)
    );
    assert_eq!(
        media_gallery_pagination_on_update(loading, &MediaBrowserUpdate::Stopped),
        Some(MediaGalleryPagination::Failed),
        "a browser that stops mid-page must not leave the gallery loading forever"
    );
    assert_eq!(
        media_gallery_pagination_on_update(
            MediaGalleryPagination::ReachedStart,
            &MediaBrowserUpdate::Stopped
        ),
        None
    );
}

#[test]
fn browser_rows_extend_the_window_gallery_beyond_resident_messages() {
    let window = vec![gallery_item("$recent", 30), gallery_item("$middle", 20)];
    let browser = vec![
        gallery_item("$oldest", 10),
        gallery_item("$middle", 20),
        gallery_item("$recent", 30),
    ];

    let merged = merge_media_gallery_items(window.clone(), browser);
    let ids = merged
        .iter()
        .map(|item| item.event_id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(ids, ["$recent", "$middle", "$oldest"]);

    assert_eq!(
        merge_media_gallery_items(window.clone(), Vec::new()),
        window,
        "without a browser the gallery is the window projection unchanged"
    );
}

/// #2415: the synapse aggregate lane saw `ReachedStart` with the attachment
/// still missing from the gallery. The SDK returns from `paginate_backwards`
/// once the event cache stored the page, but the browser's timeline applies
/// that page later, from its own event-cache subscriber task. A browser that
/// reports `PageFinished` as soon as the SDK call returns therefore tells its
/// actor "start reached" before the rows of the last page exist, and the
/// gallery is published as complete without them.
#[tokio::test]
async fn a_page_reaching_the_start_reports_its_media_rows_before_the_start() {
    use matrix_sdk::test_utils::mocks::{MatrixMockServer, RoomMessagesResponseTemplate};
    use matrix_sdk_test::{JoinedRoomBuilder, User, event_factory::EventFactory};
    use tokio::sync::mpsc;

    use koushi_protocol::ids::{AccountKey, TimelineKey};

    use super::super::actor::TimelineActorMessage;
    use super::run_media_browser;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = matrix_sdk::ruma::room_id!("!media-browser-start:example.org");
    let media_id = matrix_sdk::ruma::event_id!("$media-browser-attachment:example.org");
    let factory = EventFactory::new().room(room_id).sender(User::Alice);
    let room = server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .add_timeline_event(factory.text_msg("newest filler"))
                .set_timeline_limited()
                .set_timeline_prev_batch("media-browser-older"),
        )
        .await;
    // The only older page holds the attachment and has no `end`: the start.
    server
        .mock_room_messages()
        .match_from("media-browser-older")
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            factory.text_msg("older filler"),
            factory
                .image(
                    "fixture.png".to_owned(),
                    matrix_sdk::ruma::OwnedMxcUri::from("mxc://example.org/fixture"),
                )
                .event_id(media_id),
        ]))
        .mount()
        .await;

    let key = TimelineKey::room(
        AccountKey("@media-browser:example.org".to_owned()),
        room_id.to_string(),
    );
    let (actor_tx, mut actor_rx) = mpsc::channel(64);
    let (paginate_tx, paginate_rx) = mpsc::channel(1);
    let task = tokio::spawn(run_media_browser(
        room,
        key,
        client.user_id().map(ToOwned::to_owned),
        1,
        actor_tx,
        paginate_rx,
    ));

    let mut rows_have_media = false;
    let mut requests = 0;
    paginate_tx.send(()).await.expect("first page request");
    loop {
        // Well inside the browser's settle bound: the start must follow the
        // page's rows, not the bound.
        let message = tokio::time::timeout(std::time::Duration::from_secs(3), actor_rx.recv())
            .await
            .expect("browser update in time")
            .expect("browser alive");
        let TimelineActorMessage::MediaBrowserUpdate { update, .. } = message else {
            panic!("the browser posts only media browser updates");
        };
        match update {
            MediaBrowserUpdate::Rows(rows) => {
                rows_have_media = rows
                    .iter()
                    .any(|row| row.item.event_id == media_id.as_str());
            }
            MediaBrowserUpdate::PageFinished {
                reached_start: false,
            } => {
                requests += 1;
                assert!(
                    requests < 10,
                    "the start must be reached within a few pages"
                );
                paginate_tx.send(()).await.expect("next page request");
            }
            MediaBrowserUpdate::PageFinished {
                reached_start: true,
            } => break,
            other => panic!("unexpected browser update {other:?}"),
        }
    }
    assert!(
        rows_have_media,
        "PageFinished(reached_start) must follow the Rows of the page that reached the start"
    );
    task.abort();
}

/// #2415: the start waits for the cached media events the browser timeline
/// will show. A media caption edit carries image content, but the SDK folds
/// it into the original row, so it never becomes a row of its own; it must
/// stay out of the awaited set (today `default_event_filter` rejects
/// replacements), or every start of a room with an edited caption would wait
/// for the settle bound.
#[test]
fn start_settle_waits_for_media_rows_but_not_for_their_edits() {
    let raw = |event_id: &str, content: serde_json::Value| {
        Raw::new(&json!({
            "type": "m.room.message",
            "event_id": event_id,
            "sender": "@member:example.invalid",
            "origin_server_ts": 1_900_000_000_000_u64,
            "content": content,
        }))
        .expect("raw event")
        .cast_unchecked::<AnySyncTimelineEvent>()
    };
    let image = raw(
        "$image:example.invalid",
        json!({ "msgtype": "m.image", "body": "fixture.png", "url": "mxc://example.invalid/m" }),
    );
    let caption_edit = raw(
        "$caption-edit:example.invalid",
        json!({
            "msgtype": "m.image",
            "body": "* new caption",
            "url": "mxc://example.invalid/m",
            "m.new_content": {
                "msgtype": "m.image",
                "body": "new caption",
                "filename": "fixture.png",
                "url": "mxc://example.invalid/m",
            },
            "m.relates_to": { "rel_type": "m.replace", "event_id": "$image:example.invalid" },
        }),
    );
    let text = raw(
        "$text:example.invalid",
        json!({ "msgtype": "m.text", "body": "hello" }),
    );

    let awaited = super::media_event_ids_admitted_by_filter(
        [&image, &caption_edit, &text].into_iter(),
        &rules(),
    );

    assert_eq!(
        awaited,
        std::iter::once("$image:example.invalid".to_owned()).collect(),
        "only the media message becomes a browser row; its edit does not"
    );
}

fn shown(event_id: &str) -> super::BrowserEntry {
    super::BrowserEntry {
        event_id: Some(event_id.to_owned()),
        row: None,
    }
}

/// #2415: the held start is released by the diff batch that shows the last
/// awaited media event, and only then.
#[test]
fn start_settle_reports_the_start_once_the_awaited_rows_are_shown() {
    let mut pending = Some(super::PendingStart::new(
        std::iter::once("$media".to_owned()).collect(),
    ));
    let without: eyeball_im::Vector<_> = std::iter::once(shown("$filler")).collect();
    assert!(super::start_settle_on_rows(&mut pending, &without).is_none());
    assert!(
        pending.is_some(),
        "the start stays held until the row shows"
    );

    let with: eyeball_im::Vector<_> = [shown("$filler"), shown("$media")].into_iter().collect();
    let update = super::start_settle_on_rows(&mut pending, &with);
    assert!(
        matches!(
            update,
            Some(MediaBrowserUpdate::PageFinished {
                reached_start: true
            })
        ),
        "{update:?}"
    );
    assert!(pending.is_none());
}

/// #2415 review: `ReachedStart` is terminal (every later request is
/// absorbed), so a settle bound that expires with media rows still missing
/// must not report the start: that would publish the gallery as complete
/// without the last page's rows and remove every retry. It fails the page
/// instead, which settles `Failed`; the browser accepts the next request and
/// `Failed -> Loading` pages again.
#[test]
fn start_settle_expiry_fails_the_page_and_admits_a_retry() {
    let mut pending = Some(super::PendingStart::new(
        std::iter::once("$media".to_owned()).collect(),
    ));

    let update = super::start_settle_on_expiry(&mut pending);

    assert!(
        matches!(update, MediaBrowserUpdate::PageFailed),
        "settle expiry must fail the page, not report the start: {update:?}"
    );
    assert!(
        pending.is_none(),
        "expiry releases the hold, so the browser task accepts the next page request"
    );
    assert_eq!(
        media_gallery_pagination_on_update(MediaGalleryPagination::Loading, &update),
        Some(MediaGalleryPagination::Failed)
    );
    assert_eq!(
        media_gallery_pagination_on_request(MediaGalleryPagination::Failed),
        Some(MediaGalleryPagination::Loading),
        "a later request pages again"
    );
}
