use std::time::Duration;

use koushi_core::media_preparation::{MediaPreparationService, StageUploadBytesInput};
use koushi_core::renderable_thumbnail::lookup_renderable_thumbnail;
use koushi_core::runtime::CoreRuntime;
use koushi_protocol::{AppCommand, CoreCommand};
use koushi_state::{
    AuthSecret, ComposerTarget, GifContentRating, GifPickerFailureKind, GifPickerKeyMutation,
    GifPickerSearchState, GifPickerSettings, GifProviderKind, GifQueryKind, GifRemoteMediaState,
    ImageUploadCompressionPolicy, SettingsPatch, SettingsPatchScope, SettingsPersistenceState,
    StagedUploadKind, StagedUploadPreparation,
};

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

#[test]
fn staging_animated_gif_preserves_exact_multiframe_bytes_and_image_kind() {
    let tokio_runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test runtime");

    tokio_runtime.block_on(async {
        let gif = two_frame_fixture_gif();
        let service = MediaPreparationService::default();
        let target = ComposerTarget::Main {
            room_id: "!gif-room:example.invalid".to_owned(),
        };
        let mut transition = service.transition().await;
        let prepared = {
            let mut batch = koushi_core::media_preparation::MediaPreparationRegistry::default();
            let items = batch.prepare_target(
                &target,
                vec![StageUploadBytesInput {
                    staged_id: "gif-1".to_owned(),
                    position: 1,
                    filename: "celebrate.gif".to_owned(),
                    mime_type: "image/gif".to_owned(),
                    bytes: gif.clone(),
                }],
                ImageUploadCompressionPolicy::default(),
            );
            transition.merge_prepared(batch);
            items
        };

        assert_eq!(prepared.len(), 1);
        assert_eq!(prepared[0].mime_type, "image/gif");
        assert_eq!(
            prepared[0].kind,
            StagedUploadKind::Image {
                width: Some(2),
                height: Some(2),
            }
        );
        assert!(matches!(
            prepared[0].preparation,
            StagedUploadPreparation::Ready { .. }
        ));
        let upload = transition
            .selected_upload(&target, "gif-1")
            .expect("staged GIF must have a selected upload");
        assert_eq!(upload.bytes, gif);
        assert!(koushi_media::is_animated_gif(&upload.bytes));
    });
}

#[test]
fn gif_picker_runtime_settings_key_query_and_remote_media_lifecycle() {
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_stack_size(2 * 1024 * 1024)
        .enable_all()
        .build()
        .expect("test runtime");

    tokio_runtime.block_on(async {
        let server = wiremock::MockServer::start().await;
        let base = server.uri();
        let media_url = format!("{base}/media/qa1/giphy.gif");
        let preview_url = format!("{base}/media/qa1/200w.gif");
        let fixture = two_frame_fixture_gif();

        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/v1/gifs/trending"))
            .and(wiremock::matchers::query_param(
                "api_key",
                "synthetic-runtime-key",
            ))
            .and(wiremock::matchers::query_param("rating", "g"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "data": [
                        {
                            "id": "qa1",
                            "title": "Synthetic Celebration",
                            "images": {
                                "original": { "url": media_url, "width": "2", "height": "2" },
                                "fixed_width": { "url": preview_url, "width": "2", "height": "2" }
                            }
                        }
                    ],
                    "pagination": { "total_count": 1, "count": 1, "offset": 0 }
                })),
            )
            .mount(&server)
            .await;

        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/media/qa1/giphy.gif"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .insert_header("content-type", "image/gif")
                    .set_body_bytes(fixture.clone()),
            )
            .mount(&server)
            .await;

        koushi_core::gif_provider::set_test_gif_provider_url_override(Some(base.clone()));

        let data_dir = tempfile::tempdir().expect("runtime data dir");
        let core = CoreRuntime::start_with_data_dir(data_dir.path().to_owned());
        let mut conn = core.attach();

        // Off by default.
        assert!(!conn.snapshot().settings.values.gif_picker.enabled);
        assert!(!conn.snapshot().gif_picker.api_key_configured);

        // Query rejected while disabled.
        let req = conn.next_request_id();
        conn.command(CoreCommand::App(AppCommand::QueryGifPicker {
            request_id: req,
            kind: GifQueryKind::Trending,
            query: String::new(),
            offset: 0,
            limit: 12,
        }))
        .await
        .expect("query command");
        let disabled_snap = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let snap = conn.snapshot();
                if matches!(
                    snap.gif_picker.search,
                    GifPickerSearchState::Failed {
                        failure_kind: GifPickerFailureKind::Disabled,
                        ..
                    }
                ) {
                    return snap;
                }
                conn.next_versioned_snapshot()
                    .await
                    .expect("snapshot stream");
            }
        })
        .await
        .expect("disabled failure should project");
        assert!(!disabled_snap.settings.values.gif_picker.enabled);

        // Enable in App Settings with G rating.
        let req = conn.next_request_id();
        conn.command(CoreCommand::App(AppCommand::UpdateSettings {
            request_id: req,
            patch: SettingsPatch {
                scope: Some(SettingsPatchScope::App),
                gif_picker: Some(GifPickerSettings {
                    enabled: true,
                    provider: GifProviderKind::Giphy,
                    rating: GifContentRating::G,
                }),
                ..Default::default()
            },
        }))
        .await
        .expect("enable gif picker");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let snap = conn.snapshot();
                if snap.settings.persistence == SettingsPersistenceState::Idle
                    && snap.settings.values.gif_picker.enabled
                {
                    break;
                }
                conn.next_versioned_snapshot()
                    .await
                    .expect("snapshot stream");
            }
        })
        .await
        .expect("gif picker enabled");

        // Save synthetic API key via OS/in-memory credential store.
        let req = conn.next_request_id();
        conn.command(CoreCommand::App(AppCommand::SetGifProviderApiKey {
            request_id: req,
            provider: GifProviderKind::Giphy,
            api_key: AuthSecret::new("synthetic-runtime-key"),
        }))
        .await
        .expect("set api key");
        let key_snap = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let snap = conn.snapshot();
                if snap.gif_picker.api_key_configured
                    && snap.gif_picker.key_mutation == GifPickerKeyMutation::Idle
                {
                    return snap;
                }
                conn.next_versioned_snapshot()
                    .await
                    .expect("snapshot stream");
            }
        })
        .await
        .expect("key should become configured");
        assert!(!format!("{key_snap:?}").contains("synthetic-runtime-key"));

        // Query trending against mock provider.
        let req = conn.next_request_id();
        conn.command(CoreCommand::App(AppCommand::QueryGifPicker {
            request_id: req,
            kind: GifQueryKind::Trending,
            query: String::new(),
            offset: 0,
            limit: 12,
        }))
        .await
        .expect("query trending");
        let ready_snap = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let snap = conn.snapshot();
                if matches!(snap.gif_picker.search, GifPickerSearchState::Ready { .. }) {
                    return snap;
                }
                conn.next_versioned_snapshot()
                    .await
                    .expect("snapshot stream");
            }
        })
        .await
        .expect("trending results should arrive");
        let GifPickerSearchState::Ready { results, .. } = &ready_snap.gif_picker.search else {
            panic!("expected ready search results");
        };
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].media_url, media_url);

        // Fetch remote GIF into Rust renderable cache.
        let req = conn.next_request_id();
        conn.command(CoreCommand::App(AppCommand::FetchRemoteGifMedia {
            request_id: req,
            url: media_url.clone(),
        }))
        .await
        .expect("fetch remote gif");
        let media_snap = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let snap = conn.snapshot();
                if matches!(
                    snap.gif_picker.media_cache.get(&media_url),
                    Some(GifRemoteMediaState::Ready { .. })
                ) {
                    return snap;
                }
                conn.next_versioned_snapshot()
                    .await
                    .expect("snapshot stream");
            }
        })
        .await
        .expect("remote gif media should be ready");
        let Some(GifRemoteMediaState::Ready { source_ref, .. }) =
            media_snap.gif_picker.media_cache.get(&media_url)
        else {
            panic!("expected ready remote media state");
        };
        assert!(source_ref.starts_with("gif-remote/"));
        let cached = lookup_renderable_thumbnail(source_ref).expect("cached gif bytes");
        assert_eq!(cached.bytes, fixture);
        assert_eq!(cached.mime_type.as_deref(), Some("image/gif"));

        // Arbitrary host is rejected without network fetch.
        let bad_url = "https://tracker.example.invalid/evil.gif".to_owned();
        let req = conn.next_request_id();
        conn.command(CoreCommand::App(AppCommand::FetchRemoteGifMedia {
            request_id: req,
            url: bad_url.clone(),
        }))
        .await
        .expect("fetch bad url");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let snap = conn.snapshot();
                if matches!(
                    snap.gif_picker.media_cache.get(&bad_url),
                    Some(GifRemoteMediaState::Failed {
                        failure_kind: GifPickerFailureKind::DisallowedHost
                    })
                ) {
                    break;
                }
                conn.next_versioned_snapshot()
                    .await
                    .expect("snapshot stream");
            }
        })
        .await
        .expect("disallowed host must fail closed");

        // Clear API key.
        let req = conn.next_request_id();
        conn.command(CoreCommand::App(AppCommand::ClearGifProviderApiKey {
            request_id: req,
            provider: GifProviderKind::Giphy,
        }))
        .await
        .expect("clear api key");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let snap = conn.snapshot();
                if !snap.gif_picker.api_key_configured
                    && snap.gif_picker.key_mutation == GifPickerKeyMutation::Idle
                {
                    break;
                }
                conn.next_versioned_snapshot()
                    .await
                    .expect("snapshot stream");
            }
        })
        .await
        .expect("api key cleared");

        drop(conn);
        core.shutdown().await;
        koushi_core::gif_provider::set_test_gif_provider_url_override(None);
    });
}
