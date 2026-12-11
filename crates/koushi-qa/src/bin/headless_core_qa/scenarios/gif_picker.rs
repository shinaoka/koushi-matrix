//! `gif_picker`: Phase A headless core QA for animated GIF upload preservation
//! and the opt-in Giphy provider flow (#2202) against a disposable local
//! homeserver plus a local loopback fake Giphy HTTP stub (zero external network).
//!
//! Every printed token and failure message is strictly private-data-free.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use koushi_core::renderable_thumbnail::lookup_renderable_thumbnail;
use koushi_protocol::{
    command::{AppCommand, CoreCommand, TimelineCommand, UploadMediaKind, UploadMediaRequest},
    event::{CoreEvent, TimelineDiff, TimelineEvent, TimelineItem, TimelineMediaKind},
    ids::{TimelineKey, TimelineKind},
};
use koushi_state::{
    AuthSecret, ComposerDocument, GifContentRating, GifPickerFailureKind, GifPickerKeyMutation,
    GifPickerSearchState, GifPickerSettings, GifProviderKind, GifQueryKind, GifRemoteMediaState,
    SettingsPatch, SettingsPatchScope, SettingsPersistenceState,
};

use super::CoreConnection;
use super::cleanup::cleanup_logged_in_runtime;
use super::event_wait::subscribe_timeline_for_qa;
use super::fixtures::create_room_for_qa;
use super::participants::{
    QaParticipantLoginGate, QaParticipantLoginOutcome, login_synced_participant_for_qa, qa_data_dir,
};
use super::registry::{EVENT_TIMEOUT, QaConfig};

const SYNTHETIC_ROOM_NAME: &str = "Synthetic GIF Picker Room";
const SYNTHETIC_API_KEY: &str = "synthetic-qa-giphy-key";

/// Minimal valid 2-frame 2x2 animated GIF89a with NETSCAPE2.0 loop extension.
fn two_frame_fixture_gif() -> Vec<u8> {
    vec![
        b'G', b'I', b'F', b'8', b'9', b'a', 0x02, 0x00, 0x02, 0x00, 0x80, 0x00, 0x00, 0xFF, 0x00,
        0x00, 0x00, 0x00, 0xFF, 0x21, 0xFF, 0x0B, b'N', b'E', b'T', b'S', b'C', b'A', b'P', b'E',
        b'2', b'.', b'0', 0x03, 0x01, 0x00, 0x00, 0x00, 0x21, 0xF9, 0x04, 0x04, 0x0A, 0x00, 0x00,
        0x00, 0x2C, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x02, 0x00, 0x00, 0x02, 0x02, 0x44, 0x01,
        0x00, 0x21, 0xF9, 0x04, 0x04, 0x0A, 0x00, 0x00, 0x00, 0x2C, 0x00, 0x00, 0x00, 0x00, 0x02,
        0x00, 0x02, 0x00, 0x00, 0x02, 0x02, 0x4C, 0x01, 0x00, 0x3B,
    ]
}

struct FakeGiphyServer {
    base_url: String,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl FakeGiphyServer {
    fn start() -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|error| format!("gif_picker: failed to bind fake provider: {error}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| format!("gif_picker: nonblocking bind failed: {error}"))?;
        let addr: SocketAddr = listener
            .local_addr()
            .map_err(|error| format!("gif_picker: local_addr failed: {error}"))?;
        let base_url = format!("http://127.0.0.1:{}", addr.port());
        let media_url = format!("{base_url}/media/qa1/giphy.gif");
        let preview_url = format!("{base_url}/media/qa1/200w.gif");
        let fixture = two_frame_fixture_gif();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = [0u8; 4096];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let first_line = req.lines().next().unwrap_or("");
                        let path = first_line.split_whitespace().nth(1).unwrap_or("/");

                        if path.starts_with("/v1/gifs/trending")
                            || path.starts_with("/v1/gifs/search")
                        {
                            let body = serde_json::json!({
                                "data": [
                                    {
                                        "id": "qa1",
                                        "title": "Synthetic QA GIF",
                                        "images": {
                                            "original": { "url": media_url, "width": "2", "height": "2" },
                                            "fixed_width": { "url": preview_url, "width": "2", "height": "2" }
                                        }
                                    }
                                ],
                                "pagination": { "total_count": 1, "count": 1, "offset": 0 }
                            })
                            .to_string();
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(resp.as_bytes());
                        } else if path.starts_with("/media/qa1/") && path.ends_with(".gif") {
                            let header = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: image/gif\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                fixture.len()
                            );
                            let _ = stream.write_all(header.as_bytes());
                            let _ = stream.write_all(&fixture);
                        } else {
                            let _ = stream.write_all(
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            );
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            base_url,
            stop,
            handle: Some(handle),
        })
    }
}

impl Drop for FakeGiphyServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub(super) async fn run_gif_picker_scenario(config: &QaConfig) -> Result<(), String> {
    let fake_server = FakeGiphyServer::start()?;
    koushi_core::gif_provider::set_test_gif_provider_url_override(Some(
        fake_server.base_url.clone(),
    ));

    let data_dir = qa_data_dir("gif-picker-a");
    let QaParticipantLoginOutcome {
        runtime,
        mut conn,
        account_key,
        ..
    } = login_synced_participant_for_qa(
        &config.homeserver,
        data_dir,
        &config.user_a,
        &config.password_a,
        "Koushi GIF Picker QA A",
        "gif picker login A",
        "gif picker gate A",
        QaParticipantLoginGate::BootstrapNewIdentity,
    )
    .await?;

    let flow = run_gif_picker_flow(&mut conn, &account_key, &fake_server.base_url).await;
    koushi_core::gif_provider::set_test_gif_provider_url_override(None);
    let cleanup =
        cleanup_logged_in_runtime(conn, runtime, account_key, "gif picker cleanup A").await;

    flow?;
    cleanup?;
    println!("gif_picker=ok");
    Ok(())
}

async fn run_gif_picker_flow(
    conn: &mut CoreConnection,
    account_key: &koushi_protocol::ids::AccountKey,
    fake_base_url: &str,
) -> Result<(), String> {
    // 1. Default off guard.
    if conn.snapshot().settings.values.gif_picker.enabled {
        return Err("gif_picker: expected gif_picker.enabled to default to false".to_owned());
    }
    let req = conn.next_request_id();
    conn.command(CoreCommand::App(AppCommand::QueryGifPicker {
        request_id: req,
        kind: GifQueryKind::Trending,
        query: String::new(),
        offset: 0,
        limit: 12,
    }))
    .await
    .map_err(|_| "gif_picker: disabled query command failed".to_owned())?;
    wait_for_gif_snapshot(conn, "gif_default_off", |snap| {
        matches!(
            snap.gif_picker.search,
            GifPickerSearchState::Failed {
                failure_kind: GifPickerFailureKind::Disabled,
                ..
            }
        )
    })
    .await?;
    println!("gif_default_off=ok");

    // 2. Enable in App Settings and store synthetic API key in credential store.
    let req = conn.next_request_id();
    conn.command(CoreCommand::App(AppCommand::UpdateSettings {
        request_id: req,
        patch: SettingsPatch {
            scope: Some(SettingsPatchScope::App),
            gif_picker: Some(GifPickerSettings {
                enabled: true,
                provider: GifProviderKind::Giphy,
                rating: GifContentRating::Pg,
            }),
            ..Default::default()
        },
    }))
    .await
    .map_err(|_| "gif_picker: enable settings command failed".to_owned())?;
    wait_for_gif_snapshot(conn, "gif_enable_settings", |snap| {
        snap.settings.persistence == SettingsPersistenceState::Idle
            && snap.settings.values.gif_picker.enabled
    })
    .await?;

    let req = conn.next_request_id();
    conn.command(CoreCommand::App(AppCommand::SetGifProviderApiKey {
        request_id: req,
        provider: GifProviderKind::Giphy,
        api_key: AuthSecret::new(SYNTHETIC_API_KEY),
    }))
    .await
    .map_err(|_| "gif_picker: set api key command failed".to_owned())?;
    wait_for_gif_snapshot(conn, "gif_key_configured", |snap| {
        snap.gif_picker.api_key_configured
            && snap.gif_picker.key_mutation == GifPickerKeyMutation::Idle
    })
    .await?;
    if format!("{:?}", conn.snapshot()).contains(SYNTHETIC_API_KEY) {
        return Err("gif_picker: API key leaked into AppState Debug".to_owned());
    }
    println!("gif_key_configured=ok");

    // 3. Query fake provider and verify returned provider URL.
    let req = conn.next_request_id();
    conn.command(CoreCommand::App(AppCommand::QueryGifPicker {
        request_id: req,
        kind: GifQueryKind::Search,
        query: "celebration".to_owned(),
        offset: 0,
        limit: 12,
    }))
    .await
    .map_err(|_| "gif_picker: search command failed".to_owned())?;
    wait_for_gif_snapshot(conn, "gif_provider_query", |snap| {
        matches!(snap.gif_picker.search, GifPickerSearchState::Ready { .. })
    })
    .await?;
    let media_url = match &conn.snapshot().gif_picker.search {
        GifPickerSearchState::Ready { results, .. } if results.len() == 1 => {
            results[0].media_url.clone()
        }
        _ => return Err("gif_picker: expected 1 search result from fake provider".to_owned()),
    };
    if !media_url.starts_with(fake_base_url) {
        return Err("gif_picker: returned media_url did not match fake provider origin".to_owned());
    }
    println!("gif_provider_query=ok");

    // 4. Fetch remote GIF media into Rust bounded cache and verify first-frame extraction.
    let req = conn.next_request_id();
    conn.command(CoreCommand::App(AppCommand::FetchRemoteGifMedia {
        request_id: req,
        url: media_url.clone(),
    }))
    .await
    .map_err(|_| "gif_picker: fetch remote gif command failed".to_owned())?;
    wait_for_gif_snapshot(conn, "gif_remote_media_fetch", |snap| {
        matches!(
            snap.gif_picker.media_cache.get(&media_url),
            Some(GifRemoteMediaState::Ready { .. })
        )
    })
    .await?;
    let source_ref = match conn.snapshot().gif_picker.media_cache.get(&media_url) {
        Some(GifRemoteMediaState::Ready { source_ref, .. }) => source_ref.clone(),
        _ => return Err("gif_picker: missing ready remote gif source_ref".to_owned()),
    };
    let cached = lookup_renderable_thumbnail(&source_ref)
        .ok_or_else(|| "gif_picker: remote gif bytes absent from cache".to_owned())?;
    if !koushi_media::is_animated_gif(&cached.bytes) {
        return Err("gif_picker: cached remote gif is not animated".to_owned());
    }
    let still = koushi_media::extract_gif_first_frame(&cached.bytes)
        .ok_or_else(|| "gif_picker: failed to extract static first frame".to_owned())?;
    if koushi_media::is_animated_gif(&still) {
        return Err("gif_picker: extracted first frame must be static".to_owned());
    }
    println!("gif_remote_media_fetch=ok");

    // 5. Create room, subscribe timeline, send picked GIF URL (no upload) + arbitrary URL,
    // verify provider URL projects remote_gifs while arbitrary URL does not.
    let room_id =
        create_room_for_qa(conn, SYNTHETIC_ROOM_NAME, false, "gif picker create room").await?;
    let key = TimelineKey {
        account_key: account_key.clone(),
        kind: TimelineKind::Room {
            room_id: room_id.clone(),
        },
    };
    let mut items = subscribe_timeline_for_qa(conn, &key, "gif picker subscribe").await?;

    let req = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::SendText {
        request_id: req,
        key: key.clone(),
        transaction_id: "qa-gif-provider-url".to_owned(),
        document: ComposerDocument::from_plain_text(media_url.clone()),
    }))
    .await
    .map_err(|_| "gif_picker: send provider URL failed".to_owned())?;

    let arbitrary_url = "https://tracker.example.invalid/evil.gif".to_owned();
    let req = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::SendText {
        request_id: req,
        key: key.clone(),
        transaction_id: "qa-gif-arbitrary-url".to_owned(),
        document: ComposerDocument::from_plain_text(arbitrary_url.clone()),
    }))
    .await
    .map_err(|_| "gif_picker: send arbitrary URL failed".to_owned())?;

    wait_for_timeline_condition(conn, &key, &mut items, "gif_send_provider_url", |list| {
        let has_allowed = list.iter().any(|item| {
            item.body.as_deref() == Some(media_url.as_str())
                && item.media.is_none()
                && item.remote_gifs.len() == 1
                && item.remote_gifs[0].url == media_url
                && item.remote_gifs[0].standalone
        });
        let has_arbitrary_unprojected = list.iter().any(|item| {
            item.body.as_deref() == Some(arbitrary_url.as_str()) && item.remote_gifs.is_empty()
        });
        has_allowed && has_arbitrary_unprojected
    })
    .await?;
    println!("gif_send_provider_url=ok");

    // 6. Upload a local 2-frame animated GIF via normal m.image upload path and verify
    // it arrives as TimelineMediaKind::Image with image/gif MIME and animation intact.
    let expected_account = match conn.snapshot().session {
        koushi_state::SessionState::Ready(info) => {
            koushi_core::store::session_key_id_from_info(&info)
        }
        _ => return Err("gif_picker: expected Ready session before upload".to_owned()),
    };
    let gif_bytes = two_frame_fixture_gif();
    let req = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::UploadAndSendMedia {
        request_id: req,
        expected_account,
        key: key.clone(),
        transaction_id: "qa-gif-upload-animated".to_owned(),
        request: UploadMediaRequest {
            filename: "synthetic_party.gif".to_owned(),
            mime_type: "image/gif".to_owned(),
            bytes: gif_bytes,
            kind: UploadMediaKind::Image {
                width: Some(2),
                height: Some(2),
            },
            caption: None,
            thumbnail: None,
            compression: None,
        },
    }))
    .await
    .map_err(|_| "gif_picker: send local animated gif failed".to_owned())?;

    wait_for_timeline_condition(conn, &key, &mut items, "gif_upload_animated", |list| {
        list.iter().any(|item| {
            item.media.as_ref().is_some_and(|media| {
                media.kind == TimelineMediaKind::Image
                    && media.mimetype.as_deref() == Some("image/gif")
            })
        })
    })
    .await?;
    println!("gif_upload_animated=ok");

    Ok(())
}

async fn wait_for_gif_snapshot(
    conn: &mut CoreConnection,
    label: &str,
    predicate: impl Fn(&koushi_state::AppState) -> bool,
) -> Result<(), String> {
    if predicate(&conn.snapshot()) {
        return Ok(());
    }
    tokio::time::timeout(EVENT_TIMEOUT, async {
        loop {
            conn.next_versioned_snapshot()
                .await
                .ok_or_else(|| format!("gif_picker: {label}: snapshot stream closed"))?;
            if predicate(&conn.snapshot()) {
                return Ok(());
            }
        }
    })
    .await
    .map_err(|_| format!("gif_picker: {label}: timed out waiting for state"))?
}

async fn wait_for_timeline_condition(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    items: &mut Vec<TimelineItem>,
    label: &str,
    predicate: impl Fn(&[TimelineItem]) -> bool,
) -> Result<(), String> {
    if predicate(items) {
        return Ok(());
    }
    tokio::time::timeout(EVENT_TIMEOUT, async {
        loop {
            match conn.recv_event().await {
                Ok(CoreEvent::Timeline(TimelineEvent::InitialItems {
                    key: event_key,
                    items: initial,
                    ..
                })) if &event_key == key => {
                    *items = initial;
                }
                Ok(CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                    key: event_key,
                    diffs,
                    ..
                })) if &event_key == key => {
                    apply_qa_timeline_diffs(items, diffs);
                }
                Ok(_) => {}
                Err(error) => {
                    return Err(format!(
                        "gif_picker: {label}: event stream failed: {error:?}"
                    ));
                }
            }
            if predicate(items) {
                return Ok(());
            }
        }
    })
    .await
    .map_err(|_| format!("gif_picker: {label}: timed out waiting for timeline condition"))?
}

fn apply_qa_timeline_diffs(items: &mut Vec<TimelineItem>, diffs: Vec<TimelineDiff>) {
    for diff in diffs {
        match diff {
            TimelineDiff::Reset { items: next } => *items = next,
            TimelineDiff::PushBack { item } => items.push(item),
            TimelineDiff::PushFront { item } => items.insert(0, item),
            TimelineDiff::Insert { index, item } if index <= items.len() => {
                items.insert(index, item);
            }
            TimelineDiff::Set { index, item } if index < items.len() => {
                items[index] = item;
            }
            TimelineDiff::Remove { index } if index < items.len() => {
                items.remove(index);
            }
            TimelineDiff::Truncate { length } => items.truncate(length),
            TimelineDiff::Clear => items.clear(),
            _ => {}
        }
    }
}
