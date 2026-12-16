//! Measurement harness for the #2510 evaluation recorded in
//! `docs/qa/staged-reclamation-and-webview-recreation.md`.
//!
//! Fixed inputs: 256 avatar-cache entries of 24 KiB and one synthetic
//! `512x512` PNG re-prepared as a `120 px` WebP 256 times (one re-encode per
//! entry), with no network fetch and no UI. Prints the reclaimable bytes, the
//! clear cost and the CPU cost of rebuilding the dropped entries. The refill
//! time is therefore a lower bound on a real cache miss. Deliberately
//! `#[ignore]`d: it is an evidence run, not a regression gate, and wall-clock
//! numbers do not belong in CI.

use std::time::Instant;

use koushi_core::renderable_thumbnail::{
    RenderableThumbnailKind, clear_renderable_thumbnail_cache, renderable_thumbnail_cache_stats,
    store_renderable_thumbnail,
};
use koushi_media::{ImageOutputFormat, ImagePreparationPolicy, prepare_image_output_fitted};
use koushi_state::AvatarThumbnailState;

const ENTRY_COUNT: usize = 256;
const ENTRY_BYTES: usize = 24 * 1024;

#[test]
#[ignore = "measurement harness for #2510; run explicitly with --ignored --nocapture"]
fn staged_reclamation_native_cache_clear_and_refill_cost() {
    clear_renderable_thumbnail_cache();

    let filler = vec![7_u8; ENTRY_BYTES];
    let fill_started = Instant::now();
    for index in 0..ENTRY_COUNT {
        let source = format!("@user{index}:example.invalid");
        let state =
            store_renderable_thumbnail(RenderableThumbnailKind::Avatar, &source, filler.clone())
                .expect("an entry below the avatar caps is stored");
        assert!(matches!(state, AvatarThumbnailState::Ready { .. }));
    }
    let fill_elapsed = fill_started.elapsed();
    let before = renderable_thumbnail_cache_stats();

    let clear_started = Instant::now();
    clear_renderable_thumbnail_cache();
    let clear_elapsed = clear_started.elapsed();
    let after = renderable_thumbnail_cache_stats();

    let source_png = encoded_test_image(512, 512);
    let policy = ImagePreparationPolicy {
        target_long_edge: 120,
        quality_percent: 82,
    };
    let refill_cpu_started = Instant::now();
    let mut prepared = Vec::with_capacity(ENTRY_COUNT);
    for _ in 0..ENTRY_COUNT {
        let variant = prepare_image_output_fitted(
            &source_png,
            "avatar",
            120,
            ImageOutputFormat::WebP,
            &policy,
        )
        .expect("a synthetic 512x512 PNG becomes a 120 px WebP");
        prepared.push(variant.bytes);
    }
    let refill_cpu_elapsed = refill_cpu_started.elapsed();

    let refill_store_started = Instant::now();
    for (index, bytes) in prepared.into_iter().enumerate() {
        let source = format!("@refill{index}:example.invalid");
        store_renderable_thumbnail(RenderableThumbnailKind::Avatar, &source, bytes)
            .expect("a prepared WebP is below the avatar caps");
    }
    let refill_store_elapsed = refill_store_started.elapsed();
    let refilled = renderable_thumbnail_cache_stats();

    println!(
        "staged_reclamation entries={ENTRY_COUNT} entry_bytes={ENTRY_BYTES} \
         retained_before={} retained_after_clear={} reclaimed_bytes={} \
         fill_ms={:.3} clear_ms={:.3} \
         refill_cpu_ms={:.3} refill_store_ms={:.3} refill_per_entry_us={:.3} \
         retained_after_refill={}",
        before.retained_bytes,
        after.retained_bytes,
        before.retained_bytes.saturating_sub(after.retained_bytes),
        fill_elapsed.as_secs_f64() * 1000.0,
        clear_elapsed.as_secs_f64() * 1000.0,
        refill_cpu_elapsed.as_secs_f64() * 1000.0,
        refill_store_elapsed.as_secs_f64() * 1000.0,
        refill_cpu_elapsed.as_secs_f64() * 1_000_000.0 / ENTRY_COUNT as f64,
        refilled.retained_bytes,
    );

    assert_eq!(after.entry_count, 0, "clear drops every retained entry");
    assert_eq!(after.retained_bytes, 0, "clear drops every retained byte");
    assert!(before.retained_bytes >= ENTRY_COUNT * ENTRY_BYTES);
    assert!(refilled.retained_bytes > 0);
}

fn encoded_test_image(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_fn(width, height, |x, y| {
        image::Rgba([(x % 251) as u8, (y % 239) as u8, 127, 255])
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("encode the measurement fixture");
    bytes.into_inner()
}
