use super::*;
use image::GenericImageView;

fn target(root: Option<&str>) -> ComposerTarget {
    match root {
        Some(root_event_id) => ComposerTarget::Thread {
            room_id: "!room:example.invalid".to_owned(),
            root_event_id: root_event_id.to_owned(),
        },
        None => ComposerTarget::Main {
            room_id: "!room:example.invalid".to_owned(),
        },
    }
}

fn file(id: &str, bytes: &[u8]) -> StageUploadBytesInput {
    StageUploadBytesInput {
        staged_id: id.to_owned(),
        position: 1,
        filename: "private.pdf".to_owned(),
        mime_type: "application/pdf".to_owned(),
        bytes: bytes.to_vec(),
    }
}

/// Decodable PNG fixture for output-preparation tests.
fn png_input(id: &str, width: u32, height: u32) -> StageUploadBytesInput {
    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
    let image = RgbaImage::from_fn(width, height, |x, y| {
        Rgba([(x % 251) as u8, (y % 239) as u8, 120, 255])
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(image)
        .write_to(&mut bytes, ImageFormat::Png)
        .expect("encode fixture");
    StageUploadBytesInput {
        staged_id: id.to_owned(),
        position: 1,
        filename: "shot.png".to_owned(),
        mime_type: "image/png".to_owned(),
        bytes: bytes.into_inner(),
    }
}

/// 24-bit bottom-up BMP with a 54-byte header, the layout WeChat's screenshot
/// tool serves for every image MIME it offers, `image/png` included (#1630).
fn synthetic_bmp(width: u32, height: u32) -> Vec<u8> {
    let row = (width * 3).div_ceil(4) * 4;
    let pixels = row * height;
    let mut bytes = Vec::with_capacity(54 + pixels as usize);
    bytes.extend_from_slice(b"BM");
    bytes.extend_from_slice(&(54 + pixels).to_le_bytes());
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(&54u32.to_le_bytes());
    bytes.extend_from_slice(&40u32.to_le_bytes());
    bytes.extend_from_slice(&(width as i32).to_le_bytes());
    bytes.extend_from_slice(&(height as i32).to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&24u16.to_le_bytes());
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(&pixels.to_le_bytes());
    bytes.extend_from_slice(&[0; 16]);
    for y in 0..height {
        for x in 0..width {
            bytes.extend_from_slice(&[120, (y % 239) as u8, (x % 251) as u8]);
        }
        bytes.resize(bytes.len() + (row - width * 3) as usize, 0);
    }
    bytes
}

fn heif_input(id: &str) -> StageUploadBytesInput {
    StageUploadBytesInput {
        staged_id: id.to_owned(),
        position: 1,
        filename: "camera.png".to_owned(),
        mime_type: "image/png".to_owned(),
        bytes: include_bytes!("../../../koushi-media/tests/fixtures/heif/opaque.heic").to_vec(),
    }
}

#[test]
fn heif_staging_defaults_to_jpeg_but_retains_exact_original_bytes() {
    let target = target(None);
    let mut registry = MediaPreparationRegistry::default();
    let source = heif_input("heif-1");
    let original_bytes = source.bytes.clone();
    let item = registry
        .prepare_items(
            &target,
            vec![source],
            ImageUploadCompressionPolicy::default(),
        )
        .pop()
        .expect("one staged HEIF image");

    assert!(matches!(
        item.kind,
        StagedUploadKind::Image {
            width: Some(64),
            height: Some(64)
        }
    ));
    let StagedUploadPreparation::Ready {
        variants, selected, ..
    } = &item.preparation
    else {
        panic!("HEIF should expose converted image choices");
    };
    assert_eq!(
        *selected,
        StagedUploadOutputSelection {
            resize: StagedUploadResizeChoice::Original,
            format: StagedUploadFormatChoice::Jpeg
        }
    );
    assert!(variants.iter().any(|variant| {
        variant.resize == StagedUploadResizeChoice::Original
            && variant.format_choice == StagedUploadFormatChoice::Keep
            && variant.mime_type == "image/heic"
    }));

    let converted = registry
        .selected_upload(&target, "heif-1")
        .expect("default converted bytes");
    assert_eq!(converted.descriptor.mime_type, "image/jpeg");
    assert_eq!(converted.descriptor.width, Some(64));
    assert_eq!(converted.descriptor.height, Some(64));
    assert_eq!(
        converted.bytes.len() as u64,
        converted.descriptor.byte_count
    );
    assert_eq!(
        image::load_from_memory(&converted.bytes)
            .unwrap()
            .dimensions(),
        (64, 64)
    );

    let source = registry
        .source_input(&target, "heif-1")
        .expect("source bytes retained for lazy output");
    let (resized_keep, resized_bytes) = MediaPreparationRegistry::encode_output(
        &source,
        StagedUploadOutputSelection {
            resize: StagedUploadResizeChoice::Half,
            format: StagedUploadFormatChoice::Keep,
        },
        ImageUploadCompressionPolicy::default(),
        None,
    )
    .expect("resized HEIF Keep should use the compatible JPEG path");
    assert_eq!(resized_keep.variant_id, "half-keep");
    assert_eq!(resized_keep.mime_type, "image/jpeg");
    assert_eq!(resized_keep.width, Some(32));
    assert_eq!(resized_keep.height, Some(32));
    assert_eq!(resized_keep.byte_count, resized_bytes.len() as u64);

    let original = registry
        .use_original(&target, "heif-1")
        .expect("the exact source remains selectable");
    assert_eq!(original.mime_type, "image/heic");
    assert_eq!(
        registry
            .selected_upload(&target, "heif-1")
            .expect("original bytes")
            .bytes,
        original_bytes
    );
}

/// #305 regression guard: after a lazily encoded pair is selected, the send
/// path must still resolve prepared bytes. `send_prepared_uploads` fails
/// outright when `selected_upload` returns `None`.
#[test]
fn selecting_a_lazily_encoded_output_keeps_prepared_upload_bytes_available() {
    let target = target(None);
    let mut registry = MediaPreparationRegistry::default();
    let staged = registry.prepare_items(
        &target,
        vec![png_input("staged-1", 64, 32)],
        ImageUploadCompressionPolicy::default(),
    );
    let item = staged.first().expect("one staged image").clone();
    assert!(
        registry.selected_upload(&target, "staged-1").is_some(),
        "staging must leave prepared bytes available"
    );

    let selection = StagedUploadOutputSelection {
        resize: StagedUploadResizeChoice::Half,
        format: StagedUploadFormatChoice::Keep,
    };
    let variant_id = MediaPreparationRegistry::output_identity(selection);
    assert!(
        !registry.select_variant(&target, "staged-1", &variant_id),
        "the newly requested pair must not be cached yet"
    );

    let source = registry
        .source_input(&target, "staged-1")
        .expect("the source is retained for lazy encoding");
    let (descriptor, bytes) = MediaPreparationRegistry::encode_output(
        &source,
        selection,
        ImageUploadCompressionPolicy::default(),
        None,
    )
    .expect("the requested pair must encode");
    registry.insert_prepared_output(&target, "staged-1", descriptor.clone(), bytes);

    let prepared = registry
        .selected_upload(&target, "staged-1")
        .expect("send must still resolve prepared bytes after a lazy encode");
    assert_eq!(prepared.descriptor.variant_id, variant_id);
    assert_eq!(prepared.descriptor.width, Some(32));
    assert_eq!(prepared.descriptor.height, Some(16));
    assert_eq!(
        prepared.bytes.len() as u64,
        prepared.descriptor.byte_count,
        "the reported byte count must describe the bytes that upload"
    );

    // Drive the same order production uses: the selection reaches state
    // first, then the encode is adopted under the generation state handed
    // out at selection time.
    let mut store = koushi_state::UploadStagingStore::default();
    store
        .items
        .insert((target.clone(), "staged-1".to_owned()), item);
    let selected_item = store
        .select_output(&target, "staged-1", selection)
        .expect("selecting an unprepared pair must be accepted");
    let (pending, generation) = match &selected_item.preparation {
        StagedUploadPreparation::Ready {
            pending,
            generation,
            ..
        } => (*pending, *generation),
        other => panic!("staged image must stay ready, got {other:?}"),
    };
    assert_eq!(
        pending,
        Some(selection),
        "an unprepared pair must be reported as pending"
    );

    let adopted = store
        .complete_output(&target, "staged-1", descriptor, generation)
        .expect("the completed output must be adopted");
    assert_eq!(
        adopted.byte_count, prepared.descriptor.byte_count,
        "state and registry must describe the same output"
    );
    match &adopted.preparation {
        StagedUploadPreparation::Ready {
            pending, variants, ..
        } => {
            assert!(pending.is_none(), "adopting the output must clear pending");
            assert_eq!(variants.len(), 2, "both outputs stay cached for reuse");
        }
        other => panic!("staged image must stay ready, got {other:?}"),
    }
}

#[test]
fn registry_isolates_equal_ids_by_target_and_clears_bytes() {
    let mut registry = MediaPreparationRegistry::default();
    let main = target(None);
    let thread = target(Some("$root"));
    let policy = ImageUploadCompressionPolicy::default();
    registry.prepare_target(&main, vec![file("shared", b"main")], policy);
    registry.prepare_target(&thread, vec![file("shared", b"thread")], policy);

    let retained = registry.stats();
    assert_eq!(retained.source_count, 2);
    assert_eq!(retained.source_bytes, b"main".len() + b"thread".len());
    assert_eq!(retained.variant_count, 2);
    assert_eq!(retained.source_backed_variant_count, 2);
    assert_eq!(retained.variant_bytes, 0);

    assert_eq!(
        registry.selected_upload(&main, "shared").unwrap().bytes,
        b"main"
    );
    assert_eq!(
        registry.selected_upload(&thread, "shared").unwrap().bytes,
        b"thread"
    );
    assert_eq!(
        registry.variant_bytes(&main, "shared", "original").unwrap(),
        b"main"
    );
    registry.clear_target(&thread);
    assert!(registry.selected_upload(&thread, "shared").is_none());
    assert_eq!(
        registry.selected_upload(&main, "shared").unwrap().bytes,
        b"main"
    );
    let after_thread_clear = registry.stats();
    assert_eq!(after_thread_clear.source_count, 1);
    assert_eq!(after_thread_clear.variant_count, 1);
    registry.remove_item(&main, "shared");
    let after_remove = registry.stats();
    assert_eq!(after_remove.source_count, 0);
    assert_eq!(after_remove.source_bytes, 0);
    assert_eq!(after_remove.variant_count, 0);
    assert_eq!(after_remove.variant_bytes, 0);
    assert_eq!(after_remove.high_water_source_count, 2);
    assert_eq!(after_remove.high_water_variant_count, 2);
}

#[test]
fn clear_releases_retained_media_and_keeps_private_free_high_water_stats() {
    let mut registry = MediaPreparationRegistry::default();
    let target = target(None);
    registry.prepare_target(
        &target,
        vec![file("private-stage", b"private bytes")],
        ImageUploadCompressionPolicy::default(),
    );

    registry.clear();

    let stats = registry.stats();
    assert_eq!(stats.source_count, 0);
    assert_eq!(stats.source_bytes, 0);
    assert_eq!(stats.variant_count, 0);
    assert_eq!(stats.variant_bytes, 0);
    assert!(stats.high_water_source_bytes >= b"private bytes".len());
    assert_eq!(stats.high_water_variant_bytes, 0);
    let debug = format!("{registry:?}");
    assert!(!debug.contains("private-stage"));
    assert!(!debug.contains("private bytes"));
}

#[test]
fn original_image_and_heif_variants_reuse_retained_source_bytes() {
    let target = target(None);
    let mut registry = MediaPreparationRegistry::default();
    let png = png_input("png-source", 8, 4);
    let png_bytes = png.bytes.clone();
    let heif = heif_input("heif-source");
    let heif_bytes = heif.bytes.clone();

    registry.prepare_items(
        &target,
        vec![png, heif],
        ImageUploadCompressionPolicy::default(),
    );

    let heif_converted_bytes = registry
        .selected_upload(&target, "heif-source")
        .expect("HEIF JPEG conversion")
        .bytes
        .len();
    let stats = registry.stats();
    assert_eq!(stats.source_backed_variant_count, 2);
    assert_eq!(stats.variant_bytes, heif_converted_bytes);
    assert_eq!(
        registry
            .variant_bytes(&target, "png-source", "original-keep")
            .expect("PNG original bytes"),
        png_bytes
    );
    assert_eq!(
        registry
            .variant_bytes(&target, "heif-source", "original-keep")
            .expect("HEIF original bytes"),
        heif_bytes
    );
}

#[test]
fn empty_input_is_a_typed_failure_and_debug_is_private() {
    let mut registry = MediaPreparationRegistry::default();
    let target = target(None);
    let items = registry.prepare_target(
        &target,
        vec![file("private-stage", b"")],
        ImageUploadCompressionPolicy::default(),
    );
    assert!(matches!(
        items[0].preparation,
        StagedUploadPreparation::Failed {
            failure_kind: MediaPreparationFailureKind::Empty,
            ..
        }
    ));
    let debug = format!("{:?}", file("private-stage", b"private bytes"));
    assert!(!debug.contains("private.pdf"));
    assert!(!debug.contains("private bytes"));
}

#[test]
fn failed_item_can_promote_its_captured_nonempty_source_to_original() {
    let mut registry = MediaPreparationRegistry::default();
    let target = target(Some("$root"));
    registry.sources.insert(
        (target.clone(), "failed".to_owned()),
        StageUploadBytesInput {
            staged_id: "failed".to_owned(),
            position: 2,
            filename: "private.bin".to_owned(),
            mime_type: "application/octet-stream".to_owned(),
            bytes: b"captured source".to_vec(),
        },
    );

    let item = registry
        .use_original(&target, "failed")
        .expect("captured original should be selectable");
    assert!(matches!(
        item.preparation,
        StagedUploadPreparation::Ready { .. }
    ));
    assert_eq!(
        registry.selected_upload(&target, "failed").unwrap().bytes,
        b"captured source"
    );
}

#[test]
fn snapshot_reconcile_retains_only_items_backed_by_staging_state() {
    let mut registry = MediaPreparationRegistry::default();
    let main = target(None);
    let thread = target(Some("$root"));
    let stale_thread = target(Some("$stale"));
    let policy = ImageUploadCompressionPolicy::default();
    let mut staged = Vec::new();
    for (target, id) in [
        (&main, "main"),
        (&thread, "thread"),
        (&stale_thread, "stale"),
    ] {
        let items = registry.prepare_target(target, vec![file(id, id.as_bytes())], policy);
        staged.push(((*target).clone(), items[0].clone()));
    }
    let mut snapshot = koushi_state::AppState::default();
    for (target, item) in staged.into_iter().take(2) {
        snapshot
            .upload_staging
            .items
            .insert((target, item.staged_id.clone()), item);
    }

    registry.reconcile_snapshot(&snapshot);

    assert!(registry.selected_upload(&main, "main").is_some());
    assert!(registry.selected_upload(&thread, "thread").is_some());
    assert!(registry.selected_upload(&stale_thread, "stale").is_none());
    registry.clear_thread_targets();
    assert!(registry.selected_upload(&thread, "thread").is_none());
    assert!(registry.selected_upload(&main, "main").is_some());
    let stats = registry.stats();
    assert_eq!(stats.source_count, 1);
    assert_eq!(stats.variant_count, 1);
}

#[test]
fn account_change_clears_bytes_even_when_room_ids_match() {
    let mut registry = MediaPreparationRegistry::default();
    let target = target(None);
    let mut snapshot = koushi_state::AppState::default();
    snapshot.timeline.room_id = Some("!room:example.invalid".to_owned());
    snapshot.session = koushi_state::SessionState::Ready(koushi_state::SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@first:example.invalid".to_owned(),
        device_id: "FIRST".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    });
    registry.reconcile_snapshot(&snapshot);
    let items = registry.prepare_target(
        &target,
        vec![file("private", b"first account")],
        ImageUploadCompressionPolicy::default(),
    );
    snapshot
        .upload_staging
        .items
        .insert((target.clone(), "private".to_owned()), items[0].clone());
    assert!(registry.selected_upload(&target, "private").is_some());

    snapshot.session = koushi_state::SessionState::SwitchingAccount {
        info: koushi_state::SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: "@second:example.invalid".to_owned(),
            device_id: "SECOND".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    };
    registry.reconcile_snapshot(&snapshot);
    assert!(registry.selected_upload(&target, "private").is_some());

    snapshot.session = koushi_state::SessionState::Ready(koushi_state::SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@second:example.invalid".to_owned(),
        device_id: "SECOND".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    });
    registry.reconcile_snapshot(&snapshot);

    assert!(registry.selected_upload(&target, "private").is_none());
    let stats = registry.stats();
    assert_eq!(stats.source_count, 0);
    assert_eq!(stats.variant_count, 0);
}

#[test]
fn detached_batch_merge_preserves_an_overlapping_stage_result() {
    let target = target(None);
    let policy = ImageUploadCompressionPolicy::default();
    let mut committed = MediaPreparationRegistry::default();
    committed.prepare_items(&target, vec![file("first", b"first")], policy);
    let mut later = MediaPreparationRegistry::default();
    later.prepare_items(&target, vec![file("second", b"second")], policy);

    committed.merge_prepared(later);

    assert_eq!(
        committed.selected_upload(&target, "first").unwrap().bytes,
        b"first"
    );
    assert_eq!(
        committed.selected_upload(&target, "second").unwrap().bytes,
        b"second"
    );
}

/// #1147: an Original+Keep HEIF selection uploads the exact source bytes while
/// its preview renders the converted output the same item already caches, so the
/// WebView never has to decode raw HEIC.
#[test]
fn heif_original_preview_renders_converted_bytes_while_upload_stays_exact() {
    let target = target(None);
    let mut registry = MediaPreparationRegistry::default();
    let source = heif_input("heif-preview");
    let original_bytes = source.bytes.clone();
    let item = registry
        .prepare_items(
            &target,
            vec![source],
            ImageUploadCompressionPolicy::default(),
        )
        .pop()
        .expect("one staged HEIF image");
    let StagedUploadPreparation::Ready { variants, .. } = &item.preparation else {
        panic!("HEIF should expose converted image choices");
    };
    let original_keep = variants
        .iter()
        .find(|variant| {
            variant.resize == StagedUploadResizeChoice::Original
                && variant.format_choice == StagedUploadFormatChoice::Keep
        })
        .expect("Original+Keep variant");
    let converted_jpeg = variants
        .iter()
        .find(|variant| {
            variant.resize == StagedUploadResizeChoice::Original
                && variant.format_choice == StagedUploadFormatChoice::Jpeg
        })
        .expect("converted default variant");

    // Upload keeps the exact HEIC payload.
    assert_eq!(
        registry.variant_bytes(&target, "heif-preview", &original_keep.variant_id),
        Some(original_bytes.clone())
    );
    // The preview does not, and is a renderable image: the converted JPEG.
    let preview = registry
        .variant_preview_bytes(&target, "heif-preview", &original_keep.variant_id)
        .expect("original preview bytes");
    assert_ne!(preview, original_bytes);
    assert_eq!(preview[..3], [0xFF, 0xD8, 0xFF]);
    assert_eq!(
        preview,
        registry
            .variant_bytes(&target, "heif-preview", &converted_jpeg.variant_id)
            .expect("converted upload bytes")
    );
    // A decodable variant previews its own upload bytes.
    assert_eq!(
        registry.variant_preview_bytes(&target, "heif-preview", &converted_jpeg.variant_id),
        registry.variant_bytes(&target, "heif-preview", &converted_jpeg.variant_id)
    );

    // The preview is a real image, not merely bytes that are not HEIC.
    let decoded = image::load_from_memory(&preview).expect("preview decodes");
    assert_eq!((decoded.width(), decoded.height()), (64, 64));

    // And the selection the send path resolves still carries the exact source.
    assert!(registry.select_variant(&target, "heif-preview", &original_keep.variant_id));
    assert_eq!(
        registry
            .selected_upload(&target, "heif-preview")
            .expect("Original+Keep is selected")
            .bytes,
        original_bytes
    );
}

/// #1630: a clipboard owner can declare `image/png` for bytes that are not a
/// PNG. The initial preparation must report that as a decode failure, not an
/// encode failure, and leave a categorical diagnostic naming the detected
/// content so the failure is triageable from a diagnostics file.
#[test]
fn mislabeled_image_is_a_decode_failure_with_a_categorical_diagnostic() {
    let _guard = koushi_diagnostics::test_support::lock();
    let mut registry = MediaPreparationRegistry::default();
    let target = target(None);
    let mislabeled = StageUploadBytesInput {
        staged_id: "mislabeled".to_owned(),
        position: 1,
        filename: "private-clipboard.png".to_owned(),
        mime_type: "image/png".to_owned(),
        bytes: b"\0\0\0\0private bytes that are not an image".to_vec(),
    };

    let items = registry.prepare_target(
        &target,
        vec![mislabeled],
        ImageUploadCompressionPolicy::default(),
    );

    assert!(matches!(
        items[0].preparation,
        StagedUploadPreparation::Failed {
            failure_kind: MediaPreparationFailureKind::Decode,
            can_use_original: true,
        }
    ));
    let records = koushi_diagnostics::snapshot().records;
    let event = &records
        .iter()
        .rev()
        .find(|record| {
            record.event.source == "core.media_preparation"
                && record.event.stage == "initial_failed"
        })
        .expect("initial preparation failure diagnostic")
        .event;
    let token = |key: &str| {
        event.fields.iter().find_map(|field| match field.value {
            koushi_diagnostics::DiagnosticValue::Token(value) if field.key == key => Some(value),
            _ => None,
        })
    };
    assert_eq!(token("declared"), Some("png"));
    assert_eq!(token("detected"), Some("unknown"));
    assert_eq!(token("failure"), Some("decode"));
    let serialized = serde_json::to_string(event).unwrap();
    assert!(!serialized.contains("private"));
}

/// #1630: WeChat's screenshot tool declares `image/png` for a 24-bit BMP. The
/// staged item must be a ready PNG image, not a preparation failure.
#[test]
fn bmp_declared_as_png_stages_as_a_ready_png_image() {
    let mut registry = MediaPreparationRegistry::default();
    let target = target(None);
    let pasted = StageUploadBytesInput {
        staged_id: "pasted".to_owned(),
        position: 1,
        filename: "image.png".to_owned(),
        mime_type: "image/png".to_owned(),
        bytes: synthetic_bmp(30, 7),
    };

    let item = registry
        .prepare_target(
            &target,
            vec![pasted],
            ImageUploadCompressionPolicy::default(),
        )
        .pop()
        .expect("one staged item");

    assert!(
        matches!(item.preparation, StagedUploadPreparation::Ready { .. }),
        "{:?}",
        item.preparation
    );
    assert!(matches!(
        item.kind,
        StagedUploadKind::Image {
            width: Some(30),
            height: Some(7)
        }
    ));
    assert_eq!(item.mime_type, "image/png");
    assert_eq!(item.filename, "image.png");
    let upload = registry
        .selected_upload(&target, "pasted")
        .expect("selected upload");
    assert!(upload.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(
        image::load_from_memory(&upload.bytes).unwrap().dimensions(),
        (30, 7)
    );
}

fn synthetic_ftyp_box(major: &[u8; 4], compatible: &[&[u8; 4]]) -> Vec<u8> {
    let size = 16 + compatible.len() * 4;
    let mut bytes = Vec::with_capacity(size);
    bytes.extend_from_slice(&(size as u32).to_be_bytes());
    bytes.extend_from_slice(b"ftyp");
    bytes.extend_from_slice(major);
    bytes.extend_from_slice(&0u32.to_be_bytes());
    for brand in compatible {
        bytes.extend_from_slice(*brand);
    }
    bytes
}

/// #2369: an AVIF attachment whose `ftyp` box lists `mif1` must stage as ready
/// `image/avif` rather than failing on the HEIF path or being relabelled
/// `image/heif`.
#[test]
fn avif_attachment_with_mif1_stages_ready_as_image_avif() {
    let target = target(None);
    let avif_bytes = synthetic_ftyp_box(b"avif", &[b"avif", b"mif1", b"miaf", b"MA1B"]);

    for (staged_id, declared_mime) in [
        ("avif-declared", "image/avif"),
        ("avif-octet-stream", "application/octet-stream"),
        ("avif-empty-mime", ""),
    ] {
        let mut registry = MediaPreparationRegistry::default();
        let item = registry
            .prepare_items(
                &target,
                vec![StageUploadBytesInput {
                    staged_id: staged_id.to_owned(),
                    position: 1,
                    filename: "pic.avif".to_owned(),
                    mime_type: declared_mime.to_owned(),
                    bytes: avif_bytes.clone(),
                }],
                ImageUploadCompressionPolicy::default(),
            )
            .pop()
            .expect("one staged AVIF item");

        assert!(
            matches!(item.preparation, StagedUploadPreparation::Ready { .. }),
            "AVIF with declared MIME {declared_mime:?} must stage ready, got {:?}",
            item.preparation
        );
        assert_eq!(item.mime_type, "image/avif");
        let upload = registry
            .selected_upload(&target, staged_id)
            .expect("selected upload bytes");
        assert_eq!(upload.descriptor.mime_type, "image/avif");
        assert_eq!(upload.bytes, avif_bytes);
    }

    // Even when a caller mislabels AVIF bytes as PNG so image preparation
    // fails, "Use original" must keep `image/avif`, never `image/heif`.
    let mut registry = MediaPreparationRegistry::default();
    let failed = registry
        .prepare_items(
            &target,
            vec![StageUploadBytesInput {
                staged_id: "avif-mislabeled".to_owned(),
                position: 1,
                filename: "pic.png".to_owned(),
                mime_type: "image/png".to_owned(),
                bytes: avif_bytes.clone(),
            }],
            ImageUploadCompressionPolicy::default(),
        )
        .pop()
        .expect("one failed mislabeled AVIF item");
    assert!(matches!(
        failed.preparation,
        StagedUploadPreparation::Failed {
            failure_kind: MediaPreparationFailureKind::Decode,
            can_use_original: true,
        }
    ));
    assert_eq!(failed.mime_type, "image/avif");

    let original = registry
        .use_original(&target, "avif-mislabeled")
        .expect("original fallback for mislabeled AVIF");
    assert!(matches!(
        original.preparation,
        StagedUploadPreparation::Ready { .. }
    ));
    assert_eq!(original.mime_type, "image/avif");
    let upload = registry
        .selected_upload(&target, "avif-mislabeled")
        .expect("selected original AVIF");
    assert_eq!(upload.descriptor.mime_type, "image/avif");
    assert_eq!(upload.bytes, avif_bytes);
}

/// #2369: when a non-HEIC `mif1` container enters HEIF preparation and fails,
/// "Use original" must keep the attachment's own MIME type rather than the
/// `image/heif` probe type chosen only to select a preparation path.
#[test]
fn use_original_keeps_declared_mime_when_generic_mif1_heif_preparation_fails() {
    let target = target(None);
    let mut registry = MediaPreparationRegistry::default();
    let mif1_other = synthetic_ftyp_box(b"jxl ", &[b"jxl ", b"mif1", b"miaf"]);

    let failed = registry
        .prepare_items(
            &target,
            vec![StageUploadBytesInput {
                staged_id: "jxl-1".to_owned(),
                position: 1,
                filename: "photo.jxl".to_owned(),
                mime_type: "image/jxl".to_owned(),
                bytes: mif1_other.clone(),
            }],
            ImageUploadCompressionPolicy::default(),
        )
        .pop()
        .expect("one failed generic mif1 item");
    assert!(matches!(
        failed.preparation,
        StagedUploadPreparation::Failed {
            failure_kind: MediaPreparationFailureKind::Decode,
            can_use_original: true,
        }
    ));
    assert_eq!(failed.mime_type, "image/jxl");

    let original = registry
        .use_original(&target, "jxl-1")
        .expect("original fallback preserves declared MIME");
    assert!(matches!(
        original.preparation,
        StagedUploadPreparation::Ready { .. }
    ));
    assert_eq!(original.mime_type, "image/jxl");
    let upload = registry
        .selected_upload(&target, "jxl-1")
        .expect("selected original upload");
    assert_eq!(upload.descriptor.mime_type, "image/jxl");
    assert_eq!(upload.bytes, mif1_other);

    // When no specific MIME was declared for a generic `mif1` container, the
    // fallback still reports the content-detected `image/heif`.
    let unlabeled_failed = registry
        .prepare_items(
            &target,
            vec![StageUploadBytesInput {
                staged_id: "heif-unlabeled".to_owned(),
                position: 2,
                filename: "photo.heif".to_owned(),
                mime_type: String::new(),
                bytes: synthetic_ftyp_box(b"mif1", &[b"mif1", b"miaf"]),
            }],
            ImageUploadCompressionPolicy::default(),
        )
        .pop()
        .expect("one failed unlabeled mif1 item");
    assert_eq!(unlabeled_failed.mime_type, "image/heif");
    let unlabeled_original = registry
        .use_original(&target, "heif-unlabeled")
        .expect("unlabeled mif1 fallback");
    assert_eq!(unlabeled_original.mime_type, "image/heif");
}

/// Deterministic high-detail PNG exceeding `COMPOSER_PREVIEW_MAX_LONG_EDGE`.
fn fixed_large_png_input(id: &str, width: u32, height: u32) -> StageUploadBytesInput {
    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
    let image = RgbaImage::from_fn(width, height, |x, y| {
        let r = ((x.wrapping_mul(37) ^ y.wrapping_mul(17)) & 0xff) as u8;
        let g = ((x.wrapping_mul(13).wrapping_add(y.wrapping_mul(29))) & 0xff) as u8;
        let b = (((x ^ y).wrapping_mul(53)) & 0xff) as u8;
        Rgba([r, g, b, 255])
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(image)
        .write_to(&mut bytes, ImageFormat::Png)
        .expect("encode fixed large PNG");
    StageUploadBytesInput {
        staged_id: id.to_owned(),
        position: 1,
        filename: "full-size.png".to_owned(),
        mime_type: "image/png".to_owned(),
        bytes: bytes.into_inner(),
    }
}

/// #2561: a full-size Original+Keep selection uploads the untouched source
/// bytes while `variant_preview_bytes` serves a bounded preview rendition and
/// reuses that cached rendition across lazily encoded outbound variants.
#[test]
fn full_size_image_preview_is_bounded_and_reused_across_variants() {
    let target = target(None);
    let mut registry = MediaPreparationRegistry::default();
    let input = fixed_large_png_input("large-1", 1600, 1200);
    let original_bytes = input.bytes.clone();

    let item = registry
        .prepare_items(
            &target,
            vec![input],
            ImageUploadCompressionPolicy::default(),
        )
        .pop()
        .expect("one staged large PNG");
    let StagedUploadPreparation::Ready { variants, .. } = &item.preparation else {
        panic!("expected Ready preparation");
    };
    assert_eq!(variants.len(), 1);
    let original_id = variants[0].variant_id.clone();
    assert_eq!(original_id, "original-keep");

    // Outbound upload preserves the exact full-size original PNG bytes.
    let upload = registry
        .selected_upload(&target, "large-1")
        .expect("selected upload");
    assert_eq!(upload.bytes, original_bytes);
    assert_eq!(
        registry.variant_bytes(&target, "large-1", &original_id),
        Some(original_bytes.clone())
    );

    // Preview bytes are bounded in both dimensions and encoded byte size.
    let original_preview = registry
        .variant_preview_bytes(&target, "large-1", &original_id)
        .expect("bounded preview for full-size original");
    assert_ne!(original_preview, original_bytes);
    assert!(
        original_preview.len() <= COMPOSER_PREVIEW_MAX_BYTES,
        "preview bytes {} exceeded cap {}",
        original_preview.len(),
        COMPOSER_PREVIEW_MAX_BYTES
    );
    let decoded = image::load_from_memory(&original_preview).expect("preview must decode");
    assert!(
        decoded.width().max(decoded.height()) <= COMPOSER_PREVIEW_MAX_LONG_EDGE,
        "preview dimensions {:?} exceeded long edge cap {}",
        decoded.dimensions(),
        COMPOSER_PREVIEW_MAX_LONG_EDGE
    );
    assert_eq!(decoded.dimensions(), (800, 600));

    let stats_after_prepare = registry.stats();
    assert_eq!(stats_after_prepare.source_backed_variant_count, 1);
    assert_eq!(stats_after_prepare.variant_bytes, original_preview.len());

    // Internal preview cache key is never selectable or uploadable.
    assert!(!registry.select_variant(&target, "large-1", COMPOSER_PREVIEW_VARIANT_ID));
    assert!(
        registry
            .variant_bytes(&target, "large-1", COMPOSER_PREVIEW_VARIANT_ID)
            .is_none()
    );
    assert!(
        registry
            .variant_preview_bytes(&target, "large-1", COMPOSER_PREVIEW_VARIANT_ID)
            .is_none()
    );

    // Lazily encode full-size JPEG and half-size WebP: each keeps its chosen
    // outbound bytes while reusing the exact same cached bounded preview.
    let source = registry
        .source_input(&target, "large-1")
        .expect("retained source");
    let mut expected_variant_count = stats_after_prepare.variant_count;
    let mut expected_variant_bytes = stats_after_prepare.variant_bytes;
    for selection in [
        StagedUploadOutputSelection {
            resize: StagedUploadResizeChoice::Original,
            format: StagedUploadFormatChoice::Jpeg,
        },
        StagedUploadOutputSelection {
            resize: StagedUploadResizeChoice::Half,
            format: StagedUploadFormatChoice::Webp,
        },
    ] {
        let (descriptor, bytes) = MediaPreparationRegistry::encode_output(
            &source,
            selection,
            ImageUploadCompressionPolicy::default(),
            None,
        )
        .expect("lazy output encodes");
        let variant_id = descriptor.variant_id.clone();
        let output_len = bytes.len();
        registry.insert_prepared_output(&target, "large-1", descriptor, bytes.clone());
        expected_variant_count += 1;
        expected_variant_bytes += output_len;

        assert_eq!(
            registry
                .selected_upload(&target, "large-1")
                .expect("selected lazy upload")
                .bytes,
            bytes
        );
        assert_eq!(
            registry
                .variant_preview_bytes(&target, "large-1", &variant_id)
                .expect("reused bounded preview"),
            original_preview,
            "every outbound variant must reuse the cached bounded preview"
        );
        let stats = registry.stats();
        assert_eq!(
            stats.variant_count, expected_variant_count,
            "reusing the cached preview must not create extra preview variants"
        );
        assert_eq!(
            stats.variant_bytes, expected_variant_bytes,
            "reusing the cached preview must not duplicate preview bytes"
        );
    }

    // `use_original` keeps the cached bounded preview while restoring original bytes.
    let fallback = registry
        .use_original(&target, "large-1")
        .expect("use_original succeeds");
    assert_eq!(
        registry
            .selected_upload(&target, "large-1")
            .expect("original fallback upload")
            .bytes,
        original_bytes
    );
    let fallback_variant_id = match fallback.preparation {
        StagedUploadPreparation::Ready { variants, .. } => variants[0].variant_id.clone(),
        other => panic!("expected Ready fallback, got {other:?}"),
    };
    assert_eq!(
        registry
            .variant_preview_bytes(&target, "large-1", &fallback_variant_id)
            .expect("preserved bounded preview after use_original"),
        original_preview
    );
}

/// #2561: `insert_prepared_output` populates and caches a bounded preview even
/// when called standalone, and `store_original_file` never leaks raw non-image
/// or unbounded image bytes through `variant_preview_bytes`.
#[test]
fn standalone_insert_and_original_file_respect_bounded_preview_contract() {
    let target = target(None);
    let mut registry = MediaPreparationRegistry::default();

    // Non-image file has no renderable preview bytes.
    let pdf_item = registry
        .prepare_items(
            &target,
            vec![file("doc-1", b"%PDF-1.7 raw document payload")],
            ImageUploadCompressionPolicy::default(),
        )
        .pop()
        .expect("staged pdf");
    let pdf_variant_id = match pdf_item.preparation {
        StagedUploadPreparation::Ready { variants, .. } => variants[0].variant_id.clone(),
        other => panic!("expected Ready pdf, got {other:?}"),
    };
    assert!(
        registry
            .variant_preview_bytes(&target, "doc-1", &pdf_variant_id)
            .is_none(),
        "non-image files must not expose raw upload bytes as image previews"
    );

    // Full-size PNG declared with generic MIME (`store_original_file` path)
    // still gets a bounded preview while preserving exact original upload bytes.
    let mut generic_png = fixed_large_png_input("generic-png", 1200, 900);
    generic_png.mime_type = "application/octet-stream".to_owned();
    let generic_bytes = generic_png.bytes.clone();
    let generic_item = registry
        .prepare_items(
            &target,
            vec![generic_png],
            ImageUploadCompressionPolicy::default(),
        )
        .pop()
        .expect("staged generic PNG");
    let generic_variant_id = match generic_item.preparation {
        StagedUploadPreparation::Ready { variants, .. } => variants[0].variant_id.clone(),
        other => panic!("expected Ready generic file, got {other:?}"),
    };
    assert_eq!(
        registry
            .selected_upload(&target, "generic-png")
            .expect("upload bytes")
            .bytes,
        generic_bytes
    );
    let generic_preview = registry
        .variant_preview_bytes(&target, "generic-png", &generic_variant_id)
        .expect("bounded preview for original-file image");
    assert!(generic_preview.len() <= COMPOSER_PREVIEW_MAX_BYTES);
    let generic_decoded = image::load_from_memory(&generic_preview).expect("decodes");
    assert!(
        generic_decoded.width().max(generic_decoded.height()) <= COMPOSER_PREVIEW_MAX_LONG_EDGE
    );

    // Standalone `insert_prepared_output` with a full-size image generates and
    // caches a bounded preview without requiring `prepare_one` first.
    let standalone_input = fixed_large_png_input("standalone", 1400, 1000);
    let selection = StagedUploadOutputSelection {
        resize: StagedUploadResizeChoice::Original,
        format: StagedUploadFormatChoice::Png,
    };
    let (descriptor, encoded_bytes) = MediaPreparationRegistry::encode_output(
        &standalone_input,
        selection,
        ImageUploadCompressionPolicy::default(),
        None,
    )
    .expect("encode standalone");
    let standalone_variant_id = descriptor.variant_id.clone();
    registry.insert_prepared_output(&target, "standalone", descriptor, encoded_bytes.clone());

    let standalone_preview = registry
        .variant_preview_bytes(&target, "standalone", &standalone_variant_id)
        .expect("standalone bounded preview");
    assert_ne!(standalone_preview, encoded_bytes);
    assert!(standalone_preview.len() <= COMPOSER_PREVIEW_MAX_BYTES);
    let standalone_decoded = image::load_from_memory(&standalone_preview).expect("decodes");
    assert!(
        standalone_decoded.width().max(standalone_decoded.height())
            <= COMPOSER_PREVIEW_MAX_LONG_EDGE
    );
}
