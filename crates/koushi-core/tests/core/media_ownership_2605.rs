//! Stage-0 reproductions for shinaoka/koushi-matrix#2605.
//!
//! Every test here characterizes **current main at 31420555f** for one row of
//! the issue's "Investigation" table. These are deliberately not aspirational:
//! they pass while the documented current behavior holds and are expected to be
//! flipped or retired by stages A1–A3 / B.

use std::time::Duration;

use koushi_core::display_demand::{
    AttachmentId, ConnectionId, DemandEntry, DemandSourceValidator, DisplayDemandLedger,
    DisplayPurpose, MediaFacts, PaneId, SlotKey, SourceValidity, SourceVersion, ViewScope,
};
use koushi_core::media_download_ref::{media_download_cache_path, media_download_ref};
use koushi_core::timeline::{
    MEDIA_CACHE_LEASE_MAX_AGE, MEDIA_CACHE_LEASE_MAX_COUNT, release_media_cache_lease,
};
use koushi_protocol::{AccountKey, TimelineKey};

const T0: Duration = Duration::from_secs(1_000);

struct ValidProjection;

impl DemandSourceValidator for ValidProjection {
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

fn timeline() -> TimelineKey {
    TimelineKey::room(
        AccountKey("@alice:example.invalid".to_owned()),
        "!room:example.invalid",
    )
}

fn scope(connection: u64, pane: u64) -> ViewScope {
    ViewScope {
        connection: ConnectionId(connection),
        pane: PaneId(pane),
        surface: koushi_core::display_demand::DisplaySurface::Timeline,
        timeline: timeline(),
        actor_generation: 1,
        timeline_generation: 1,
    }
}

fn inline(row: &str, attachment: u64, event: &str) -> DemandEntry {
    DemandEntry {
        slot: SlotKey::new(row, "inline"),
        attachment: AttachmentId(attachment),
        source: SourceVersion::new(event, 1),
        purpose: DisplayPurpose::InlineMedia,
    }
}

/// Investigation row "Existing ownership": the shared Rust ledger already
/// attributes one source to multiple pane views, shares one work, and drops
/// the grant/publication only when the last consumer leaves. Stage 0 reuses
/// this ledger; it does not replace it.
#[test]
fn repro_2605_existing_ownership_releases_only_after_the_last_consumer() {
    let mut ledger = DisplayDemandLedger::new();
    let a = ledger.open_view(scope(7, 1), T0).expect("pane A view");
    let b = ledger.open_view(scope(7, 2), T0).expect("pane B view");
    ledger
        .replace_demand(
            a,
            1,
            1,
            1,
            vec![inline("$row-a", 1, "$shared")],
            &ValidProjection,
            T0,
        )
        .expect("pane A demand accepted");
    ledger
        .replace_demand(
            b,
            1,
            1,
            1,
            vec![inline("$row-b", 2, "$shared")],
            &ValidProjection,
            T0,
        )
        .expect("pane B demand accepted");
    ledger.take_effects();

    assert_eq!(ledger.counts().live_grants, 2);
    assert_eq!(
        ledger.counts().active_tasks,
        1,
        "two slots sharing one rendition start one work"
    );

    assert!(ledger.close_view(a));
    assert_eq!(
        ledger.counts().live_grants,
        1,
        "closing pane A leaves pane B's grant"
    );
    assert_eq!(ledger.counts().active_tasks, 1);

    assert!(ledger.close_view(b));
    assert_eq!(
        ledger.counts().live_grants,
        0,
        "last consumer close releases the work"
    );
}

/// Stage B (#2605): the process-wide platform lease registry caps at 64 live
/// leases, rejects the 65th with a typed `Capacity` error without evicting any
/// of the first 64, and succeeds once one is released.
#[test]
fn repro_2605_reader_lease_capacity_evicts_the_oldest_live_lease() {
    use koushi_core::timeline::{
        MEDIA_CACHE_LEASE_RENEW_INTERVAL, MediaCacheLeaseError, try_acquire_media_cache_lease,
    };
    assert_eq!(MEDIA_CACHE_LEASE_MAX_COUNT, 64);
    assert_eq!(MEDIA_CACHE_LEASE_MAX_AGE, Duration::from_secs(30 * 60));
    assert_eq!(
        MEDIA_CACHE_LEASE_RENEW_INTERVAL,
        Duration::from_secs(10 * 60)
    );

    // An epoch no runtime mints (disclosure epochs stay below 2^53), so no
    // session change elsewhere in this process can release these leases.
    const LEASE_EPOCH: u64 = 1 << 60;
    let data_dir = tempfile::tempdir().expect("cache root");
    let root = data_dir.path().join("media-downloads");
    let mut leases = Vec::new();
    for index in 0..MEDIA_CACHE_LEASE_MAX_COUNT {
        let event_hash = format!("{:016}", index + 1);
        let source_ref = media_download_ref("1111111111111111", &event_hash);
        let path = media_download_cache_path(&root, &source_ref).expect("valid cache ref");
        std::fs::create_dir_all(path.parent().expect("room dir")).expect("room dir");
        std::fs::write(&path, b"media").expect("seed cache entry");
        let lease = try_acquire_media_cache_lease(&root, &source_ref, LEASE_EPOCH)
            .expect("first 64 live leases are admitted");
        leases.push(lease);
    }

    // 65th live acquisition fails with Capacity without evicting lease 0.
    let extra_ref = media_download_ref("1111111111111111", "0000000000000065");
    let extra_path = media_download_cache_path(&root, &extra_ref).expect("valid cache ref");
    std::fs::create_dir_all(extra_path.parent().expect("room dir")).expect("room dir");
    std::fs::write(&extra_path, b"media").expect("seed 65th cache entry");
    assert_eq!(
        try_acquire_media_cache_lease(&root, &extra_ref, LEASE_EPOCH),
        Err(MediaCacheLeaseError::Capacity),
        "65th live lease must fail with typed Capacity without evicting any"
    );

    // Lease 0 is still held; releasing it makes room for the 65th.
    assert!(
        release_media_cache_lease(leases[0]),
        "lease 0 was preserved under capacity pressure"
    );
    let retried = try_acquire_media_cache_lease(&root, &extra_ref, LEASE_EPOCH)
        .expect("retrying after releasing one lease succeeds");
    assert!(release_media_cache_lease(retried));
    for lease in leases.into_iter().skip(1) {
        assert!(release_media_cache_lease(lease));
    }
}
