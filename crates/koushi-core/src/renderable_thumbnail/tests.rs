use super::*;
use std::fs;

fn insert_avatar_entry(cache: &mut RenderableThumbnailCache, key: &str, bytes: Vec<u8>) {
    cache
        .insert(
            RenderableThumbnailKind::Avatar,
            key.to_owned(),
            "",
            key,
            RenderableThumbnailContent::from_bytes(bytes),
        )
        .expect("test entry is within the avatar bound");
}

fn insert_link_preview_entry(cache: &mut RenderableThumbnailCache, key: &str, bytes: Vec<u8>) {
    cache
        .insert(
            RenderableThumbnailKind::LinkPreview,
            key.to_owned(),
            "",
            key,
            RenderableThumbnailContent::from_bytes(bytes),
        )
        .expect("test entry is within the link-preview bound");
}
fn cache_test_lock() -> tokio::sync::MutexGuard<'static, ()> {
    super::test_cache_lock()
}

async fn cache_test_lock_async() -> tokio::sync::MutexGuard<'static, ()> {
    super::test_cache_lock_async().await
}

#[test]
fn resolved_reader_binds_ready_bytes_and_preserves_missing_avatar_demand() {
    let _guard = cache_test_lock();
    clear_renderable_thumbnail_cache();
    let thumbnail = store_renderable_thumbnail(
        RenderableThumbnailKind::Avatar,
        "mxc://example.test/reader-binding",
        vec![7; 16],
    )
    .unwrap();
    let make_window = || crate::timeline::RawReceiptWindow {
        total_count: 1,
        start: 0,
        receipts: vec![koushi_state::LiveReadReceipt {
            user_id: "@reader:example.test".into(),
            display_name: Some("Reader".into()),
            original_display_label: "Reader".into(),
            timestamp_ms: None,
            avatar: Some(koushi_state::AvatarImage {
                mxc_uri: "mxc://example.test/reader-binding".into(),
                thumbnail: thumbnail.clone(),
            }),
        }],
        profiles: vec![],
        owner: None,
        epoch: std::sync::Weak::new(),
    };
    let mut hinted = make_window();
    hinted.receipts[0].avatar.as_mut().unwrap().thumbnail = AvatarThumbnailState::NotRequested;
    let hinted = hinted.into_resolved(koushi_state::CatalogLocale::En);
    assert!(
        matches!(
            hinted.rows[0].avatar,
            Some(AvatarThumbnailState::Ready { .. })
        ),
        "already-cached bytes must not wait for a missed profile notification"
    );
    drop(hinted);
    let resolved = make_window().into_resolved(koushi_state::CatalogLocale::En);
    assert!(matches!(
        resolved.rows[0].avatar,
        Some(AvatarThumbnailState::Ready { .. })
    ));
    clear_renderable_thumbnail_cache();
    let binding = &resolved.avatar_resources[0];
    assert_eq!(binding.user_id, "@reader:example.test");
    assert_eq!(binding.mxc_uri, "mxc://example.test/reader-binding");
    assert_eq!(binding.lease.as_ref().unwrap().content().bytes, vec![7; 16]);
    let missing = make_window().into_resolved(koushi_state::CatalogLocale::En);
    assert!(matches!(
        missing.rows[0].avatar,
        Some(AvatarThumbnailState::NotRequested)
    ));
    assert_eq!(missing.avatar_resources[0].mxc_uri, binding.mxc_uri);
    assert_eq!(
        missing.avatar_resources[0].lease.as_ref().err(),
        Some(&ThumbnailLeaseError::Unavailable)
    );
    drop(resolved);
    drop(missing);
    let large = store_renderable_thumbnail(
        RenderableThumbnailKind::LinkPreview,
        "mxc://example.test/large-binding",
        vec![0; MAX_LINK_PREVIEW_THUMBNAIL_BYTES],
    )
    .unwrap();
    let AvatarThumbnailState::Ready { source_ref, .. } = large else {
        panic!("ready")
    };
    let held: Vec<_> = (0..3)
        .map(|_| lease_renderable_thumbnail(&source_ref).unwrap())
        .collect();
    store_renderable_thumbnail(
        RenderableThumbnailKind::Avatar,
        "mxc://example.test/reader-binding",
        vec![7; 16],
    )
    .unwrap();
    let limited = make_window().into_resolved(koushi_state::CatalogLocale::En);
    assert!(matches!(
        limited.rows[0].avatar,
        Some(AvatarThumbnailState::NotRequested)
    ));
    assert_eq!(
        limited.avatar_resources[0].lease.as_ref().err(),
        Some(&ThumbnailLeaseError::Capacity)
    );
    assert_eq!(
        limited.avatar_resources[0].mxc_uri,
        "mxc://example.test/reader-binding"
    );
    drop(held);
    clear_renderable_thumbnail_cache();
}

#[tokio::test]
async fn installed_scope_owns_reader_leases_until_retirement_and_delivery_release() {
    use crate::view_scope_lifecycle::{ScopeDelivery, ViewScopeRegistry};
    use koushi_protocol::view::{ReaderWindow, ResolvedReaderAnchor, ViewModel};
    let _guard = cache_test_lock_async().await;
    clear_renderable_thumbnail_cache();
    for hold_delivery in [false, true] {
        let thumbnail = store_renderable_thumbnail(
            RenderableThumbnailKind::Avatar,
            "mxc://example.test/installed",
            vec![7; 16],
        )
        .unwrap();
        let mut raw = crate::timeline::RawReceiptWindow {
            total_count: 1,
            start: 0,
            receipts: vec![koushi_state::LiveReadReceipt {
                user_id: "@reader:example.test".into(),
                display_name: Some("Reader".into()),
                original_display_label: "Reader".into(),
                timestamp_ms: None,
                avatar: Some(koushi_state::AvatarImage {
                    mxc_uri: "mxc://example.test/installed".into(),
                    thumbnail,
                }),
            }],
            profiles: vec![],
            owner: None,
            epoch: std::sync::Weak::new(),
        };
        let source = serde_json::from_value(serde_json::json!({
            "key": {"account_key": "account", "kind": {"Room": {"room_id": "!r:example.org"}}},
            "projection_request_id": {"connection_id": "1", "sequence": "2"},
            "generation": "3", "event_id": "$event"
        }))
        .unwrap();
        let _epoch = raw.bind_test_owner(&source).await;
        let mut resolved = raw.into_resolved(koushi_state::CatalogLocale::En);
        let model = ViewModel::ReaderReady(ReaderWindow {
            source: source.clone(),
            total_count: 1,
            start: 0,
            rows: std::mem::take(&mut resolved.rows),
            window_sequence: 0,
            source_revision: 1,
            dependency_revision: 1,
            resolved_anchor: ResolvedReaderAnchor::NotRequested,
        });
        let registry = ViewScopeRegistry::default();
        let consumer = registry
            .consumer(koushi_protocol::RuntimeConnectionId(1))
            .unwrap();
        let mut scope = consumer
            .open_reader(
                source,
                0,
                koushi_protocol::view::ReaderWindowLimit::try_from(3).unwrap(),
            )
            .unwrap();
        assert_eq!(
            registry
                .publish_current(scope.id(), model.clone(), Vec::new(), &resolved)
                .err(),
            Some(crate::view_scope_lifecycle::ScopeError::InvalidModel)
        );
        let mut wrong_model = model.clone();
        if let ViewModel::ReaderReady(window) = &mut wrong_model
            && let Some(AvatarThumbnailState::Ready { source_ref, .. }) = &mut window.rows[0].avatar
        {
            *source_ref = "avatar/0000000000000000".into();
        }
        let original = &resolved.avatar_resources[0];
        let wrong_resources = vec![crate::timeline::ReaderAvatarResource {
            user_id: original.user_id.clone(),
            mxc_uri: original.mxc_uri.clone(),
            lease: lease_renderable_thumbnail(original.lease.as_ref().unwrap().source_ref()),
        }];
        assert_eq!(
            registry
                .publish_current(scope.id(), wrong_model, wrong_resources, &resolved)
                .err(),
            Some(crate::view_scope_lifecycle::ScopeError::InvalidModel)
        );
        let reference = original.lease.as_ref().unwrap().source_ref().to_owned();
        for mismatch in 0..4 {
            let mut foreign_model = model.clone();
            if let ViewModel::ReaderReady(window) = &mut foreign_model {
                if mismatch == 3 {
                    window.dependency_revision += 1;
                } else if mismatch == 2 {
                    window.window_sequence += 1;
                } else if mismatch == 1 {
                    window.source_revision += 1;
                } else {
                    window.source.event_id = "$foreign".into();
                }
            }
            let foreign_resources = vec![crate::timeline::ReaderAvatarResource {
                user_id: original.user_id.clone(),
                mxc_uri: original.mxc_uri.clone(),
                lease: lease_renderable_thumbnail(&reference),
            }];
            assert_eq!(
                registry
                    .publish_current(scope.id(), foreign_model, foreign_resources, &resolved)
                    .err(),
                Some(crate::view_scope_lifecycle::ScopeError::InvalidModel)
            );
        }
        let ViewModel::ReaderReady(ready) = &model else {
            unreachable!()
        };
        let wrong_window = consumer
            .open_reader(
                ready.source.clone(),
                1,
                koushi_protocol::view::ReaderWindowLimit::try_from(3).unwrap(),
            )
            .unwrap();
        let unregistered = consumer.open().unwrap();
        for rejected_scope in [&wrong_window, &unregistered] {
            let resources = vec![crate::timeline::ReaderAvatarResource {
                user_id: original.user_id.clone(),
                mxc_uri: original.mxc_uri.clone(),
                lease: lease_renderable_thumbnail(&reference),
            }];
            assert_eq!(
                registry
                    .publish_current(rejected_scope.id(), model.clone(), resources, &resolved)
                    .err(),
                Some(crate::view_scope_lifecycle::ScopeError::InvalidModel)
            );
        }
        let late_model = model.clone();
        let resources = std::mem::take(&mut resolved.avatar_resources);
        let revision = registry
            .publish_current(scope.id(), model, resources, &resolved)
            .unwrap();
        let delivery = scope.next_delivery().await.unwrap();
        assert!(
            matches!(&delivery, ScopeDelivery::Model { revision: observed, .. } if *observed == revision)
        );
        use crate::view_scope_lifecycle::ScopeError;
        assert_eq!(
            consumer.resource(scope.id(), revision, &reference).err(),
            Some(ScopeError::InvalidRevision)
        );
        assert_eq!(
            consumer.avatar_source(scope.id(), revision).err(),
            Some(ScopeError::InvalidRevision)
        );
        consumer.ack_model(scope.id(), revision).unwrap();
        {
            let source = consumer.avatar_source(scope.id(), revision).unwrap();
            assert_eq!(
                source.avatar_mxc("@reader:example.test").unwrap(),
                Some("mxc://example.test/installed")
            );
            assert_eq!(
                source.avatar_mxc("@foreign:example.test"),
                Err(ScopeError::InvalidModel)
            );
        }
        assert_eq!(
            consumer
                .avatar_source(
                    scope.id(),
                    koushi_protocol::view::ViewRevision(revision.0 + 1)
                )
                .err(),
            Some(ScopeError::InvalidRevision)
        );
        let foreign = registry
            .consumer(koushi_protocol::RuntimeConnectionId(1))
            .unwrap();
        assert_eq!(
            foreign.resource(scope.id(), revision, &reference).err(),
            Some(ScopeError::NotOwned)
        );
        assert_eq!(
            foreign.avatar_source(scope.id(), revision).err(),
            Some(ScopeError::NotOwned)
        );
        assert_eq!(
            consumer
                .resource(
                    scope.id(),
                    koushi_protocol::view::ViewRevision(revision.0 + 1),
                    &reference
                )
                .err(),
            Some(ScopeError::InvalidRevision)
        );
        assert!(
            consumer
                .resource(scope.id(), revision, "avatar/unknown")
                .unwrap()
                .is_none()
        );
        let delivery = hold_delivery.then_some(delivery);
        clear_renderable_thumbnail_cache();
        assert_eq!(
            *renderable_thumbnail_cache()
                .lock()
                .unwrap()
                .lease_bytes
                .lock()
                .unwrap(),
            16
        );
        assert_eq!(
            consumer
                .resource(scope.id(), revision, &reference)
                .unwrap()
                .unwrap()
                .content()
                .bytes,
            vec![7; 16]
        );
        let late_resources = vec![crate::timeline::ReaderAvatarResource {
            user_id: "@reader:example.test".into(),
            mxc_uri: "mxc://example.test/installed".into(),
            lease: Ok(consumer
                .resource(scope.id(), revision, &reference)
                .unwrap()
                .unwrap()),
        }];
        let other_scope = consumer.open().unwrap();
        _epoch.lock().unwrap().valid = false;
        assert_eq!(
            registry
                .publish_current(other_scope.id(), late_model, late_resources, &resolved)
                .err(),
            Some(ScopeError::SourceUnavailable)
        );
        consumer.retire();
        assert_eq!(
            consumer.avatar_source(scope.id(), revision).err(),
            Some(ScopeError::Closed)
        );
        assert_eq!(
            consumer.resource(scope.id(), revision, &reference).err(),
            Some(ScopeError::Closed)
        );
        assert_eq!(
            *renderable_thumbnail_cache()
                .lock()
                .unwrap()
                .lease_bytes
                .lock()
                .unwrap(),
            if hold_delivery { 16 } else { 0 }
        );
        drop(delivery);
        assert_eq!(
            *renderable_thumbnail_cache()
                .lock()
                .unwrap()
                .lease_bytes
                .lock()
                .unwrap(),
            0
        );
    }
}

#[test]
fn charged_lease_survives_eviction_without_restoring_discoverability() {
    let mut cache = RenderableThumbnailCache::default();
    insert_avatar_entry(&mut cache, "avatar/first", vec![7; 1024]);
    let lease = cache.lease("avatar/first").unwrap();
    let clone = lease.clone();
    assert_eq!(*cache.lease_bytes.lock().unwrap(), 1024);
    for i in 0..MAX_RENDERABLE_THUMBNAIL_ENTRIES {
        insert_avatar_entry(&mut cache, &format!("avatar/{i}"), vec![0]);
    }
    assert!(cache.get("avatar/first").is_none());
    assert_eq!(lease.content().bytes, vec![7; 1024]);
    cache.clear();
    assert!(cache.get("avatar/first").is_none());
    drop(lease);
    assert_eq!(*cache.lease_bytes.lock().unwrap(), 1024);
    drop(clone);
    assert_eq!(*cache.lease_bytes.lock().unwrap(), 0);
}

#[test]
fn independent_leases_are_conservatively_capped_without_releasing_existing_charge() {
    let mut cache = RenderableThumbnailCache::default();
    insert_link_preview_entry(
        &mut cache,
        "link-preview/large",
        vec![0; MAX_LINK_PREVIEW_THUMBNAIL_BYTES],
    );
    let leases: Vec<_> = (0..3)
        .map(|_| cache.lease("link-preview/large").unwrap())
        .collect();
    assert_eq!(
        *cache.lease_bytes.lock().unwrap(),
        MAX_THUMBNAIL_LEASE_BYTES
    );
    assert_eq!(
        cache.lease("link-preview/large").err(),
        Some(ThumbnailLeaseError::Capacity)
    );
    assert_eq!(
        *cache.lease_bytes.lock().unwrap(),
        MAX_THUMBNAIL_LEASE_BYTES
    );
    assert_eq!(
        cache.lease("missing").err(),
        Some(ThumbnailLeaseError::Unavailable)
    );
    drop(leases);
    assert_eq!(*cache.lease_bytes.lock().unwrap(), 0);
    assert!(cache.lease("link-preview/large").is_ok());
}

#[test]
fn insertion_moves_owned_thumbnail_bytes_without_copying() {
    let mut cache = RenderableThumbnailCache::default();
    let bytes = vec![7_u8; 64 * 1024];
    let allocation = bytes.as_ptr();
    insert_avatar_entry(&mut cache, "avatar/test", bytes);
    assert_eq!(cache.entries["avatar/test"].bytes.as_ptr(), allocation);
    assert_eq!(cache.stats().retained_bytes, 64 * 1024);
    assert_eq!(
        cache.get("avatar/test").unwrap().bytes,
        vec![7_u8; 64 * 1024]
    );
}

#[test]
fn stores_avatar_and_link_preview_thumbnails_with_opaque_refs() {
    let _guard = cache_test_lock();
    clear_renderable_thumbnail_cache();

    let avatar = store_renderable_thumbnail(
        RenderableThumbnailKind::Avatar,
        "mxc://example.test/avatar",
        b"avatar-bytes".to_vec(),
    )
    .expect("avatar bytes are within the cache bound");
    let link_preview = store_renderable_thumbnail(
        RenderableThumbnailKind::LinkPreview,
        "https://example.test/page",
        b"preview-bytes".to_vec(),
    )
    .expect("link-preview bytes are within the cache bound");

    let AvatarThumbnailState::Ready {
        source_ref,
        mime_type,
        ..
    } = avatar
    else {
        panic!("avatar thumbnail should be ready");
    };
    assert!(source_ref.starts_with("avatar/"));
    assert!(!source_ref.contains("://"));
    assert_eq!(mime_type.as_deref(), Some("application/octet-stream"));

    let AvatarThumbnailState::Ready {
        source_ref,
        mime_type,
        ..
    } = link_preview
    else {
        panic!("link-preview thumbnail should be ready");
    };
    assert!(source_ref.starts_with("link-preview/"));
    assert!(!source_ref.contains("://"));
    assert_eq!(mime_type.as_deref(), Some("application/octet-stream"));
}

#[test]
fn store_renderable_thumbnail_uses_media_owned_image_mime_detection() {
    let _guard = cache_test_lock();
    clear_renderable_thumbnail_cache();

    for (source, bytes, expected_mime) in [
        (
            "mxc://example.test/png",
            &b"\x89PNG\r\n\x1a\nrest"[..],
            "image/png",
        ),
        (
            "mxc://example.test/jpeg",
            &b"\xff\xd8\xff\xe0rest"[..],
            "image/jpeg",
        ),
    ] {
        let ready =
            store_renderable_thumbnail(RenderableThumbnailKind::Avatar, source, bytes.to_vec())
                .expect("image bytes are within the cache bound");
        let AvatarThumbnailState::Ready {
            source_ref,
            mime_type,
            ..
        } = ready
        else {
            panic!("image thumbnail should be ready");
        };
        assert_eq!(mime_type.as_deref(), Some(expected_mime));
        assert_eq!(
            lookup_renderable_thumbnail(&source_ref)
                .expect("image thumbnail should be cached")
                .mime_type
                .as_deref(),
            Some(expected_mime)
        );
    }
}

#[test]
fn lookup_renderable_thumbnail_returns_bytes_for_opaque_ref() {
    let _guard = cache_test_lock();
    clear_renderable_thumbnail_cache();

    let ready = store_renderable_thumbnail(
        RenderableThumbnailKind::Avatar,
        "mxc://example.test/lookup",
        b"lookup-bytes".to_vec(),
    )
    .expect("thumbnail bytes are within the cache bound");
    let AvatarThumbnailState::Ready { source_ref, .. } = ready else {
        panic!("thumbnail should be ready");
    };

    let content = lookup_renderable_thumbnail(&source_ref).expect("thumbnail should be cached");
    assert_eq!(content.bytes, b"lookup-bytes");
    assert_eq!(
        content.mime_type.as_deref(),
        Some("application/octet-stream")
    );
}

#[test]
fn ready_thumbnail_refs_survive_session_cache_churn() {
    let _guard = cache_test_lock();
    clear_renderable_thumbnail_cache();

    let ready = store_renderable_thumbnail(
        RenderableThumbnailKind::Avatar,
        "mxc://example.test/pinned",
        b"pinned-bytes".to_vec(),
    )
    .expect("pinned thumbnail bytes are within the cache bound");
    let AvatarThumbnailState::Ready { source_ref, .. } = ready else {
        panic!("thumbnail should be ready");
    };
    for index in 0..=128 {
        let source = format!("mxc://example.test/churn/{index}");
        let bytes = format!("bytes-{index}").into_bytes();
        store_renderable_thumbnail(RenderableThumbnailKind::Avatar, &source, bytes)
            .expect("churn thumbnail bytes are within the cache bound");
    }

    let content = lookup_renderable_thumbnail(&source_ref)
        .expect("Ready thumbnail ref must remain available until session clear");
    assert_eq!(content.bytes, b"pinned-bytes");
}

#[test]
fn lookup_rejects_uri_and_traversal_instead_of_parsing_adapter_schemes() {
    assert!(lookup_renderable_thumbnail("../avatar/0123456789abcdef").is_none());
    assert!(lookup_renderable_thumbnail("avatar/not-hex").is_none());
    assert!(validated_renderable_thumbnail_ref("unknown/0123456789abcdef").is_none());
    assert!(validated_renderable_thumbnail_ref("image-pack/not-hex").is_none());
    assert_eq!(
        validated_renderable_thumbnail_ref("image-pack/0123456789abcdef"),
        Some("image-pack/0123456789abcdef")
    );
}

#[test]
fn lookup_renderable_thumbnail_returns_bytes_for_image_pack_ref() {
    let _guard = cache_test_lock();
    clear_renderable_thumbnail_cache();

    let ready = store_renderable_thumbnail(
        RenderableThumbnailKind::ImagePack,
        "mxc://example.test/pack-emoji",
        b"pack-emoji-bytes".to_vec(),
    )
    .expect("image-pack thumbnail bytes are within the cache bound");
    let AvatarThumbnailState::Ready { source_ref, .. } = ready else {
        panic!("image-pack thumbnail should be ready");
    };
    assert!(
        source_ref.starts_with("image-pack/"),
        "expected image-pack/ prefix, got {source_ref}"
    );
    assert_eq!(
        validated_renderable_thumbnail_ref(&source_ref),
        Some(source_ref.as_str())
    );

    let content =
        lookup_renderable_thumbnail(&source_ref).expect("image-pack thumbnail should be cached");
    assert_eq!(content.bytes, b"pack-emoji-bytes");
}

#[test]
fn thumbnail_cache_is_bounded_by_entry_count_and_retained_bytes() {
    let mut cache = RenderableThumbnailCache::default();
    for index in 0..=(MAX_RENDERABLE_THUMBNAIL_ENTRIES + 8) {
        insert_avatar_entry(
            &mut cache,
            &format!("avatar/{index}"),
            vec![u8::try_from(index % 251).unwrap(); 1024],
        );
    }

    let stats = cache.stats();
    assert!(stats.entry_count <= MAX_RENDERABLE_THUMBNAIL_ENTRIES);
    assert!(stats.retained_bytes <= MAX_AVATAR_THUMBNAIL_BYTES);
    assert!(stats.avatar_retained_bytes <= MAX_AVATAR_THUMBNAIL_BYTES);
    assert!(stats.eviction_count > 0);
    assert!(cache.get("avatar/0").is_none(), "oldest entry is evicted");
}

#[test]
fn oversized_thumbnail_is_rejected_without_publishing_a_ready_url() {
    let _guard = cache_test_lock();
    clear_renderable_thumbnail_cache();
    let rejection_count_before = renderable_thumbnail_cache_stats().oversize_rejection_count;

    let result = store_renderable_thumbnail(
        RenderableThumbnailKind::Avatar,
        "mxc://example.test/oversized",
        vec![0; MAX_AVATAR_THUMBNAIL_ENTRY_BYTES + 1],
    );

    assert_eq!(
        result,
        Err(RenderableThumbnailStoreError::TooLarge {
            byte_count: MAX_AVATAR_THUMBNAIL_ENTRY_BYTES + 1,
            max_bytes: MAX_AVATAR_THUMBNAIL_ENTRY_BYTES,
        })
    );
    let stats = renderable_thumbnail_cache_stats();
    assert_eq!(stats.entry_count, 0);
    assert_eq!(stats.retained_bytes, 0);
    assert_eq!(
        stats.oversize_rejection_count,
        rejection_count_before.saturating_add(1)
    );
}

#[test]
fn clear_renderable_thumbnail_cache_drops_previous_session_bytes() {
    let _guard = cache_test_lock();
    clear_renderable_thumbnail_cache();

    let ready = store_renderable_thumbnail(
        RenderableThumbnailKind::Avatar,
        "mxc://example.test/session-scoped",
        b"session-bytes".to_vec(),
    )
    .expect("thumbnail bytes are within the cache bound");
    let AvatarThumbnailState::Ready { source_ref, .. } = ready else {
        panic!("thumbnail should be ready");
    };
    assert!(lookup_renderable_thumbnail(&source_ref).is_some());

    clear_renderable_thumbnail_cache();

    assert!(lookup_renderable_thumbnail(&source_ref).is_none());
}

#[test]
fn thumbnail_cache_refs_and_clearing_are_account_scoped() {
    let _guard = cache_test_lock();
    clear_renderable_thumbnail_cache();

    let alice = store_renderable_thumbnail_for_account(
        RenderableThumbnailKind::LinkPreview,
        "@alice:example.org",
        "https://example.org/page",
        b"alice-preview".to_vec(),
    )
    .expect("Alice thumbnail should be cached");
    let bob = store_renderable_thumbnail_for_account(
        RenderableThumbnailKind::LinkPreview,
        "@bob:example.org",
        "https://example.org/page",
        b"bob-preview".to_vec(),
    )
    .expect("Bob thumbnail should be cached");
    let (
        AvatarThumbnailState::Ready {
            source_ref: alice_ref,
            ..
        },
        AvatarThumbnailState::Ready {
            source_ref: bob_ref,
            ..
        },
    ) = (alice, bob)
    else {
        panic!("thumbnails should be ready");
    };

    assert_ne!(alice_ref, bob_ref);
    assert_eq!(
        lookup_renderable_thumbnail(&alice_ref).unwrap().bytes,
        b"alice-preview"
    );
    assert_eq!(
        lookup_renderable_thumbnail(&bob_ref).unwrap().bytes,
        b"bob-preview"
    );

    clear_renderable_thumbnail_cache_for_account("@alice:example.org");

    assert!(lookup_renderable_thumbnail(&alice_ref).is_none());
    assert_eq!(
        lookup_renderable_thumbnail(&bob_ref).unwrap().bytes,
        b"bob-preview"
    );
    clear_renderable_thumbnail_cache();
}

#[test]
fn cleanup_legacy_media_downloads_removes_device_wide_cache() {
    let tempdir = tempfile::tempdir().expect("tempdir");
    let legacy = tempdir.path().join("media_downloads");
    fs::create_dir_all(&legacy).expect("seed legacy cache");
    fs::write(legacy.join("download.bin"), b"re-downloadable").expect("seed cache file");

    cleanup_legacy_media_downloads(tempdir.path()).expect("cleanup should succeed");

    assert!(!legacy.exists());
}

#[test]
fn cleanup_legacy_plaintext_thumbnail_dirs_preserves_media_downloads() {
    let tempdir = tempfile::tempdir().expect("tempdir");
    let data_dir = tempdir.path();

    fs::create_dir_all(data_dir.join("avatar_thumbnails")).expect("seed avatar dir");
    fs::write(
        data_dir.join("avatar_thumbnails").join("thumb.bin"),
        b"avatar",
    )
    .expect("seed avatar file");
    fs::create_dir_all(data_dir.join("link_preview_thumbnails")).expect("seed preview dir");
    fs::write(
        data_dir.join("link_preview_thumbnails").join("preview.bin"),
        b"preview",
    )
    .expect("seed preview file");
    fs::create_dir_all(data_dir.join("media_downloads")).expect("seed media dir");
    fs::write(
        data_dir.join("media_downloads").join("download.bin"),
        b"download",
    )
    .expect("seed download file");

    cleanup_legacy_plaintext_thumbnail_dirs(data_dir).expect("cleanup should succeed");

    assert!(!data_dir.join("avatar_thumbnails").exists());
    assert!(!data_dir.join("link_preview_thumbnails").exists());
    assert!(data_dir.join("media_downloads").exists());
    assert_eq!(
        fs::read(data_dir.join("media_downloads").join("download.bin")).expect("media file"),
        b"download"
    );
}

#[test]
fn stats_export_the_lease_budget_charge_and_named_cache_limits() {
    let mut cache = RenderableThumbnailCache::default();
    insert_avatar_entry(&mut cache, "avatar/first", vec![7; 1024]);
    assert_eq!(cache.stats().lease_charged_bytes, 0);

    let lease = cache.lease("avatar/first").unwrap();
    // The export reports the conservative lease-budget charge, not unique bytes.
    assert_eq!(cache.stats().lease_charged_bytes, 1024);
    let message =
        koushi_diagnostics::format_event(&renderable_thumbnail_summary_event(cache.stats()));
    assert!(message.contains("lease_charged_bytes=1024"));
    assert!(message.contains("max_entry_count=256"));
    assert!(message.contains("max_avatar_bytes=8388608"));
    assert!(message.contains("max_avatar_entry_bytes=262144"));
    assert!(message.contains("max_link_preview_bytes=33554432"));
    assert!(message.contains("avatar_entry_count=1"));
    assert!(message.contains("avatar_retained_bytes=1024"));
    assert!(message.contains("average_entry_bytes=1024"));
    assert!(message.contains("max_lease_bytes=100663296"));
    assert!(message.contains("lease_accounting=charged_budget_overlaps_retained_bytes"));
    assert!(message.contains("cache_scope=named_caches_only"));

    drop(lease);
    assert_eq!(cache.stats().lease_charged_bytes, 0);
}

#[test]
fn cache_keys_distinguish_thumbnail_identity() {
    let small = renderable_thumbnail_cache_key_for_account(
        RenderableThumbnailKind::Avatar,
        "@a",
        "mxc://x",
        "fit-64-webp",
    );
    let large = renderable_thumbnail_cache_key_for_account(
        RenderableThumbnailKind::Avatar,
        "@a",
        "mxc://x",
        "fit-120-webp",
    );
    assert_ne!(small, large, "two sizes must not collide on one source");
    assert_eq!(
        small,
        renderable_thumbnail_cache_key_for_account(
            RenderableThumbnailKind::Avatar,
            "@a",
            "mxc://x",
            "fit-64-webp"
        )
    );
    assert_eq!(
        renderable_thumbnail_cache_key(RenderableThumbnailKind::Avatar, "@a", "mxc://x"),
        renderable_thumbnail_cache_key_for_account(
            RenderableThumbnailKind::Avatar,
            "@a",
            "mxc://x",
            AVATAR_THUMBNAIL_IDENTITY
        )
    );
}

#[test]
fn retiring_a_source_drops_every_identity_of_that_source_only() {
    let _guard = cache_test_lock();
    clear_renderable_thumbnail_cache();
    let small = store_renderable_thumbnail_variant_for_account(
        RenderableThumbnailKind::Avatar,
        "@a",
        "mxc://a",
        "fit-64-webp",
        RenderableThumbnailContent::from_bytes(vec![7; 32]),
    )
    .expect("small avatar variant");
    let large = store_renderable_thumbnail_variant_for_account(
        RenderableThumbnailKind::Avatar,
        "@a",
        "mxc://a",
        AVATAR_THUMBNAIL_IDENTITY,
        RenderableThumbnailContent {
            bytes: vec![8; 64],
            mime_type: Some("image/webp".to_owned()),
            width: Some(120),
            height: Some(60),
        },
    )
    .expect("large avatar variant");
    assert_eq!(
        (
            lookup_renderable_thumbnail(match &large {
                AvatarThumbnailState::Ready { source_ref, .. } => source_ref,
                other => panic!("expected ready, got {other:?}"),
            })
            .expect("stored dimensions are readable")
            .width,
            lookup_renderable_thumbnail(match &large {
                AvatarThumbnailState::Ready { source_ref, .. } => source_ref,
                other => panic!("expected ready, got {other:?}"),
            })
            .expect("stored dimensions are readable")
            .height,
        ),
        (Some(120), Some(60)),
        "the cached entry records the size that was stored"
    );
    let other = store_renderable_thumbnail_variant_for_account(
        RenderableThumbnailKind::Avatar,
        "@a",
        "mxc://b",
        AVATAR_THUMBNAIL_IDENTITY,
        RenderableThumbnailContent::from_bytes(vec![9; 16]),
    )
    .expect("other avatar");
    let preview = store_renderable_thumbnail_for_account(
        RenderableThumbnailKind::LinkPreview,
        "@a",
        "https://example.test/a",
        vec![1; 16],
    )
    .expect("link preview");

    let refs = [&small, &large, &other, &preview].map(|state| match state {
        AvatarThumbnailState::Ready { source_ref, .. } => source_ref.clone(),
        other => panic!("expected ready, got {other:?}"),
    });

    assert_eq!(
        retire_renderable_thumbnail_source_for_account("@a", "mxc://a"),
        2
    );
    assert!(lookup_renderable_thumbnail(&refs[0]).is_none());
    assert!(lookup_renderable_thumbnail(&refs[1]).is_none());
    assert!(lookup_renderable_thumbnail(&refs[2]).is_some());
    assert!(lookup_renderable_thumbnail(&refs[3]).is_some());
    clear_renderable_thumbnail_cache();
}

#[test]
fn avatar_and_link_preview_budgets_are_independent() {
    let mut cache = RenderableThumbnailCache::default();
    insert_link_preview_entry(&mut cache, "link-preview/keep", vec![0; 1024]);
    for index in 0..=(MAX_RENDERABLE_THUMBNAIL_ENTRIES + 8) {
        insert_avatar_entry(&mut cache, &format!("avatar/{index}"), vec![1; 1024]);
    }
    let stats = cache.stats();
    assert!(stats.avatar_entry_count <= MAX_RENDERABLE_THUMBNAIL_ENTRIES);
    assert_eq!(stats.link_preview_entry_count, 1);
    assert_eq!(stats.link_preview_retained_bytes, 1024);
    assert!(cache.get("link-preview/keep").is_some());
}

#[test]
fn display_pins_keep_the_uri_resolvable_only_until_the_last_release() {
    let mut cache = RenderableThumbnailCache::default();
    let key = "avatar/display";
    insert_avatar_entry(&mut cache, key, vec![7]);
    let first = cache.pin_display(key).unwrap();
    let second = cache.pin_display(key).unwrap();
    drop(first);
    for i in 0..MAX_RENDERABLE_THUMBNAIL_ENTRIES {
        insert_avatar_entry(&mut cache, &format!("avatar/{i}"), vec![0]);
    }
    assert_eq!(cache.retire_source("", key), 0);
    assert_eq!(cache.get(key).unwrap().bytes, vec![7]);
    drop(second);
    assert_eq!(cache.retire_source("", key), 1);
    assert!(cache.get(key).is_none());
    assert_eq!(*cache.lease_bytes.lock().unwrap(), 0);
}

/// Investigation row "Shared caches" (#2605): GIF metadata (`Ready` in
/// `AppState`) is separate from the bounded byte cache. A `Ready` record can
/// outlive its evicted bytes: the byte cache drops the oldest GIF after its
/// 128-entry cap while the reducer keeps the `Ready` record.
#[test]
fn repro_2605_ready_gif_metadata_outlives_its_evicted_bytes() {
    let _guard = cache_test_lock();
    clear_renderable_thumbnail_cache();

    let url = "https://provider.example.invalid/repro-2605.gif";
    let ready = store_renderable_thumbnail(
        RenderableThumbnailKind::GifRemote,
        url,
        b"gif-bytes".to_vec(),
    )
    .expect("gif bytes fit the 8 MiB entry cap");
    let AvatarThumbnailState::Ready { source_ref, .. } = ready.clone() else {
        panic!("expected a ready thumbnail");
    };

    let mut state = koushi_state::AppState::default();
    state.settings.values.gif_picker.enabled = true;
    koushi_state::reduce(
        &mut state,
        koushi_state::AppAction::GifRemoteMediaUpdated {
            url: url.to_owned(),
            media_state: koushi_state::GifRemoteMediaState::Ready {
                source_ref: source_ref.clone(),
                width: Some(1),
                height: Some(1),
                byte_count: 9,
            },
        },
    );
    for index in 0..=128 {
        store_renderable_thumbnail(
            RenderableThumbnailKind::GifRemote,
            &format!("https://provider.example.invalid/churn-{index}.gif"),
            vec![1; 8],
        )
        .expect("churn entry fits");
    }

    assert!(
        lookup_renderable_thumbnail(&source_ref).is_none(),
        "current behavior: byte cache eviction removed the original GIF bytes"
    );
    assert!(
        matches!(
            state.gif_picker.media_cache.get(url),
            Some(koushi_state::GifRemoteMediaState::Ready { .. })
        ),
        "current behavior: the reducer's Ready record survived the byte eviction"
    );
    clear_renderable_thumbnail_cache();
}

/// Build a structurally valid 2-frame 2x2 animated GIF89a of exact byte length
/// `target_bytes` by inserting a spec-compliant GIF89a comment extension
/// (`0x21 0xFE`, 255-byte sub-blocks, `0x00`) right before the `0x3B` trailer.
fn valid_animated_gif_of_len(target_bytes: usize) -> Vec<u8> {
    let prefix: &[u8] = &[
        // Header: GIF89a
        b'G', b'I', b'F', b'8', b'9', b'a',
        // Logical Screen Descriptor: 2x2, GCT flag=1 (2 colors), bg=0, aspect=0
        0x02, 0x00, 0x02, 0x00, 0x80, 0x00, 0x00,
        // Global Color Table: color 0 = red, color 1 = blue
        0xFF, 0x00, 0x00, 0x00, 0x00, 0xFF,
        // Application Extension: NETSCAPE2.0 (infinite loop)
        0x21, 0xFF, 0x0B, b'N', b'E', b'T', b'S', b'C', b'A', b'P', b'E', b'2', b'.', b'0', 0x03,
        0x01, 0x00, 0x00, 0x00, // Graphic Control Extension for Frame 0
        0x21, 0xF9, 0x04, 0x04, 0x0A, 0x00, 0x00, 0x00, // Image Descriptor Frame 0: 2x2
        0x2C, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x02, 0x00, 0x00,
        // LZW min code size = 2, data sub-block, terminator
        0x02, 0x02, 0x44, 0x01, 0x00, // Graphic Control Extension for Frame 1
        0x21, 0xF9, 0x04, 0x04, 0x0A, 0x00, 0x00, 0x00, // Image Descriptor Frame 1: 2x2
        0x2C, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x02, 0x00, 0x00,
        // LZW min code size = 2, data sub-block, terminator
        0x02, 0x02, 0x4C, 0x01, 0x00,
    ];
    // Comment extension framing ([0x21, 0xFE] + sub-blocks + [0x00]) + trailer ([0x3B]).
    let min_bytes = prefix.len() + 2 + 1 + 1;
    assert!(target_bytes >= min_bytes);
    let mut rem = target_bytes - min_bytes;
    assert_ne!(rem, 1, "a single byte cannot form a GIF sub-block");

    let mut out = Vec::with_capacity(target_bytes);
    out.extend_from_slice(prefix);
    out.extend_from_slice(&[0x21, 0xFE]);
    while rem > 0 {
        let payload = if rem > 256 {
            if rem - 256 == 1 { 254 } else { 255 }
        } else {
            rem - 1
        };
        out.push(payload as u8);
        out.resize(out.len() + payload, 0);
        rem -= payload + 1;
    }
    out.push(0x00);
    out.push(0x3B);
    assert_eq!(out.len(), target_bytes);
    out
}

/// #2605 stage-0 contract (4 MiB preview rule vs. 8 MiB provider-GIF class):
/// a valid animated provider GIF over 4 MiB (~5 MiB) is admitted as `Ready`
/// and display-pinnable in `RenderableThumbnailKind::GifRemote`, while the
/// exact same byte length is refused as `SettledReason::TooLarge` by the
/// display ledger's 4 MiB `DISPLAY_PREVIEW_ENTRY_MAX_BYTES` rule. A valid GIF
/// one byte above the 8 MiB `GifRemote` cap gets the typed `TooLarge` refusal.
#[test]
fn repro_2605_valid_provider_gif_over_4_mib_is_admitted_and_refused_above_8_mib() {
    use crate::display_demand::{
        AttachmentId, ConnectionId, DISPLAY_PREVIEW_ENTRY_MAX_BYTES, DemandEffect, DemandEntry,
        DemandSourceValidator, DisplayDemandLedger, DisplayPurpose, MediaFacts, PaneId,
        SettledReason, SlotKey, SourceValidity, SourceVersion, TaskOutcome, ViewScope,
    };
    use koushi_protocol::{AccountKey, TimelineKey};
    use std::time::Duration;

    struct AlwaysValid;
    impl DemandSourceValidator for AlwaysValid {
        fn validate_entry(&self, _: &TimelineKey, _: &str, _: &SourceVersion) -> SourceValidity {
            SourceValidity::Valid
        }

        fn validate_open(&self, _: &SourceVersion) -> SourceValidity {
            SourceValidity::Valid
        }

        fn media_facts(&self, _: &SourceVersion) -> MediaFacts {
            MediaFacts::default()
        }
    }

    let _guard = cache_test_lock();
    clear_renderable_thumbnail_cache();

    const FIVE_MIB: usize = 5 * 1024 * 1024;
    let gif = valid_animated_gif_of_len(FIVE_MIB);
    assert!(
        (gif.len() as u64) > DISPLAY_PREVIEW_ENTRY_MAX_BYTES,
        "test fixture must exceed the 4 MiB automatic preview cap"
    );
    assert!(
        gif.len() <= MAX_GIF_REMOTE_ENTRY_BYTES,
        "test fixture must fit inside the 8 MiB GifRemote entry cap"
    );
    assert_eq!(
        koushi_media::image_kind(&gif).map(|kind| kind.mime_type),
        Some("image/gif")
    );
    assert_eq!(koushi_media::probe_gif_dimensions(&gif), Some((2, 2)));
    assert!(koushi_media::is_animated_gif(&gif));
    assert!(koushi_media::extract_gif_first_frame(&gif).is_some());

    let url = "https://provider.example.invalid/repro-2605-five-mib.gif";
    let stored = store_renderable_thumbnail(RenderableThumbnailKind::GifRemote, url, gif.clone())
        .expect("a valid 5 MiB provider GIF must be admitted under the 8 MiB GifRemote cap");
    let AvatarThumbnailState::Ready {
        source_ref,
        mime_type,
        ..
    } = stored
    else {
        panic!("expected Ready for 5 MiB provider GIF");
    };
    assert_eq!(mime_type.as_deref(), Some("image/gif"));

    let cached = lookup_renderable_thumbnail(&source_ref)
        .expect("admitted 5 MiB provider GIF bytes must be retrievable");
    assert_eq!(cached.bytes.len(), FIVE_MIB);
    assert_eq!(cached.mime_type.as_deref(), Some("image/gif"));

    let pin = pin_display_thumbnail(&source_ref)
        .expect("admitted 5 MiB provider GIF must be display-pinnable");
    assert_eq!(pin.byte_len(), FIVE_MIB);
    drop(pin);

    // Behavioural proof that the exact same 5 MiB byte count is refused when a
    // display purpose inherits the 4 MiB `DISPLAY_PREVIEW_ENTRY_MAX_BYTES` cap.
    let mut ledger = DisplayDemandLedger::new();
    let now = Duration::from_secs(1_000);
    let view = ledger
        .open_view(
            ViewScope {
                connection: ConnectionId(1),
                pane: PaneId(1),
                surface: crate::display_demand::DisplaySurface::Timeline,
                timeline: TimelineKey::room(
                    AccountKey("@alice:example.invalid".to_owned()),
                    "!room:example.invalid",
                ),
                actor_generation: 1,
                timeline_generation: 1,
            },
            now,
        )
        .expect("open display view");
    let preview_entry = DemandEntry {
        slot: SlotKey::new("$gif-row", "link:0"),
        attachment: AttachmentId(1),
        source: SourceVersion::new("link:https://provider.example.invalid/five-mib.gif", 0),
        purpose: DisplayPurpose::LinkPreview,
    };
    ledger
        .replace_demand(view, 1, 1, 1, vec![preview_entry], &AlwaysValid, now)
        .expect("replace demand");
    let (job, work) = ledger
        .take_effects()
        .into_iter()
        .find_map(|effect| match effect {
            DemandEffect::StartTask { job, work } => Some((job, work)),
            _ => None,
        })
        .expect("preview task should start");
    ledger.complete_task(
        job,
        TaskOutcome::Published {
            bytes: gif.len() as u64,
            digest: 1,
        },
    );
    let effects = ledger.take_effects();
    assert!(
        !ledger.is_ready(&work),
        "a generic 4 MiB preview purpose must not admit the 5 MiB GIF"
    );
    assert!(effects.contains(&DemandEffect::DiscardStaging { job }));
    assert!(effects.contains(&DemandEffect::WorkSettled {
        work,
        reason: SettledReason::TooLarge,
    }));

    // Anything above the 8 MiB per-purpose GIF cap gets the typed refusal.
    let oversized_len = MAX_GIF_REMOTE_ENTRY_BYTES + 1;
    let oversized_gif = valid_animated_gif_of_len(oversized_len);
    assert_eq!(
        koushi_media::probe_gif_dimensions(&oversized_gif),
        Some((2, 2))
    );
    assert!(koushi_media::is_animated_gif(&oversized_gif));
    let oversized_url = "https://provider.example.invalid/repro-2605-over-8-mib.gif";
    let refused = store_renderable_thumbnail(
        RenderableThumbnailKind::GifRemote,
        oversized_url,
        oversized_gif,
    );
    assert_eq!(
        refused,
        Err(RenderableThumbnailStoreError::TooLarge {
            byte_count: oversized_len,
            max_bytes: MAX_GIF_REMOTE_ENTRY_BYTES,
        })
    );
    let oversized_key =
        renderable_thumbnail_cache_key(RenderableThumbnailKind::GifRemote, "", oversized_url);
    assert!(
        !contains_renderable_thumbnail(&oversized_key),
        "refused over-8-MiB provider GIF must not be cached"
    );
    clear_renderable_thumbnail_cache();
}

/// #2605 stage-0 contract: the per-kind renderable-thumbnail caps the frozen
/// table quotes (entries / total bytes / bytes per entry), and the 96 MiB
/// independent lease charge.
#[test]
fn repro_2605_per_kind_thumbnail_caps_are_the_frozen_values() {
    const MIB: usize = 1024 * 1024;
    let caps = |kind: RenderableThumbnailKind| {
        let budget = kind.budget();
        (
            budget.max_entries,
            budget.max_total_bytes,
            budget.max_entry_bytes,
        )
    };
    assert_eq!(
        caps(RenderableThumbnailKind::Avatar),
        (256, 8 * MIB, 256 * 1024)
    );
    assert_eq!(
        caps(RenderableThumbnailKind::LinkPreview),
        (256, 32 * MIB, 32 * MIB)
    );
    assert_eq!(
        caps(RenderableThumbnailKind::ImagePack),
        (256, 16 * MIB, 2 * MIB)
    );
    assert_eq!(
        caps(RenderableThumbnailKind::GifRemote),
        (128, 24 * MIB, 8 * MIB)
    );
    assert_eq!(MAX_THUMBNAIL_LEASE_BYTES, 96 * MIB);
}
